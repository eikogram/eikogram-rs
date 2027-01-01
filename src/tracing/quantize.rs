//! Colour reduction, continuous-tone smoothing, and noise removal for the tracing pipeline.
//!
//! Colours are compared in Oklab, where equal distances look equally different. The quantiser
//! follows craft-trace (`craft-libs/crates/trace/src/quantize.rs`, `quantize/palette.rs`,
//! `quantize/denoise.rs`, `quantize/cut_edge.rs` and `smooth.rs`), Copyright (c) 2026 ArtCraft
//! Team and the craft-libs contributors, MIT OR Apache-2.0 (see the repository NOTICE).
//!
//! Implemented: black-and-white luminance threshold, grayscale 1-D k-means over the luminance
//! histogram, colour median-cut (Otsu-gain cuts) with Oklab-weighted k-means (Limited), Full Tone,
//! Automatic (flat-art detection and clean levels), Document Library swatches, blend-pixel
//! exclusion for palette selection, mixed-colour merging, a bilateral continuous-tone smoothing
//! pass, and 4-connected region noise removal.
//!
//! Not yet ported from craft-trace: cut-edge settlement of semi-transparent pixels, rare-colour
//! preservation for Automatic, and the non-neutral tone-curve test in `continuous_tone`.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};

use super::{TracingMode, TracingPalette};

/// Label of a transparent (untraced) pixel.
pub(crate) const TRANSPARENT: u16 = u16::MAX;

/// The most colours Full Tone (and Automatic on continuous-tone images) makes.
pub(crate) const FULL_TONE_MAX: usize = 256;

/// A palette-indexed image.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Quantized {
    /// One palette index per pixel (row-major), or [`TRANSPARENT`].
    pub(crate) labels: Vec<u16>,
    pub(crate) palette: Vec<[u8; 3]>,
}

/// The quantisation settings derived from the public tracing options.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct QuantizeParams {
    pub(crate) mode: TracingMode,
    pub(crate) palette: TracingPalette,
    pub(crate) colors: u32,
    pub(crate) color_detail: f64,
    pub(crate) threshold: u8,
    pub(crate) swatches: Vec<[u8; 3]>,
    /// Pixels with alpha below this are background.
    pub(crate) alpha_cut: u8,
}

/// A pixel's gray (Rec. 601 luma): what Grayscale traces it as.
pub(crate) fn luma(p: [u8; 4]) -> u8 {
    ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114 + 500) / 1000) as u8
}

/// sRGB (0–255) to Oklab × 100 (Björn Ottosson, "A perceptual color space for image processing",
/// 2020): equal distances look equally different, and 2 or 3 is about the least one sees.
fn oklab(c: [f64; 3]) -> [f64; 3] {
    let lin = c.map(|v| {
        let v = (v / 255.0).clamp(0.0, 1.0);
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.412_221_470_8 * lin[0] + 0.536_332_536_3 * lin[1] + 0.051_445_992_9 * lin[2]).cbrt();
    let m = (0.211_903_498_2 * lin[0] + 0.680_699_545_1 * lin[1] + 0.107_396_956_6 * lin[2]).cbrt();
    let s = (0.088_302_461_9 * lin[0] + 0.281_718_837_6 * lin[1] + 0.629_978_700_5 * lin[2]).cbrt();
    [
        100.0 * (0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s),
        100.0 * (1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s),
        100.0 * (0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s),
    ]
}

#[derive(Clone, Copy, Default)]
struct Bin {
    n: u64,
    sum: [u64; 3],
}

impl Bin {
    fn add(&mut self, p: [u8; 4]) {
        self.n += 1;
        for (sum, v) in self.sum.iter_mut().zip(p) {
            *sum += u64::from(v);
        }
    }

    fn mean(&self) -> [f64; 3] {
        let n = self.n.max(1) as f64;
        [
            self.sum[0] as f64 / n,
            self.sum[1] as f64 / n,
            self.sum[2] as f64 / n,
        ]
    }
}

/// The colour histogram's bin index: 5 bits per channel over that channel's range in the image.
/// A channel spanning at most 32 values keeps every value apart; a full-range one keeps the
/// plain top 5 bits.
struct HistKey {
    lo: [u8; 3],
    shift: [u8; 3],
    exact: Option<HashMap<[u8; 3], usize>>,
}

impl HistKey {
    /// Fit the bins to the opaque pixels (alpha >= `alpha_cut`) of the image.
    fn new(rgba: &[[u8; 4]], alpha_cut: u8) -> Self {
        let (mut lo, mut hi) = ([u8::MAX; 3], [0u8; 3]);
        for p in rgba {
            if p[3] >= alpha_cut {
                for ch in 0..3 {
                    lo[ch] = lo[ch].min(p[ch]);
                    hi[ch] = hi[ch].max(p[ch]);
                }
            }
        }
        let mut shift = [0u8; 3];
        for ch in 0..3 {
            if lo[ch] > hi[ch] {
                // No opaque pixel: nothing is looked up.
                lo[ch] = 0;
                continue;
            }
            let range = hi[ch] - lo[ch];
            while shift[ch] < 3 && (range >> shift[ch]) > 31 {
                shift[ch] += 1;
            }
        }
        Self {
            lo,
            shift,
            exact: None,
        }
    }

    /// For Full Tone, keep sparse artwork colors separate when coarse bins would prevent
    /// the requested minimum tone count. More colorful images keep the normal histogram.
    fn full_tone(rgba: &[[u8; 4]], alpha_cut: u8, detail: f64) -> Self {
        let mut key = Self::new(rgba, alpha_cut);
        let least = full_tone_least(detail);
        if least <= 1 {
            return key;
        }
        let mut colors = BTreeSet::new();
        for p in rgba {
            if p[3] >= alpha_cut {
                colors.insert([p[0], p[1], p[2]]);
                if colors.len() > FULL_TONE_MAX {
                    return key;
                }
            }
        }
        let coarse: BTreeSet<_> = colors.iter().map(|&[r, g, b]| key.key(r, g, b)).collect();
        if coarse.len() < least && coarse.len() < colors.len() {
            key.exact = Some(
                colors
                    .into_iter()
                    .enumerate()
                    .map(|(i, color)| (color, i))
                    .collect(),
            );
        }
        key
    }

    fn key(&self, r: u8, g: u8, b: u8) -> usize {
        if let Some(i) = self
            .exact
            .as_ref()
            .and_then(|colors| colors.get(&[r, g, b]))
        {
            return *i;
        }
        let c =
            |v: u8, ch: usize| (v.saturating_sub(self.lo[ch]) >> self.shift[ch]).min(31) as usize;
        (c(r, 0) << 10) | (c(g, 1) << 5) | c(b, 2)
    }
}

#[derive(Clone)]
struct Used {
    bin: usize,
    colour: [f64; 3],
    weight: f64,
}

fn used_bins(bins: &[Bin]) -> Vec<Used> {
    bins.iter()
        .enumerate()
        .filter(|(_, b)| b.n > 0)
        .map(|(i, b)| Used {
            bin: i,
            colour: b.mean(),
            weight: b.n as f64,
        })
        .collect()
}

fn nearest_1d(levels: &[f64], v: f64) -> usize {
    let mut best = (f64::INFINITY, 0);
    for (i, &l) in levels.iter().enumerate() {
        let d = (l - v).abs();
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

/// 1-D k-means over a 256-bin histogram (Lloyd iterations, evenly spaced start).
fn kmeans_1d(hist: &[u64; 256], k: usize) -> Vec<f64> {
    let lo = hist.iter().position(|&n| n > 0).unwrap_or(0) as f64;
    let hi = hist.iter().rposition(|&n| n > 0).unwrap_or(255) as f64;
    let mut levels: Vec<f64> = (0..k)
        .map(|i| {
            if k == 1 {
                lo
            } else {
                lo + (hi - lo) * i as f64 / (k - 1) as f64
            }
        })
        .collect();
    let mut sum = vec![0.0; k];
    let mut cnt = vec![0.0; k];
    for _ in 0..20 {
        sum.fill(0.0);
        cnt.fill(0.0);
        for (v, &n) in hist.iter().enumerate() {
            if n > 0 {
                let j = nearest_1d(&levels, v as f64);
                sum[j] += v as f64 * n as f64;
                cnt[j] += n as f64;
            }
        }
        let mut moved = false;
        for j in 0..k {
            if cnt[j] > 0.0 {
                let m = sum[j] / cnt[j];
                moved |= (m - levels[j]).abs() > 0.01;
                levels[j] = m;
            }
        }
        if !moved {
            break;
        }
    }
    levels
}

/// The index of the colour of `labs` (Oklab) nearest to `c` (Oklab): the one that looks most like it.
fn nearest_lab(labs: &[[f64; 3]], c: [f64; 3]) -> usize {
    let mut best = (f64::INFINITY, 0);
    for (i, m) in labs.iter().enumerate() {
        let d = (m[0] - c[0]).powi(2) + (m[1] - c[1]).powi(2) + (m[2] - c[2]).powi(2);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

/// How much more a difference in hue and chroma (Oklab a and b) counts than one in lightness when
/// a pixel takes a library color.
const LIBRARY_CHROMA_WEIGHT: f64 = 3.0;

/// The index of the library color of `labs` (Oklab) nearest to `c` (Oklab), with differences in
/// hue and chroma counted [`LIBRARY_CHROMA_WEIGHT`] times: a neutral or muted tone takes a neutral
/// library color of another lightness rather than a saturated one of its own lightness.
fn nearest_library(labs: &[[f64; 3]], c: [f64; 3]) -> usize {
    let mut best = (f64::INFINITY, 0);
    for (i, m) in labs.iter().enumerate() {
        let d = (m[0] - c[0]).powi(2)
            + (LIBRARY_CHROMA_WEIGHT * (m[1] - c[1])).powi(2)
            + (LIBRARY_CHROMA_WEIGHT * (m[2] - c[2])).powi(2);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

fn labs(colors: &[[f64; 3]]) -> Vec<[f64; 3]> {
    colors.iter().map(|c| oklab(*c)).collect()
}

/// The fewest colors Palette › Full Tone splits into, before merging, at Color detail `detail`
/// (0–1): one per step of Color detail, 85 at 85. Automatic does not use it.
fn full_tone_least(detail: f64) -> usize {
    (detail.clamp(0.0, 1.0) * 100.0).round() as usize
}

/// Color mode's palette for the histogram bins `used`, as `palette` asks.
fn color_palette(
    used: &[Used],
    palette: TracingPalette,
    colors: u32,
    detail: f64,
    swatches: &[[u8; 3]],
) -> Vec<[f64; 3]> {
    let k = colors.clamp(2, 256) as usize;
    // Full Tone: split until no colour box is wider than 96 (few colours) … 8 (many) levels per
    // channel, which is one histogram bin.
    let full_tone = || {
        refine(
            used,
            centers(&median_cut(used, FULL_TONE_MAX, 96.0 - 88.0 * detail)),
        )
    };
    // Palette › Full Tone also splits into at least one color per step of Color detail, where the
    // picture has that many (see [`full_tone_least`]).
    let full_tone_palette = || {
        refine(
            used,
            centers(&median_cut_least(
                used,
                FULL_TONE_MAX,
                96.0 - 88.0 * detail,
                full_tone_least(detail),
            )),
        )
    };
    // A Limited palette of 9 to 16 colors keeps a nearly flat dark ground in one color (see [`kmeans_rgb`]).
    let limited = || {
        kmeans_rgb(
            used,
            k,
            if FEW_COLORS.contains(&k) {
                LEAST_APART
            } else {
                0.0
            },
        )
    };
    match palette {
        TracingPalette::Exact | TracingPalette::Limited => limited(),
        TracingPalette::FullTone => full_tone_palette(),
        TracingPalette::Automatic => match flat_colors(used, detail) {
            Some(n) => flat_palette(used, n),
            None => full_tone(),
        },
        TracingPalette::DocumentLibrary if !swatches.is_empty() => {
            library_colors(used, swatches, k)
        }
        // No library colours to use: as Limited.
        TracingPalette::DocumentLibrary => limited(),
    }
}

/// Automatic: how many colours flat art is made of, or `None` for continuous tone (photos,
/// gradients). Flat art has most of its pixels in a few tight colours (anti-aliased edges and
/// noise aside): the bins holding 90% of the pixels are few, and each colour's pixels sit mostly
/// in one bin. `detail` (0–1) lets smaller colour areas count as colours of their own.
fn flat_colors(used: &[Used], detail: f64) -> Option<usize> {
    flat_count(used, detail).map(|(n, _)| n)
}

/// Automatic's palette of `n` colors for flat art.
fn flat_palette(used: &[Used], n: usize) -> Vec<[f64; 3]> {
    kmeans_rgb(used, n, 0.0)
}

/// [`flat_colors`], and how many clean levels the picture is made of when it is made of them (see
/// [`clean_levels`]).
fn flat_count(used: &[Used], detail: f64) -> Option<(usize, Option<usize>)> {
    let total: f64 = used.iter().map(|u| u.weight).sum();
    if total <= 0.0 {
        return Some((2, None));
    }
    let mut by_count: Vec<&Used> = used.iter().collect();
    by_count.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    let mut covered = 0.0;
    let main = by_count
        .iter()
        .take_while(|u| {
            let before = covered;
            covered += u.weight;
            before < 0.9 * total
        })
        .count();
    if main > FLAT_BINS {
        return None;
    }
    let boxes = median_cut(used, 64, 24.0);
    let min_share = (0.04 - 0.035 * detail) * total;
    let colours: Vec<&ColorBox> = boxes.iter().filter(|b| b.weight >= min_share).collect();
    let weight: f64 = colours.iter().map(|b| b.weight).sum();
    let peaks: f64 = colours.iter().map(|b| b.peak).sum();
    if weight < 0.9 * total || peaks < 0.5 * weight || colours.len() > 32 {
        return None;
    }
    Some((colours.len().max(2), clean_levels(used, min_share)))
}

/// The most histogram bins flat art's main colours spread over (a few bins per colour).
const FLAT_BINS: usize = 96;

/// The most colors [`clean_levels`] counts.
const CLEAN_LEVELS: usize = 16;

/// How far apart (levels of some channel) the mean colors of two bins must lie for
/// [`clean_levels`] to count them as two colors.
const LEVELS_APART: f64 = 12.0;

/// Flat art of 2 to [`CLEAN_LEVELS`] clean colors, one histogram bin each: the number of bins,
/// when each holds at least `min_share` pixels and every two of them lie at least [`LEVELS_APART`]
/// apart on some channel; otherwise `None`.
fn clean_levels(used: &[Used], min_share: f64) -> Option<usize> {
    if !(2..=CLEAN_LEVELS).contains(&used.len()) || used.iter().any(|u| u.weight < min_share) {
        return None;
    }
    let apart = |a: [f64; 3], b: [f64; 3]| (0..3).any(|ch| (a[ch] - b[ch]).abs() >= LEVELS_APART);
    used.iter()
        .enumerate()
        .all(|(i, a)| used[i + 1..].iter().all(|b| apart(a.colour, b.colour)))
        .then_some(used.len())
}

/// Document Library: the `k` swatches (at most) that the most pixels are nearest to (see
/// [`nearest_library`]).
fn library_colors(used: &[Used], swatches: &[[u8; 3]], k: usize) -> Vec<[f64; 3]> {
    // Each colour once, in their order.
    let mut seen = std::collections::HashSet::new();
    let all: Vec<[f64; 3]> = swatches
        .iter()
        .filter(|s| seen.insert(**s))
        .map(|s| s.map(f64::from))
        .collect();
    let mut weight = vec![0.0; all.len()];
    let all_labs = labs(&all);
    for u in used {
        if let Some(w) = weight.get_mut(nearest_library(&all_labs, oklab(u.colour))) {
            *w += u.weight;
        }
    }
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by(|a, b| weight[*b].total_cmp(&weight[*a]).then(a.cmp(b)));
    order
        .into_iter()
        .take(k.max(1))
        .filter_map(|i| all.get(i).copied())
        .collect()
}

/// A median-cut box: its weighted mean colour, pixel count and the pixel count of its heaviest bin.
struct ColorBox {
    mean: [f64; 3],
    weight: f64,
    peak: f64,
}

fn centers(boxes: &[ColorBox]) -> Vec<[f64; 3]> {
    boxes.iter().map(|b| b.mean).collect()
}

/// How far apart (Oklab × 100) the two sides of a cut must be to look different: below about 3
/// they look alike (see [`oklab`]).
const LEAST_APART: f64 = 3.0;

/// The color counts of a Limited palette whose cuts are weighed by [`LEAST_APART`].
const FEW_COLORS: std::ops::RangeInclusive<usize> = 9..=16;

/// The darkest colors (Oklab lightness × 100 below this) are the ones whose cuts are weighed.
const DARK: f64 = 30.0;

/// The grayest colors (Oklab chroma × 100 below this) are the ones whose cuts are weighed.
const GRAY: f64 = 3.0;

/// Median cut to `k` colors, then weighted k-means refinement over histogram bins.
fn kmeans_rgb(used: &[Used], k: usize, apart: f64) -> Vec<[f64; 3]> {
    refine(used, centers(&median_cut_apart(used, k, 0.0, apart, 0)))
}

/// Divisive clustering in the manner of median cut, but each box is cut where that leaves its two
/// sides most alike within themselves (the cut, along one channel, with the largest between-side
/// variance: Otsu's criterion), and the box cut next is the one whose cut gains most.
fn median_cut(used: &[Used], k: usize, spread: f64) -> Vec<ColorBox> {
    median_cut_apart(used, k, spread, 0.0, 0)
}

/// [`median_cut`], then, while there are fewer than `least` boxes, cutting the boxes no wider than
/// `spread` too, the one whose cut gains most first.
fn median_cut_least(used: &[Used], k: usize, spread: f64, least: usize) -> Vec<ColorBox> {
    median_cut_apart(used, k, spread, 0.0, least)
}

/// [`median_cut`] with at least `least` boxes where the bins allow, and cuts between two dark
/// grays weighed down when `apart` above 0 (see [`DARK`] and [`GRAY`]).
fn median_cut_apart(
    used: &[Used],
    k: usize,
    spread: f64,
    apart: f64,
    least: usize,
) -> Vec<ColorBox> {
    if used.is_empty() {
        return vec![ColorBox {
            mean: [255.0; 3],
            weight: 0.0,
            peak: 0.0,
        }];
    }
    struct Cut {
        bins: Vec<usize>,
        widest: f64,
        best: Option<(f64, Vec<usize>, usize)>,
    }
    let narrowest = |boxes_after: usize| {
        if boxes_after < least {
            0.0
        } else {
            spread.max(0.0)
        }
    };
    let dark_gray = |c: [f64; 3]| c[0] < DARK && c[1].hypot(c[2]) < GRAY;
    let seen = |a: [f64; 3], b: [f64; 3]| {
        let (a, b) = (oklab(a), oklab(b));
        if apart <= 0.0 || !dark_gray(a) || !dark_gray(b) {
            return 1.0;
        }
        ((0..3).map(|q| (a[q] - b[q]).powi(2)).sum::<f64>() / (apart * apart)).min(1.0)
    };
    let plan = |bins: Vec<usize>, boxes_after: usize| {
        let narrowest = narrowest(boxes_after);
        let mut best: Option<(f64, Vec<usize>, usize)> = None;
        let widest = (0..3)
            .map(|ch| {
                let v = bins.iter().map(|&i| used[i].colour[ch]);
                v.clone().fold(f64::NEG_INFINITY, f64::max) - v.fold(f64::INFINITY, f64::min)
            })
            .fold(0.0, f64::max);
        if bins.len() >= 2 && widest > narrowest {
            for ch in 0..3 {
                let mut sorted = bins.clone();
                sorted.sort_by(|x, y| used[*x].colour[ch].total_cmp(&used[*y].colour[ch]));
                let (total, sum): (f64, f64) = sorted.iter().fold((0.0, 0.0), |a, &i| {
                    (
                        a.0 + used[i].weight,
                        a.1 + used[i].colour[ch] * used[i].weight,
                    )
                });
                // The sums of each side's colors are kept only when cuts are weighed by `apart`.
                let weigh = apart > 0.0;
                let all = if weigh {
                    sorted.iter().fold([0.0; 3], |a, &i| {
                        [0, 1, 2].map(|q| a[q] + used[i].colour[q] * used[i].weight)
                    })
                } else {
                    [0.0; 3]
                };
                let (mut w, mut s, mut side) = (0.0, 0.0, [0.0; 3]);
                let mut cut: Option<(f64, usize)> = None;
                for (j, &i) in sorted.iter().enumerate().take(sorted.len() - 1) {
                    w += used[i].weight;
                    s += used[i].colour[ch] * used[i].weight;
                    if weigh {
                        for (acc, v) in side.iter_mut().zip(used[i].colour) {
                            *acc += v * used[i].weight;
                        }
                    }
                    let rest = total - w;
                    if w > 0.0 && rest > 0.0 {
                        let mut gain = w * rest / total * (s / w - (sum - s) / rest).powi(2);
                        // A scaled gain is never more than the full one, so only a cut that gains more
                        // than the best so far, on this channel and the ones before it, is scaled.
                        if weigh
                            && gain
                                > cut
                                    .map_or(f64::NEG_INFINITY, |c| c.0)
                                    .max(best.as_ref().map_or(f64::NEG_INFINITY, |b| b.0))
                        {
                            gain *= seen(
                                side.map(|v| v / w),
                                [0, 1, 2].map(|q| (all[q] - side[q]) / rest),
                            );
                        }
                        if cut.is_none_or(|c| gain > c.0) {
                            cut = Some((gain, j + 1));
                        }
                    }
                }
                if let Some((gain, at)) = cut {
                    if best.as_ref().is_none_or(|b| gain > b.0) {
                        best = Some((gain, sorted, at));
                    }
                }
            }
        }
        Cut { bins, widest, best }
    };
    let mut boxes = vec![plan((0..used.len()).collect(), 1)];
    while boxes.len() < k {
        let gain = |c: &Cut| c.best.as_ref().map_or(f64::NEG_INFINITY, |b| b.0);
        // The boxes wider than `spread` first; when none is left and there are fewer than `least`,
        // any box with a cut.
        let most = |wide: bool| {
            (0..boxes.len())
                .filter(|&i| {
                    boxes[i].best.is_some() && (!wide || boxes[i].widest > spread.max(0.0))
                })
                .max_by(|&a, &b| gain(&boxes[a]).total_cmp(&gain(&boxes[b])))
        };
        let Some(bi) = most(true).or_else(|| {
            if boxes.len() < least {
                most(false)
            } else {
                None
            }
        }) else {
            break;
        };
        let Some((_, mut sorted, at)) = boxes.swap_remove(bi).best else {
            break;
        };
        let tail = sorted.split_off(at);
        let after = boxes.len() + 2;
        boxes.push(plan(sorted, after));
        boxes.push(plan(tail, after));
    }
    boxes
        .iter()
        .map(|b| {
            let mut s = [0.0; 3];
            let (mut w, mut peak) = (0.0, 0.0f64);
            for &i in &b.bins {
                for (acc, v) in s.iter_mut().zip(used[i].colour) {
                    *acc += v * used[i].weight;
                }
                w += used[i].weight;
                peak = peak.max(used[i].weight);
            }
            ColorBox {
                mean: [s[0] / w, s[1] / w, s[2] / w],
                weight: w,
                peak,
            }
        })
        .collect()
}

/// Lloyd refinement of `centers` over the bins `used`: each bin goes to the centre that looks most
/// like it (nearest in Oklab), and each centre becomes the mean colour of its bins.
fn refine(used: &[Used], mut centers: Vec<[f64; 3]>) -> Vec<[f64; 3]> {
    let bins: Vec<_> = used.iter().map(|u| oklab(u.colour)).collect();
    let mut center_labs = Vec::with_capacity(centers.len());
    let mut sum = vec![[0.0; 3]; centers.len()];
    let mut cnt = vec![0.0; centers.len()];
    for _ in 0..12 {
        center_labs.clear();
        center_labs.extend(centers.iter().map(|c| oklab(*c)));
        sum.fill([0.0; 3]);
        cnt.fill(0.0);
        for (u, lab) in used.iter().zip(&bins) {
            let j = nearest_lab(&center_labs, *lab);
            for (s, c) in sum[j].iter_mut().zip(u.colour) {
                *s += c * u.weight;
            }
            cnt[j] += u.weight;
        }
        let mut moved = 0.0f64;
        for j in 0..centers.len() {
            if cnt[j] > 0.0 {
                let m = [sum[j][0] / cnt[j], sum[j][1] / cnt[j], sum[j][2] / cnt[j]];
                moved = moved.max((0..3).map(|ch| (m[ch] - centers[j][ch]).powi(2)).sum());
                centers[j] = m;
            }
        }
        if moved < 0.25 {
            break;
        }
    }
    centers
}

/// Which colors [`merge_mixed`] takes for one color that noise split.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Alike {
    /// Close in RGB: under 30 levels apart and thoroughly mixed, or under 12 and mixed in patches.
    Rgb,
    /// Close to the eye: under [`FULL_TONE_ALIKE`] apart in Oklab and thoroughly mixed, or under
    /// [`FULL_TONE_PATCHES`] and mixed in patches (compression blocks).
    Seen,
}

/// How far apart (Oklab × 100) two thoroughly mixed Full Tone colors may lie and still be merged
/// as one color that noise split: a little more than the least difference one sees (see [`oklab`]).
const FULL_TONE_ALIKE: f64 = 5.0;

/// How far apart (Oklab × 100) two Full Tone colors mixed in patches may lie and still be merged:
/// the blocks of one flat color that compression shifted by a few levels each.
const FULL_TONE_PATCHES: f64 = 1.5;

/// `q` with the colours that noise made of one colour merged, largest mix first.
fn merge_mixed(q: Quantized, w: usize, h: usize, keep: &[[u8; 3]], alike: Alike) -> Quantized {
    let k = q.palette.len();
    if k < 2 || q.labels.len() != w * h {
        return q;
    }
    let kept: Vec<bool> = q.palette.iter().map(|c| keep.contains(c)).collect();
    if kept.iter().filter(|&&keep| !keep).take(2).count() < 2 {
        return q;
    }
    let mut count = vec![0.0f64; k];
    let mut touch = vec![0.0f64; k * k];
    let label = |i: usize| q.labels.get(i).map(|&l| l as usize).filter(|&l| l < k);
    for i in 0..w * h {
        let Some(a) = label(i) else { continue };
        count[a] += 1.0;
        for j in [
            (i % w + 1 < w).then_some(i + 1),
            (i + w < w * h).then_some(i + w),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(b) = label(j).filter(|&b| b != a) {
                touch[a * k + b] += 1.0;
                touch[b * k + a] += 1.0;
            }
        }
    }
    let mut color: Vec<[f64; 3]> = q.palette.iter().map(|c| c.map(f64::from)).collect();
    let mut lab: Vec<[f64; 3]> = if alike == Alike::Seen {
        color.iter().map(|&c| oklab(c)).collect()
    } else {
        vec![]
    };
    let seen_apart = |lab: &[[f64; 3]], a: usize, b: usize| match (lab.get(a), lab.get(b)) {
        (Some(la), Some(lb)) => (0..3).map(|c| (la[c] - lb[c]).powi(2)).sum::<f64>().sqrt(),
        _ => f64::INFINITY,
    };
    let mut into: Vec<usize> = (0..k).collect();
    loop {
        let mut best: Option<(f64, usize, usize)> = None;
        for a in 0..k {
            for b in a + 1..k {
                if into[a] != a
                    || into[b] != b
                    || count[a] <= 0.0
                    || count[b] <= 0.0
                    || kept[a]
                    || kept[b]
                {
                    continue;
                }
                let mixed = touch[a * k + b] / count[a].min(count[b]);
                if mixed <= 0.15 {
                    continue;
                }
                let merges = match alike {
                    Alike::Rgb => {
                        let apart = (0..3)
                            .map(|c| (color[a][c] - color[b][c]).powi(2))
                            .sum::<f64>()
                            .sqrt();
                        mixed > 0.5 && apart < 30.0 || apart < 12.0
                    }
                    Alike::Seen => {
                        let apart = seen_apart(&lab, a, b);
                        mixed > 0.5 && apart < FULL_TONE_ALIKE || apart < FULL_TONE_PATCHES
                    }
                };
                if merges && best.is_none_or(|x| mixed > x.0) {
                    best = Some((mixed, a, b));
                }
            }
        }
        let Some((_, a, b)) = best else { break };
        color[a] = [0, 1, 2]
            .map(|c| (color[a][c] * count[a] + color[b][c] * count[b]) / (count[a] + count[b]));
        if let Some(l) = lab.get_mut(a) {
            *l = oklab(color[a]);
        }
        count[a] += count[b];
        count[b] = 0.0;
        into[b] = a;
        for c in 0..k {
            if c != a && c != b {
                touch[a * k + c] += touch[b * k + c];
                touch[c * k + a] = touch[a * k + c];
            }
        }
    }
    if into.iter().enumerate().all(|(i, &t)| i == t) {
        return q;
    }
    // A colour may have merged into one that merged again: follow each to where it ended up.
    for i in 0..k {
        let mut to = into[i];
        while into[to] != to {
            to = into[to];
        }
        into[i] = to;
    }
    let mut labels = q.labels;
    for l in &mut labels {
        *l = into.get(*l as usize).map_or(*l, |&t| t as u16);
    }
    compact(
        labels,
        color
            .iter()
            .map(|c| [c[0].round() as u8, c[1].round() as u8, c[2].round() as u8])
            .collect(),
    )
}

/// Drop unused palette entries and merge duplicates.
pub(crate) fn compact(mut labels: Vec<u16>, palette: Vec<[u8; 3]>) -> Quantized {
    let mut used = vec![false; palette.len()];
    for &l in &labels {
        if l != TRANSPARENT && (l as usize) < palette.len() {
            used[l as usize] = true;
        }
    }
    let mut remap = vec![0u16; palette.len()];
    let mut out: Vec<[u8; 3]> = vec![];
    for (i, c) in palette.iter().enumerate() {
        if !used[i] {
            continue;
        }
        remap[i] = match out.iter().position(|o| o == c) {
            Some(j) => j as u16,
            None => {
                out.push(*c);
                (out.len() - 1) as u16
            }
        };
    }
    for l in &mut labels {
        if *l != TRANSPARENT {
            *l = remap.get(*l as usize).copied().unwrap_or(*l);
        }
    }
    Quantized {
        labels,
        palette: out,
    }
}

/// The opaque pixels whose colour is the picture's own, not a blend: a pixel is a blend when it
/// lies between the two pixels on opposite sides of it (left and right, above and below, or
/// across a diagonal) that differ by more than 20 levels, which is what anti-aliasing and blur
/// leave along an edge. A line one pixel wide is no blend (the pixels on its two sides are alike),
/// nor is noise.
fn own_colours(rgba: &[[u8; 4]], w: usize, h: usize, alpha_cut: u8) -> Vec<bool> {
    let at = |x: isize, y: isize| -> Option<[f64; 3]> {
        if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
            return None;
        }
        let p = rgba[y as usize * w + x as usize];
        if p[3] < alpha_cut {
            return None;
        }
        Some([f64::from(p[0]), f64::from(p[1]), f64::from(p[2])])
    };
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let Some(p) = at(x as isize, y as isize) else {
                continue;
            };
            let blend = [(1isize, 0isize), (0, 1), (1, 1), (1, -1)]
                .into_iter()
                .any(|(dx, dy)| {
                    let (Some(a), Some(b)) = (
                        at(x as isize - dx, y as isize - dy),
                        at(x as isize + dx, y as isize + dy),
                    ) else {
                        return false;
                    };
                    let d = [0, 1, 2].map(|k| b[k] - a[k]);
                    let len2: f64 = d.iter().map(|v| v * v).sum();
                    if len2 <= 400.0 {
                        return false;
                    }
                    let t = (0..3).map(|k| (p[k] - a[k]) * d[k]).sum::<f64>() / len2;
                    let off2: f64 = (0..3).map(|k| (p[k] - a[k] - t * d[k]).powi(2)).sum();
                    t > 0.06 && t < 0.94 && off2 < len2 / 16.0
                });
            out[y * w + x] = !blend;
        }
    }
    out
}

/// Whether the palette is made from the picture's own colours alone (`own` of `all` opaque
/// pixels), so that the blends along edges take none of its colours. A picture with next to none
/// is all soft edges: there every pixel counts.
fn palette_from_own(own: f64, all: f64) -> bool {
    own >= 0.05 * all && own >= 16.0
}

/// Reduce an RGBA image to a palette according to `params.mode` and `params.palette`.
pub(crate) fn quantize(rgba: &[[u8; 4]], w: usize, h: usize, params: &QuantizeParams) -> Quantized {
    let cut = params.alpha_cut;
    match params.mode {
        TracingMode::BlackAndWhite => {
            let t = params.threshold;
            let labels = rgba
                .iter()
                .map(|p| {
                    if p[3] < cut {
                        TRANSPARENT
                    } else if luma(*p) < t {
                        1
                    } else {
                        0
                    }
                })
                .collect();
            Quantized {
                labels,
                palette: vec![[255, 255, 255], [0, 0, 0]],
            }
        }
        TracingMode::Grayscale => {
            let mut every = [0u64; 256];
            for p in rgba {
                if p[3] >= cut {
                    every[luma(*p) as usize] += 1;
                }
            }
            let levels = kmeans_1d(&every, params.colors.clamp(2, 256) as usize);
            let mut lut = [0u16; 256];
            for (v, slot) in lut.iter_mut().enumerate() {
                *slot = nearest_1d(&levels, v as f64) as u16;
            }
            let labels = rgba
                .iter()
                .map(|p| {
                    if p[3] < cut {
                        TRANSPARENT
                    } else {
                        lut[luma(*p) as usize]
                    }
                })
                .collect();
            let palette = levels
                .iter()
                .map(|&l| {
                    let g = l.round().clamp(0.0, 255.0) as u8;
                    [g, g, g]
                })
                .collect();
            merge_mixed(compact(labels, palette), w, h, &[], Alike::Rgb)
        }
        TracingMode::Color | TracingMode::Exact => {
            let detail = (params.color_detail / 100.0).clamp(0.0, 1.0);
            // 15-bit colour histogram with per-bin sums (exact bin means), fitted to the image's
            // range per channel so that close tones (a dark, low-contrast photo) stay apart.
            let hk = if params.palette == TracingPalette::FullTone {
                HistKey::full_tone(rgba, cut, detail)
            } else {
                HistKey::new(rgba, cut)
            };
            let own = own_colours(rgba, w, h, cut);
            let (mut all, mut every, mut calm) = (
                vec![Bin::default(); 1 << 15],
                vec![Bin::default(); 1 << 15],
                vec![Bin::default(); 1 << 15],
            );
            for (i, p) in rgba.iter().enumerate() {
                if p[3] >= cut {
                    let k = hk.key(p[0], p[1], p[2]);
                    all[k].add(*p);
                    every[k].add(*p);
                    if own.get(i).copied().unwrap_or(false) {
                        calm[k].add(*p);
                    }
                }
            }
            let (all, every, calm) = (used_bins(&all), used_bins(&every), used_bins(&calm));
            let count = |u: &[Used]| u.iter().map(|b| b.weight).sum::<f64>();
            let from = if palette_from_own(count(&calm), count(&every)) {
                &calm
            } else {
                &every
            };
            let flat = if params.palette == TracingPalette::Automatic {
                flat_count(from, detail)
            } else {
                None
            };
            let library =
                params.palette == TracingPalette::DocumentLibrary && !params.swatches.is_empty();
            let reduce = |levels: Option<usize>| -> (Quantized, bool) {
                let mut centers = match levels {
                    Some(n) => flat_palette(from, n),
                    None => color_palette(
                        from,
                        params.palette,
                        params.colors,
                        detail,
                        &params.swatches,
                    ),
                };
                if centers.is_empty() {
                    centers.push([255.0; 3]);
                }
                let mut lut = vec![0u16; 1 << 15];
                let center_labs = labs(&centers);
                let nearest = if library {
                    nearest_library
                } else {
                    nearest_lab
                };
                // A bin takes the color nearest to the mean of the pixels in it that choose the
                // colors, and a bin with none of them the color nearest to the mean of all its
                // pixels. Both lists are in bin order, and every is a subset of all.
                let mut choosing = every.iter().peekable();
                for entry in &all {
                    let c = choosing
                        .next_if(|candidate| candidate.bin == entry.bin)
                        .unwrap_or(entry);
                    lut[entry.bin] = nearest(&center_labs, oklab(c.colour)) as u16;
                }
                let labels = rgba
                    .iter()
                    .map(|p| {
                        if p[3] < cut {
                            TRANSPARENT
                        } else {
                            lut[hk.key(p[0], p[1], p[2])]
                        }
                    })
                    .collect();
                let palette = centers
                    .iter()
                    .map(|c| {
                        [
                            c[0].round().clamp(0.0, 255.0) as u8,
                            c[1].round().clamp(0.0, 255.0) as u8,
                            c[2].round().clamp(0.0, 255.0) as u8,
                        ]
                    })
                    .collect();
                let q = compact(labels, palette);
                if library {
                    return (q, false);
                }
                let alike = if params.palette == TracingPalette::FullTone {
                    Alike::Seen
                } else {
                    Alike::Rgb
                };
                let before = q.palette.len();
                let q = merge_mixed(q, w, h, &[], alike);
                let merged = q.palette.len() < before;
                (q, merged)
            };
            match flat {
                Some((_, Some(levels))) => match reduce(Some(levels)) {
                    (q, false) => q,
                    (_, true) => reduce(None).0,
                },
                _ => reduce(None).0,
            }
        }
    }
}

/// The luminance of white and of black in a Black and White quantisation: what its lightest
/// white pixels and its darkest black ones have (the 98th and 2nd percentiles; pure white and
/// black where a side has no pixel).
pub(crate) fn bw_tones(rgba: &[[u8; 4]], labels: &[u16]) -> [f64; 2] {
    let mut hist = [[0u64; 256]; 2];
    for (p, &l) in rgba.iter().zip(labels) {
        if let Some(h) = hist.get_mut(l as usize) {
            h[((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114 + 500) / 1000)
                .min(255) as usize] += 1;
        }
    }
    let percentile = |h: &[u64; 256], at: f64, none: f64| {
        let total: u64 = h.iter().sum();
        let mut seen = 0;
        for (v, n) in h.iter().enumerate() {
            seen += n;
            if total > 0 && seen as f64 >= at * total as f64 {
                return v as f64;
            }
        }
        none
    };
    [
        percentile(&hist[0], 0.98, 255.0),
        percentile(&hist[1], 0.02, 0.0),
    ]
}

/// A bilateral filter (C. Tomasi and R. Manduchi, "Bilateral Filtering for Gray and Color Images",
/// 1998) that averages noise within a tone while keeping edges where and as sharp as they were.
/// Three rounds, each along rows and then along columns, three pixels at a time. Ported and
/// adapted from craft-trace `smooth.rs`.
pub(crate) fn smoothed(rgba: &[[u8; 4]], w: usize, h: usize) -> Vec<[u8; 4]> {
    const ALIKE: f64 = 20.0;
    let weights: Vec<f64> = (0..=3 * 255 * 255usize)
        .map(|d2| 1.0 / (1.0 + d2 as f64 / (ALIKE * ALIKE)).powi(2))
        .collect();
    let mut cur: Vec<[u8; 4]> = rgba.to_vec();
    if cur.len() != w * h || w == 0 || h == 0 {
        return cur;
    }
    let pass = |src: &[[u8; 4]], along_rows: bool| -> Vec<[u8; 4]> {
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let p = src[y * w + x];
                if p[3] < 128 {
                    out.push(p);
                    continue;
                }
                let near: [Option<[u8; 4]>; 2] = if along_rows {
                    [
                        x.checked_sub(1).map(|xx| src[y * w + xx]),
                        (x + 1 < w).then(|| src[y * w + x + 1]),
                    ]
                } else {
                    [
                        y.checked_sub(1).map(|yy| src[yy * w + x]),
                        (y + 1 < h).then(|| src[(y + 1) * w + x]),
                    ]
                };
                let mut sum = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
                let mut weight = 1.0;
                for q in near.into_iter().flatten().filter(|q| q[3] >= 128) {
                    let d = |k: usize| i32::from(q[k]) - i32::from(p[k]);
                    let d2 = (d(0) * d(0) + d(1) * d(1) + d(2) * d(2)) as usize;
                    let wt = weights.get(d2).copied().unwrap_or(0.0);
                    for k in 0..3 {
                        sum[k] += wt * f64::from(q[k]);
                    }
                    weight += wt;
                }
                out.push([
                    (sum[0] / weight).round().clamp(0.0, 255.0) as u8,
                    (sum[1] / weight).round().clamp(0.0, 255.0) as u8,
                    (sum[2] / weight).round().clamp(0.0, 255.0) as u8,
                    p[3],
                ]);
            }
        }
        out
    };
    for _ in 0..3 {
        cur = pass(&pass(&cur, true), false);
    }
    cur
}

/// Whether an image is continuous tone (a photo or a gradient) rather than flat art: most pixels
/// spread far from a few colours across the colour cube. Simplified from craft-trace
/// `cut_edge::continuous_tone` (the non-neutral tone-curve test is not ported).
pub(crate) fn continuous_tone(rgba: &[[u8; 4]], w: usize, h: usize) -> bool {
    if w == 0 || h == 0 || rgba.len() != w * h {
        return false;
    }
    let hk = HistKey::new(rgba, 128);
    let mut bins = vec![Bin::default(); 1 << 15];
    let (mut opaque, mut neutral) = (0u64, 0u64);
    for p in rgba {
        if p[3] >= 128 {
            bins[hk.key(p[0], p[1], p[2])].add(*p);
            opaque += 1;
            if p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) <= 8 {
                neutral += 1;
            }
        }
    }
    let used = used_bins(&bins);
    // The root-mean-square distance (levels) from the pixels to the nearest of `k` colours.
    let unsaid = |k: usize| {
        let colors = centers(&median_cut(&used, k, 0.0));
        let (mut sum, mut n) = (0.0, 0.0);
        for u in &used {
            let d2 = colors
                .iter()
                .map(|m| (0..3).map(|ch| (m[ch] - u.colour[ch]).powi(2)).sum::<f64>())
                .fold(f64::INFINITY, f64::min);
            sum += d2 * u.weight;
            n += u.weight;
        }
        if n > 0.0 {
            (sum / n).sqrt()
        } else {
            0.0
        }
    };
    let eight = unsaid(8);
    if eight <= 6.0 {
        return false;
    }
    let one = unsaid(1);
    if eight <= 0.065 * one {
        return false;
    }
    let one_line = 20 * neutral >= 19 * opaque;
    if eight > 0.1 * one {
        return !(unsaid(16) <= 0.1 * eight && one_line);
    }
    unsaid(16) > 0.1 * eight && one_line
}

/// Merge whole 4-connected regions, smallest first, into their most common neighbouring label.
/// Transparency is a barrier, and regions that reach only transparency stay intact. Returns the
/// number of pixels whose label changed. Ported and adapted from craft-trace
/// `quantize/denoise.rs` (the `Source`-guided nearest-colour refinement is not ported).
pub(crate) fn denoise(labels: &mut [u16], w: usize, h: usize, min_area: usize) -> usize {
    if min_area <= 1 || w == 0 || h == 0 || w.checked_mul(h) != Some(labels.len()) {
        return 0;
    }
    struct Region {
        label: u16,
        pixels: Vec<usize>,
    }
    let mut at = vec![usize::MAX; labels.len()];
    let mut regions: Vec<Region> = Vec::new();
    let neighbours = |i: usize| {
        let (x, y) = (i % w, i / w);
        [
            (x > 0).then(|| i - 1),
            (x + 1 < w).then(|| i + 1),
            (y > 0).then(|| i - w),
            (y + 1 < h).then(|| i + w),
        ]
    };
    for start in 0..labels.len() {
        if at[start] != usize::MAX || labels[start] == TRANSPARENT {
            continue;
        }
        let id = regions.len();
        let label = labels[start];
        let mut pixels = vec![start];
        at[start] = id;
        let mut cursor = 0;
        while let Some(&i) = pixels.get(cursor) {
            for j in neighbours(i).into_iter().flatten() {
                if at[j] == usize::MAX && labels[j] == label {
                    at[j] = id;
                    pixels.push(j);
                }
            }
            cursor += 1;
        }
        regions.push(Region { label, pixels });
    }
    let mut pending: BinaryHeap<Reverse<(usize, usize)>> = regions
        .iter()
        .enumerate()
        .filter(|(_, r)| r.pixels.len() < min_area)
        .map(|(id, r)| Reverse((r.pixels.len(), id)))
        .collect();
    while let Some(Reverse((area, id))) = pending.pop() {
        if regions[id].pixels.len() != area {
            continue; // absorbed region or an old heap entry for a region that grew
        }
        if area >= min_area {
            break;
        }
        let mut borders: BTreeMap<usize, usize> = BTreeMap::new();
        for &i in &regions[id].pixels {
            for j in neighbours(i).into_iter().flatten() {
                let other = at[j];
                if other != id && other != usize::MAX {
                    *borders.entry(other).or_default() += 1;
                }
            }
        }
        let mut colours: BTreeMap<u16, usize> = BTreeMap::new();
        for (&other, &border) in &borders {
            *colours.entry(regions[other].label).or_default() += border;
        }
        let Some((&colour, _)) = colours
            .iter()
            .max_by_key(|(label, border)| (**border, Reverse(**label)))
        else {
            continue; // an opaque island surrounded only by transparency stays intact
        };
        let Some(target) = borders
            .keys()
            .copied()
            .filter(|&other| regions[other].label == colour)
            .max_by_key(|&other| (regions[other].pixels.len(), Reverse(other)))
        else {
            continue;
        };
        let sources: Vec<_> = std::iter::once(id)
            .chain(
                borders
                    .keys()
                    .copied()
                    .filter(|&other| other != target && regions[other].label == colour),
            )
            .collect();
        for source in sources {
            let pixels = std::mem::take(&mut regions[source].pixels);
            for &i in &pixels {
                at[i] = target;
            }
            regions[target].pixels.extend(pixels);
        }
        if regions[target].pixels.len() < min_area {
            pending.push(Reverse((regions[target].pixels.len(), target)));
        }
    }
    let before = labels.to_vec();
    for region in &regions {
        for &i in &region.pixels {
            labels[i] = region.label;
        }
    }
    before
        .iter()
        .zip(labels.iter())
        .filter(|(a, b)| a != b)
        .count()
}

/// Exact palette: every distinct opaque colour keeps its own palette entry, sorted by colour
/// (the 0.1.x exact-mode palette order).
pub(crate) fn quantize_exact(rgba: &[[u8; 4]], alpha_cut: u8) -> Quantized {
    let colours: BTreeSet<[u8; 3]> = rgba
        .iter()
        .filter(|p| p[3] >= alpha_cut)
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    let palette: Vec<[u8; 3]> = colours.into_iter().collect();
    let index: HashMap<[u8; 3], u16> = palette
        .iter()
        .enumerate()
        .map(|(i, &c)| (c, i as u16))
        .collect();
    let labels = rgba
        .iter()
        .map(|p| {
            if p[3] < alpha_cut {
                TRANSPARENT
            } else {
                index[&[p[0], p[1], p[2]]]
            }
        })
        .collect();
    Quantized { labels, palette }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_of_gray_is_on_the_lightness_axis() {
        let lab = oklab([128.0, 128.0, 128.0]);
        assert!((lab[1]).abs() < 1e-3 && (lab[2]).abs() < 1e-3);
        assert!(lab[0] > 50.0 && lab[0] < 60.0, "{lab:?}");
        let black = oklab([0.0, 0.0, 0.0]);
        let white = oklab([255.0, 255.0, 255.0]);
        assert!(black[0].abs() < 1e-6 && (white[0] - 100.0).abs() < 1e-3);
    }

    #[test]
    fn grayscale_kmeans_keeps_two_levels_apart() {
        // Left half 50, right half 200: two colours asked for, the means are returned.
        let mut rgba = Vec::new();
        for _ in 0..10 {
            for x in 0..20 {
                let v = if x < 10 { 50u8 } else { 200 };
                rgba.push([v, v, v, 255]);
            }
        }
        let params = QuantizeParams {
            mode: TracingMode::Grayscale,
            palette: TracingPalette::Limited,
            colors: 2,
            color_detail: 50.0,
            threshold: 128,
            swatches: vec![],
            alpha_cut: 128,
        };
        let q = quantize(&rgba, 20, 10, &params);
        assert_eq!(q.palette, vec![[50, 50, 50], [200, 200, 200]]);
        assert_eq!(q.labels[0], 0);
        assert_eq!(q.labels[19], 1);
        assert_eq!(q.labels.iter().filter(|&&l| l == 0).count(), 100);
    }

    #[test]
    fn black_and_white_thresholds_luminance_and_alpha() {
        let rgba = [
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [100, 100, 100, 255],
            [0, 0, 0, 10],
        ];
        let params = QuantizeParams {
            mode: TracingMode::BlackAndWhite,
            palette: TracingPalette::Exact,
            colors: 2,
            color_detail: 50.0,
            threshold: 128,
            swatches: vec![],
            alpha_cut: 128,
        };
        let q = quantize(&rgba, 4, 1, &params);
        assert_eq!(q.palette, vec![[255, 255, 255], [0, 0, 0]]);
        assert_eq!(q.labels, vec![1, 0, 1, TRANSPARENT]);
    }

    #[test]
    fn limited_palette_reduces_colours_to_the_requested_count() {
        let mut rgba = Vec::new();
        for i in 0..64u32 {
            rgba.push([
                (i * 4) as u8,
                (255 - i * 4) as u8,
                ((i * 7) % 256) as u8,
                255,
            ]);
        }
        let params = QuantizeParams {
            mode: TracingMode::Color,
            palette: TracingPalette::Limited,
            colors: 6,
            color_detail: 50.0,
            threshold: 128,
            swatches: vec![],
            alpha_cut: 128,
        };
        let q = quantize(&rgba, 64, 1, &params);
        assert!(q.palette.len() <= 6, "{} colours", q.palette.len());
        assert_eq!(q.labels.len(), 64);
        // Deterministic.
        let again = quantize(&rgba, 64, 1, &params);
        assert_eq!(q, again);
    }

    #[test]
    fn document_library_uses_the_supplied_swatches_exactly() {
        let swatches = vec![[255, 0, 0], [0, 0, 255]];
        let rgba = [[250, 10, 10, 255], [10, 10, 240, 255], [10, 10, 240, 255]];
        let params = QuantizeParams {
            mode: TracingMode::Color,
            palette: TracingPalette::DocumentLibrary,
            colors: 8,
            color_detail: 50.0,
            threshold: 128,
            swatches,
            alpha_cut: 128,
        };
        let q = quantize(&rgba, 3, 1, &params);
        assert_eq!(q.palette.len(), 2);
        assert!(q.palette.contains(&[255, 0, 0]));
        assert!(q.palette.contains(&[0, 0, 255]));
        assert_eq!(q.labels[1], q.labels[2]);
        assert_ne!(q.labels[0], q.labels[1]);
    }

    #[test]
    fn automatic_flat_art_keeps_its_few_colours() {
        // Four flat colours in four quadrants, anti-aliased blends along the borders.
        let colours = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
        let (w, h) = (40usize, 40usize);
        let mut rgba = vec![[0u8; 4]; w * h];
        for y in 0..h {
            for x in 0..w {
                let c = colours[(y >= 20) as usize * 2 + (x >= 20) as usize];
                rgba[y * w + x] = [c[0], c[1], c[2], 255];
            }
        }
        // A couple of blend pixels along the middle seams.
        for i in 0..h {
            rgba[i * w + 19] = [128, 128, 0, 255];
        }
        let params = QuantizeParams {
            mode: TracingMode::Color,
            palette: TracingPalette::Automatic,
            colors: 6,
            color_detail: 50.0,
            threshold: 128,
            swatches: vec![],
            alpha_cut: 128,
        };
        let q = quantize(&rgba, w, h, &params);
        for c in colours {
            assert!(q.palette.contains(&c), "missing {c:?} in {:?}", q.palette);
        }
    }

    #[test]
    fn noise_removal_merges_a_speck_into_its_neighbour() {
        let (w, h) = (8usize, 8usize);
        let mut labels = vec![0u16; w * h];
        labels[4 * w + 3] = 1;
        let changed = denoise(&mut labels, w, h, 2);
        assert_eq!(changed, 1);
        assert!(labels.iter().all(|&l| l == 0));
        // A 2x2 block survives a floor of 2.
        let mut labels = vec![0u16; w * h];
        for y in 1..3 {
            for x in 5..7 {
                labels[y * w + x] = 1;
            }
        }
        assert_eq!(denoise(&mut labels, w, h, 2), 0);
        assert_eq!(labels.iter().filter(|&&l| l == 1).count(), 4);
    }

    #[test]
    fn noise_removal_merges_into_the_most_common_neighbour() {
        // A speck of colour 2 touching colour 1 on one side and colour 0 on three.
        let (w, h) = (6usize, 6usize);
        let mut labels = vec![0u16; w * h];
        for y in 0..h {
            labels[y * w + 5] = 1;
        }
        labels[2 * w + 4] = 2;
        denoise(&mut labels, w, h, 2);
        assert_eq!(labels[2 * w + 4], 0);
    }

    #[test]
    fn smoothing_keeps_an_edge_and_removes_noise_within_a_tone() {
        let mut rgba = Vec::with_capacity(40 * 20);
        for y in 0..20u32 {
            for x in 0..40u32 {
                let mut n = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
                n ^= n >> 15;
                n = n.wrapping_mul(0x2C1B_3C6D);
                let n = ((n >> 12) % 13) as u8;
                let v = if x < 20 { 54 + n } else { 154 + n };
                rgba.push([v, v, v, 255]);
            }
        }
        let out = smoothed(&rgba, 40, 20);
        let spread = |x0: usize, x1: usize| {
            let mut lo = u8::MAX;
            let mut hi = 0u8;
            for y in 0..20 {
                for x in x0..x1 {
                    let v = out[y * 40 + x][0];
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            hi - lo
        };
        assert!(spread(0, 20) <= 6 && spread(20, 40) <= 6);
        assert!(out[10 * 40 + 19][0] < 70 && out[10 * 40 + 20][0] > 150);
    }

    #[test]
    fn merge_mixed_merges_only_mixed_colors_that_look_alike() {
        let mixed = |a: [u8; 3], b: [u8; 3]| Quantized {
            labels: (0..16 * 16)
                .map(|i| ((i % 16 + i / 16) % 2) as u16)
                .collect(),
            palette: vec![a, b],
        };
        let colors = |q: Quantized, alike: Alike| merge_mixed(q, 16, 16, &[], alike).palette.len();
        let (gray, green) = ([128, 128, 128], [128, 150, 128]);
        assert_eq!(colors(mixed(gray, green), Alike::Rgb), 1);
        assert_eq!(colors(mixed(gray, green), Alike::Seen), 2);
        assert_eq!(colors(mixed(gray, [131; 3]), Alike::Rgb), 1);
        assert_eq!(colors(mixed(gray, [131; 3]), Alike::Seen), 1);
        let halves = Quantized {
            labels: (0..16 * 16).map(|i| u16::from(i % 16 >= 8)).collect(),
            palette: vec![[128; 3], [131; 3]],
        };
        assert_eq!(colors(halves.clone(), Alike::Rgb), 2);
        assert_eq!(colors(halves, Alike::Seen), 2);
    }

    #[test]
    fn continuous_tone_tells_a_photo_like_ramp_from_flat_art() {
        let flat: Vec<[u8; 4]> = (0..16 * 16)
            .map(|i| {
                let c = if (i % 16) < 8 {
                    [255, 0, 0]
                } else {
                    [0, 0, 255]
                };
                [c[0], c[1], c[2], 255]
            })
            .collect();
        assert!(!continuous_tone(&flat, 16, 16));
        let ramp: Vec<[u8; 4]> = (0..64 * 64)
            .map(|i| {
                let (x, y) = (i % 64, i / 64);
                [(x * 4) as u8, (y * 4) as u8, ((x + y) * 2) as u8, 255]
            })
            .collect();
        assert!(continuous_tone(&ramp, 64, 64));
    }

    #[test]
    fn full_tone_makes_one_color_per_step_of_color_detail() {
        let ramp: Vec<Used> = (0..256)
            .map(|g| Used {
                bin: g,
                colour: [g as f64; 3],
                weight: 1200.0,
            })
            .collect();
        let colors =
            |detail: f64| color_palette(&ramp, TracingPalette::FullTone, 64, detail, &[]).len();
        assert_eq!(colors(0.85), 85);
        assert_eq!(colors(0.40), 40);
    }
}
