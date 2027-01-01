//! The enhanced tracing pipeline (all modes other than `Exact`): quantise → smooth → remove noise
//! → follow boundaries → place sub-pixel edges → fit curves/shapes → emit Eikogram draws.
//!
//! Adapted from the craft-trace pipeline (`craft-libs/crates/trace/src/pipeline.rs`,
//! `layers.rs`, `fit.rs`, `shapes.rs`, `centerline.rs`), Copyright (c) 2026 ArtCraft Team and the
//! craft-libs contributors, MIT OR Apache-2.0 (see the repository NOTICE).

use super::centerline;
use super::contour;
use super::fit::fit_loop;
use super::geom::{seg_dist, Pt, SubPath};
use super::outline::Style;
use super::quantize::{self, QuantizeParams, Quantized, TRANSPARENT};
use super::restore::RestoreParams;
use super::shapes::{self, TracedShape};
use super::subpixel::{Crack, EDGE_STEP};
use super::{TracingError, TracingMethod, TracingMode, TracingOptions, TracingPalette};
use crate::drawing::{Canvas, Draw, DrawBody, Drawing, PathDraw, PathProgram, Preamble};
use crate::geometry::{CoordJoin, PathGeometry, Segment};
use crate::paint::{Arrangement, Color, Fill, LineCap, LineJoin, PathPaint, Stroke, Width};
use crate::projection::LossReport;

/// Whether a palette colour is left out by `ignore_white` (the white/near-white test of
/// craft-trace: every channel at least 245).
fn is_white(c: [u8; 3]) -> bool {
    c.iter().all(|&v| v >= 245)
}

/// The outline style derived from the public options: Paths sets how closely curves follow the
/// edge (0.08 px at 100, 0.33 px at 50, 0.78 px at 0), Corners the turn that makes a corner
/// (35° at 100, 90° at 0). Straight edges are always lines; `snap_curves_to_lines` also
/// straightens slightly curved runs, makes parts of circles true arcs, and makes lines within
/// 2.5° of level or upright exactly so.
fn outline_style(options: &TracingOptions) -> Style {
    let unit = |v: f64, default: f64| {
        if v.is_finite() {
            (v / 100.0).clamp(0.0, 1.0)
        } else {
            default
        }
    };
    let snap = options.snap_curves_to_lines;
    Style {
        step: 0.25,
        tol: 0.08 + 0.7 * (1.0 - unit(options.paths, 0.5)).powf(1.5),
        corner_deg: 90.0 - 55.0 * unit(options.corners, 0.75),
        snap: true,
        arcs: snap,
        line_tol: if snap { 0.5 } else { 0.2 },
        circle_tol: if snap { 0.3 } else { 0.15 },
        restore: Some(RestoreParams::default()),
        check_step: 0.15,
        upright: snap,
        ..Style::default()
    }
}

/// The edge-reading state for one trace: the quantised labels, the palette, the working pixels,
/// and the Black-and-White tones. Ports `Layers::{shift, shift_one_side, step, junction,
/// neighbour}` from craft-trace `layers.rs`.
struct EdgeReader<'a> {
    labels: &'a [u16],
    palette: &'a [[u8; 3]],
    rgba: &'a [[u8; 4]],
    w: usize,
    h: usize,
    mode: TracingMode,
    threshold: u8,
    bw_tones: [f64; 2],
}

impl EdgeReader<'_> {
    fn neighbour(&self, c: Crack) -> u32 {
        c.at(1)
            .and_then(|i| self.labels.get(i))
            .map_or(u32::from(TRANSPARENT), |&l| u32::from(l))
    }

    /// The junction at pixel corner `(x, y)`, if there is one: where three or four regions
    /// meet, or two parts of a region touch by the corner only, or an edge reaches the image's
    /// border. It lies at the corner, moved across by what the edges that run up and down from it
    /// say, and up or down by what those to its left and right say (the mean, where there are
    /// two). It depends on the corner alone, so every region around it gets the same point; on
    /// the image's border it stays on the border.
    fn junction(&self, x: i32, y: i32) -> Option<Pt> {
        let label = |px: i32, py: i32| {
            Crack::new((px, py), (1, 0), self.w, self.h)
                .at(0)
                .and_then(|i| self.labels.get(i).copied())
        };
        let around = [
            label(x - 1, y - 1),
            label(x, y - 1),
            label(x, y),
            label(x - 1, y),
        ];
        let edges = (0..4).filter(|&i| around[i] != around[(i + 1) % 4]).count();
        let apart = |a: usize, b: usize, c: usize, d: usize| {
            around[a] == around[c] && around[b] != around[a] && around[d] != around[a]
        };
        let touching = apart(0, 1, 2, 3) || apart(1, 2, 3, 0);
        if edges < 3 && !touching {
            return None;
        }
        let shift = |a: (i32, i32), step: (i32, i32)| {
            let (la, lb) = (label(a.0, a.1)?, label(a.0 + step.0, a.1 + step.1)?);
            (la != lb).then(|| {
                self.shift(Crack::new(a, step, self.w, self.h))
                    .clamp(-0.5, 0.5)
            })
        };
        let mean = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => (a + b) / 2.0,
            (Some(v), None) | (None, Some(v)) => v,
            (None, None) => 0.0,
        };
        let dx = mean(shift((x - 1, y - 1), (1, 0)), shift((x - 1, y), (1, 0)));
        let dy = mean(shift((x - 1, y - 1), (0, 1)), shift((x, y - 1), (0, 1)));
        Some(Pt::new(f64::from(x) + dx, f64::from(y) + dy))
    }

    /// How far the edge lies from a crack between two pixels, towards the outside one (−0.5 to
    /// 0.5). The estimate is read from each side of the crack and the two readings averaged, so
    /// that the shift is exactly antisymmetric and both regions of a crack get the same points.
    fn shift(&self, c: Crack) -> f64 {
        (self.shift_one_side(c) - self.shift_one_side(c.flipped())) / 2.0
    }

    fn own_color(&self, l: u16) -> Option<[f64; 3]> {
        self.palette.get(l as usize).map(|c| c.map(f64::from))
    }

    fn shift_one_side(&self, c: Crack) -> f64 {
        let label = |k: i32| {
            c.at(k)
                .and_then(|i| self.labels.get(i).copied())
                .filter(|&l| l != TRANSPARENT)
        };
        let (Some(la), Some(lb)) = (label(0), label(1)) else {
            return 0.0;
        };
        if la == lb {
            return 0.0;
        }
        let bw = self.mode == TracingMode::BlackAndWhite;
        // Black and White: black is the image's black; white is the lightest pixel within a few
        // pixels of the crack, the paper as it is here.
        let black = self.bw_tones[1];
        let white = if bw {
            let light = (-3..=4)
                .filter_map(|k| c.at(k).and_then(|i| self.rgba.get(i)))
                .map(|p| {
                    (f64::from(p[0]) * 299.0 + f64::from(p[1]) * 587.0 + f64::from(p[2]) * 114.0)
                        / 1000.0
                });
            light
                .fold(f64::NEG_INFINITY, f64::max)
                .clamp((black + 32.0).min(self.bw_tones[0]), self.bw_tones[0])
        } else {
            self.bw_tones[0]
        };
        let (ca, cb) = if bw {
            let tone = |l: u16| [if l == 1 { black } else { white }; 3];
            (tone(la), tone(lb))
        } else {
            let (Some(ca), Some(cb)) = (self.own_color(la), self.own_color(lb)) else {
                return 0.0;
            };
            (ca, cb)
        };
        let d = [0, 1, 2].map(|k| cb[k] - ca[k]);
        let len2: f64 = d.iter().map(|v| v * v).sum();
        if len2 <= 0.0 {
            return 0.0;
        }
        let gray = self.mode == TracingMode::Grayscale;
        // How much of the inside tone (0 to 1) the pixel `k` steps out has; none off the image.
        let inside = |k: i32| {
            let Some(p) = c.at(k).and_then(|i| self.rgba.get(i).copied()) else {
                return 0.0;
            };
            let p = if gray {
                [f64::from(quantize::luma(p)); 3]
            } else {
                [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
            };
            let p = if bw {
                [(p[0] * 299.0 + p[1] * 587.0 + p[2] * 114.0) / 1000.0; 3]
            } else {
                p
            };
            1.0 - ((0..3).map(|k| (p[k] - ca[k]) * d[k]).sum::<f64>() / len2).clamp(0.0, 1.0)
        };
        // The edge from a thin run of `n` pixels starting at pixel `from` and going `dir`, by the
        // amounts `tone` of the run's own tone in it and in the two pixels at either end of it.
        // Returns the run's middle and width, measured from the crack towards the outside.
        let thin = |from: i32, dir: i32, n: i32, tone: &dyn Fn(i32) -> f64| {
            let (near, far) = (from - dir, from + n * dir);
            let mut cells: Vec<(i32, f64)> = (0..n)
                .map(|j| from + j * dir)
                .chain([near, far])
                .map(|k| (k, tone(k)))
                .collect();
            for (edge, out) in [(near, -dir), (far, dir)] {
                if label(edge + out) == label(edge) {
                    cells.push((edge + out, tone(edge + out).min(tone(edge))));
                }
            }
            let width: f64 = cells.iter().map(|c| c.1).sum();
            // Pixel `k`'s centre is `k - 0.5` from the crack.
            (width > 1e-6).then(|| {
                (
                    cells
                        .iter()
                        .map(|c| c.1 * (f64::from(c.0) - 0.5))
                        .sum::<f64>()
                        / width,
                    width,
                )
            })
        };
        // How deep each side is here: up to three pixels of its own label, then the other's.
        let depth = |dir: i32, own: u16, other: u16| {
            let start = if dir < 0 { 0 } else { 1 };
            let n = (1..=3)
                .take_while(|j| label(start + j * dir) == Some(own))
                .count() as i32
                + 1;
            (n <= 3 && label(start + n * dir) == Some(other)).then_some(n)
        };
        let mut steep = 1.0;
        let mut shift = if let Some((middle, width)) =
            depth(-1, la, lb).and_then(|n| thin(0, -1, n, &inside))
        {
            middle + width / 2.0
        } else if let Some((middle, width)) =
            depth(1, lb, la).and_then(|n| thin(1, 1, n, &|k| 1.0 - inside(k)))
        {
            middle - width / 2.0
        } else {
            let (a1, b1) = (1.0 - inside(0), inside(1));
            let a2 = (label(-1) == Some(la)).then(|| (1.0 - inside(-1)).min(a1));
            let b2 = (label(2) == Some(lb)).then(|| inside(2).min(b1));
            // The edge's steepness per pixel: the square of the change over two pixels (1 for an
            // anti-aliased edge, less for a blurred one).
            let change = [a2.map(|v| 1.0 - v - b1), b2.map(|v| 1.0 - a1 - v)]
                .into_iter()
                .flatten()
                .fold(f64::NAN, f64::max);
            if !change.is_nan() {
                steep = (change * change).clamp(0.35, 1.0);
            }
            b1 + b2.unwrap_or(0.0) - a1 - a2.unwrap_or(0.0)
        };
        if bw {
            // The share of black at which a pixel turns black.
            let turn =
                ((white - f64::from(self.threshold)) / (white - black).max(1.0)).clamp(0.02, 0.98);
            shift += if la == 1 { 1.0 } else { -1.0 } * (0.5 - turn) / steep;
        }
        shift
    }

    /// What the image does across a crack, for `subpixel::low_contrast`.
    fn step(&self, c: Crack) -> [f64; 5] {
        let label = |k: i32| {
            c.at(k)
                .and_then(|i| self.labels.get(i).copied())
                .filter(|&l| l != TRANSPARENT)
        };
        let (Some(la), Some(lb)) = (label(0), label(1)) else {
            return EDGE_STEP;
        };
        if la == lb || self.mode == TracingMode::BlackAndWhite {
            return EDGE_STEP;
        }
        let (Some(ca), Some(cb)) = (self.own_color(la), self.own_color(lb)) else {
            return EDGE_STEP;
        };
        let d = [0, 1, 2].map(|k| cb[k] - ca[k]);
        let len2: f64 = d.iter().map(|v| v * v).sum();
        if len2 <= 0.0 {
            return EDGE_STEP;
        }
        let gray = self.mode == TracingMode::Grayscale;
        let pixel = |k: i32, l: Option<u16>| {
            label(k).filter(|&x| l.is_none_or(|l| x == l))?;
            let p = c.at(k).and_then(|i| self.rgba.get(i).copied())?;
            Some(if gray {
                [f64::from(quantize::luma(p)); 3]
            } else {
                [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
            })
        };
        let mean = |ks: [i32; 2], l: Option<u16>| {
            let (mut sum, mut n) = ([0.0; 3], 0.0);
            for p in ks.iter().map_while(|&k| pixel(k, l)) {
                for (s, v) in sum.iter_mut().zip(p) {
                    *s += v;
                }
                n += 1.0;
            }
            (n > 0.0).then(|| sum.map(|s| s / n))
        };
        let distance =
            |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| (b[k] - a[k]).powi(2)).sum::<f64>().sqrt();
        let along =
            |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| (b[k] - a[k]) * d[k]).sum::<f64>() / len2;
        let (Some(a), Some(b)) = (mean([-1, -2], Some(la)), mean([2, 3], Some(lb))) else {
            return EDGE_STEP;
        };
        let far = match (mean([-3, -4], None), mean([4, 5], None)) {
            (Some(a), Some(b)) => along(a, b),
            _ => f64::NAN,
        };
        let (mut within, mut sides) = (0.0, 0.0);
        for ([j, k], l) in [([-1, -2], la), ([2, 3], lb)] {
            if let (Some(p), Some(q)) = (pixel(j, Some(l)), pixel(k, Some(l))) {
                within += distance(p, q);
                sides += 1.0;
            }
        }
        let within = if sides > 0.0 {
            within / sides
        } else {
            f64::NAN
        };
        let near = along(a, b);
        [near, far, near * len2.sqrt(), distance(a, b), within]
    }
}

/// One emitted subpath: a fitted Bézier subpath, or an exact ellipse drawn with arcs.
enum OutSub {
    Path(SubPath),
    Ellipse {
        center: Pt,
        rx: f64,
        ry: f64,
        rotation: f64,
        positive: bool,
    },
}

impl OutSub {
    fn vertex_count(&self) -> usize {
        match self {
            OutSub::Path(sp) => sp.anchors.len().max(3),
            OutSub::Ellipse { .. } => 4,
        }
    }
}

fn shape_out(shape: TracedShape, positive: bool) -> OutSub {
    match shape {
        TracedShape::Ellipse {
            center,
            rx,
            ry,
            rotation,
        } => OutSub::Ellipse {
            center,
            rx,
            ry,
            rotation,
            positive,
        },
        other => {
            let mut path = other.path();
            if (path.signed_area() >= 0.0) != positive {
                path.reverse();
            }
            OutSub::Path(path)
        }
    }
}

/// Append one closed or open subpath as `MoveTo` / `LineTo` / `CubicTo` / `Close` segments.
fn push_subpath(geometry: &mut PathGeometry, sp: &SubPath) {
    let Some(first) = sp.anchors.first() else {
        return;
    };
    geometry.push(Segment::MoveTo {
        x: first.p.x,
        y: first.p.y,
    });
    let n = sp.anchors.len();
    let count = sp.segment_count();
    for i in 0..count {
        let seg = sp.segment(i);
        let a = &sp.anchors[i % n];
        let b = &sp.anchors[(i + 1) % n];
        let straight = seg_dist(a.h_out, a.p, b.p) < 1e-6 && seg_dist(b.h_in, a.p, b.p) < 1e-6;
        if straight {
            // A closed subpath's final straight piece back to the start is drawn by `Close`.
            if sp.closed && i + 1 == count && seg[3].distance(first.p) < 1e-9 {
                continue;
            }
            geometry.push(Segment::LineTo {
                x: seg[3].x,
                y: seg[3].y,
            });
        } else {
            geometry.push(Segment::CubicTo {
                x1: seg[1].x,
                y1: seg[1].y,
                x2: seg[2].x,
                y2: seg[2].y,
                x: seg[3].x,
                y: seg[3].y,
            });
        }
    }
    if sp.closed {
        geometry.push(Segment::Close);
    }
}

/// Append an exact ellipse as four `ArcTo` quarter arcs, in the requested winding.
fn push_ellipse_arcs(
    geometry: &mut PathGeometry,
    center: Pt,
    rx: f64,
    ry: f64,
    rotation: f64,
    positive: bool,
) {
    let sign = if positive { 1.0 } else { -1.0 };
    let ra = rotation.to_radians();
    let (s, c) = ra.sin_cos();
    let point = |theta: f64| {
        let (x, y) = (rx * theta.cos(), ry * theta.sin());
        Pt::new(center.x + x * c - y * s, center.y + x * s + y * c)
    };
    let p0 = point(0.0);
    geometry.push(Segment::MoveTo { x: p0.x, y: p0.y });
    for i in 0..4 {
        let theta = sign * (i + 1) as f64 * std::f64::consts::FRAC_PI_2;
        let p = point(theta);
        geometry.push(Segment::ArcTo {
            rx,
            ry,
            rotation: rotation.rem_euclid(360.0),
            large: false,
            sweep: positive,
            x: p.x,
            y: p.y,
        });
    }
    geometry.push(Segment::Close);
}

fn fill_paint(color: [u8; 3]) -> PathPaint {
    PathPaint {
        fill: Some(Fill::solid(Color::new(color[0], color[1], color[2]))),
        stroke: None,
        clip: None,
        stroke_from_fill: false,
        #[cfg(feature = "gradients")]
        opacity: 1.0,
    }
}

fn stroke_paint(color: [u8; 3], width: f64, round: bool) -> PathPaint {
    PathPaint {
        fill: None,
        stroke: Some(Stroke::Solid {
            color: Color::new(color[0], color[1], color[2]),
            width: Width::Scaled(width),
            dash: None,
            cap: Some(if round { LineCap::Round } else { LineCap::Butt }),
            join: Some(LineJoin::Round),
            #[cfg(feature = "gradients")]
            opacity: 1.0,
        }),
        clip: None,
        stroke_from_fill: false,
        #[cfg(feature = "gradients")]
        opacity: 1.0,
    }
}

fn build_geometry(subs: &[OutSub]) -> PathGeometry {
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    for sub in subs {
        match sub {
            OutSub::Path(sp) => push_subpath(&mut geometry, sp),
            OutSub::Ellipse {
                center,
                rx,
                ry,
                rotation,
                positive,
            } => push_ellipse_arcs(&mut geometry, *center, *rx, *ry, *rotation, *positive),
        }
    }
    geometry
}

fn path_draw(paint: PathPaint, geometry: PathGeometry, closed: bool) -> Draw {
    Draw {
        paint,
        arrangement: Arrangement::RegionFillFirst,
        body: DrawBody::Path(PathDraw {
            geometry,
            program: Some(if closed {
                PathProgram::MultiContour { closed: true }
            } else {
                PathProgram::CurvesPerContour
            }),
        }),
        ..Draw::default()
    }
}

/// Traces a surface through the enhanced pipeline (every mode other than `Exact`).
///
/// `report` already carries the surface colour-space entry; new losses are pushed onto it.
pub(crate) fn trace_enhanced(
    width: usize,
    height: usize,
    surface_width: u32,
    surface_height: u32,
    rgba: &[[u8; 4]],
    options: &TracingOptions,
    report: &mut LossReport,
) -> Result<Drawing, TracingError> {
    let mode = options.mode;
    let alpha_cut = options.alpha_threshold.max(128);

    // Partial-alpha accounting (against the effective cut used by the enhanced modes).
    let mut partial_total: u64 = 0;
    let mut partial_flattened: u64 = 0;
    let mut partial_dropped: u64 = 0;
    let mut distinct_set: std::collections::BTreeSet<[u8; 3]> = std::collections::BTreeSet::new();
    for pixel in rgba {
        let alpha = pixel[3];
        if alpha == 0 {
            continue;
        }
        if alpha < 255 {
            partial_total += 1;
            if alpha < alpha_cut {
                partial_dropped += 1;
            } else {
                partial_flattened += 1;
            }
        }
        if alpha >= alpha_cut {
            distinct_set.insert([pixel[0], pixel[1], pixel[2]]);
        }
    }
    let distinct = distinct_set.len();
    if partial_total > 0 {
        report.push(
            "partial-alpha",
            format!(
                "{partial_total} antialiased/partial-alpha pixel(s) (0 < alpha < 255): \
                 {partial_flattened} flattened to opaque RGB, {partial_dropped} treated as \
                 background (alpha_threshold {alpha_cut})"
            ),
        );
    }

    // Continuous-tone smoothing (photos, gradients): only for the quantising colour modes.
    let mut work: Vec<[u8; 4]> = rgba.to_vec();
    let smooth = match mode {
        TracingMode::Grayscale => quantize::continuous_tone(&work, width, height),
        TracingMode::Color => {
            options.palette != TracingPalette::Exact
                && quantize::continuous_tone(&work, width, height)
        }
        _ => false,
    };
    if smooth {
        work = quantize::smoothed(&work, width, height);
        report.push(
            "smooth-filter",
            "continuous-tone image smoothed with an edge-preserving bilateral filter before quantisation",
        );
    }

    // Quantisation.
    let mut qparams = QuantizeParams {
        mode,
        palette: options.palette,
        colors: options.colors,
        color_detail: options.color_detail,
        threshold: options.threshold,
        swatches: options.swatches.clone(),
        alpha_cut,
    };
    let mut quantised = false;
    let mut q: Quantized;
    match mode {
        TracingMode::Exact => unreachable!("exact mode is traced by the 0.1.x pipeline"),
        TracingMode::BlackAndWhite => {
            q = quantize::quantize(&work, width, height, &qparams);
            report.push(
                "thresholded",
                format!(
                    "{distinct} distinct colour(s) reduced to black and white at luminance threshold {}",
                    options.threshold
                ),
            );
        }
        TracingMode::Grayscale => {
            q = quantize::quantize(&work, width, height, &qparams);
            if distinct > q.palette.len() {
                report.push(
                    "grayscale",
                    format!(
                        "{distinct} distinct colour(s) reduced to {} gray level(s)",
                        q.palette.len()
                    ),
                );
            }
        }
        TracingMode::Color => {
            if options.palette == TracingPalette::Exact {
                match options.max_colors {
                    Some(limit) if distinct > limit => {
                        qparams.palette = TracingPalette::Limited;
                        qparams.colors = limit as u32;
                        q = quantize::quantize(&work, width, height, &qparams);
                        quantised = true;
                    }
                    _ => q = quantize::quantize_exact(&work, alpha_cut),
                }
            } else {
                q = quantize::quantize(&work, width, height, &qparams);
                quantised = q.palette.len() < distinct;
            }
        }
    }
    if quantised {
        report.push(
            "color-quantization",
            format!(
                "{distinct} distinct colour(s) quantised to {} (palette {:?}, colors {})",
                q.palette.len(),
                options.palette,
                options.colors
            ),
        );
    }
    if distinct > options.color_bands_threshold && mode != TracingMode::BlackAndWhite {
        report.push(
            "color-bands",
            format!(
                "{distinct} distinct colours traced as flat regions; \
                 non-flat gradients render as colour bands"
            ),
        );
    }

    // Noise removal: merge whole 4-connected regions below the noise floor (before Ignore
    // White, so a speck in the background merges into it, as in craft-trace).
    let mut noise_merged: usize = 0;
    if options.noise > 1 {
        noise_merged = quantize::denoise(&mut q.labels, width, height, options.noise as usize);
    }

    // Ignore White: drop the areas of near-white palette colours.
    if options.ignore_white && !q.palette.is_empty() {
        let ignored: Vec<bool> = q.palette.iter().map(|&c| is_white(c)).collect();
        let mut changed = false;
        for l in &mut q.labels {
            if *l != TRANSPARENT && ignored.get(*l as usize).copied().unwrap_or(false) {
                *l = TRANSPARENT;
                changed = true;
            }
        }
        if changed {
            q = quantize::compact(q.labels, q.palette);
        }
    }

    if options.method == TracingMethod::Overlapping {
        report.push(
            "overlap-flattened",
            "overlapping layers are not implemented; the trace used abutting layers",
        );
    }

    // Layers bottom-first: largest area first (ties by palette index).
    let mut counts = vec![0usize; q.palette.len()];
    for &l in &q.labels {
        if l != TRANSPARENT && (l as usize) < counts.len() {
            counts[l as usize] += 1;
        }
    }
    let mut order: Vec<usize> = (0..q.palette.len()).filter(|&i| counts[i] > 0).collect();
    order.sort_by(|&a, &b| counts[b].cmp(&counts[a]).then(a.cmp(&b)));

    let bw_tones = if mode == TracingMode::BlackAndWhite {
        quantize::bw_tones(&work, &q.labels)
    } else {
        [255.0, 0.0]
    };
    let reader = EdgeReader {
        labels: &q.labels,
        palette: &q.palette,
        rgba: &work,
        w: width,
        h: height,
        mode,
        threshold: options.threshold,
        bw_tones,
    };
    let across = |c: Crack| (reader.shift(c), reader.neighbour(c), reader.step(c));
    let junction = |x: i32, y: i32| reader.junction(x, y);
    let style = outline_style(options);

    let emit_fills = options.fills || !options.strokes;
    let outline_stroke = options.strokes && !options.fills;

    let mut emitted: Vec<Draw> = Vec::new();
    let mut emitted_contours: usize = 0;
    let mut emitted_vertices: usize = 0;
    let mut skipped_contour_components: usize = 0;
    let mut skipped_vertex_components: usize = 0;
    let mut small_regions: usize = 0;
    let mut small_region_pixels: usize = 0;
    let mut noise_dropped_holes: usize = 0;

    for &ci in &order {
        let color = q.palette[ci];
        let mut thin = vec![false; width * height];
        let mut lines: Vec<centerline::Line> = Vec::new();
        if options.strokes {
            let ink = if mode == TracingMode::BlackAndWhite {
                [bw_tones[usize::from(ci == 1)]; 3]
            } else {
                color.map(f64::from)
            };
            let (t, l) = centerline::lines(
                &q.labels,
                ci as u16,
                width,
                height,
                options.stroke_width,
                &work,
                ink,
                &style,
            );
            thin = t;
            lines = l;
        }

        if emit_fills {
            let mut mask = vec![false; width * height];
            for (i, m) in mask.iter_mut().enumerate() {
                *m = q.labels[i] == ci as u16 && !thin[i];
            }
            let comps = contour::trace_mask(&mask, width, height);
            for comp in &comps {
                let area = comp.pixels;
                if area < options.min_region_area as usize {
                    small_regions += 1;
                    small_region_pixels += area;
                    continue;
                }
                let Some((outer_sp, outer_hard)) =
                    fit_loop(&comp.outer, width, height, &across, &junction, &style)
                else {
                    continue;
                };
                let mut out_subs: Vec<OutSub> = Vec::new();
                let mut hole_subs: Vec<(SubPath, bool)> = Vec::new();
                for hole in &comp.holes {
                    if options.noise > 0 && hole.area2.unsigned_abs() / 2 < u64::from(options.noise)
                    {
                        noise_dropped_holes += 1;
                        continue;
                    }
                    if let Some((hsp, hhard)) =
                        fit_loop(hole, width, height, &across, &junction, &style)
                    {
                        hole_subs.push((hsp, hhard));
                    }
                }
                if options.shapes && hole_subs.is_empty() {
                    let positive = outer_sp.signed_area() >= 0.0;
                    if let Some(shape) = shapes::recognise(&outer_sp, outer_hard) {
                        out_subs.push(shape_out(shape, positive));
                    } else {
                        out_subs.push(OutSub::Path(outer_sp));
                    }
                } else {
                    out_subs.push(OutSub::Path(outer_sp));
                }
                for (hsp, hhard) in hole_subs {
                    let positive = hsp.signed_area() >= 0.0;
                    if options.shapes {
                        if let Some(shape) = shapes::recognise(&hsp, hhard) {
                            out_subs.push(shape_out(shape, positive));
                            continue;
                        }
                    }
                    out_subs.push(OutSub::Path(hsp));
                }
                let contour_count = out_subs.len();
                let vertex_count: usize = out_subs.iter().map(OutSub::vertex_count).sum();
                if emitted_contours + contour_count > options.max_contours {
                    skipped_contour_components += 1;
                    continue;
                }
                if emitted_vertices + vertex_count > options.max_vertices {
                    skipped_vertex_components += 1;
                    continue;
                }
                let geometry = build_geometry(&out_subs);
                if geometry.segments.is_empty() {
                    continue;
                }
                emitted_contours += contour_count;
                emitted_vertices += vertex_count;
                let paint = if outline_stroke {
                    stroke_paint(color, 1.0, false)
                } else {
                    fill_paint(color)
                };
                emitted.push(path_draw(paint, geometry, !outline_stroke));
            }
        }

        // Centre-line strokes (Create Strokes).
        for line in lines {
            let mut geometry = PathGeometry::new(CoordJoin::Tuple);
            for sp in &line.subpaths {
                push_subpath(&mut geometry, sp);
            }
            if geometry.segments.is_empty() {
                continue;
            }
            let contour_count = line.subpaths.len();
            let vertex_count: usize = line.subpaths.iter().map(|sp| sp.anchors.len()).sum();
            if emitted_contours + contour_count > options.max_contours {
                skipped_contour_components += 1;
                continue;
            }
            if emitted_vertices + vertex_count > options.max_vertices {
                skipped_vertex_components += 1;
                continue;
            }
            emitted_contours += contour_count;
            emitted_vertices += vertex_count;
            emitted.push(path_draw(
                stroke_paint(color, line.width, true),
                geometry,
                false,
            ));
        }
    }

    if options.simplify_tolerance > 0.0 {
        report.push(
            "subpixel-boundary",
            format!(
                "simplify_tolerance {} is ignored by the curve-fitting modes; use `paths` to set the \
                 fitting tolerance",
                options.simplify_tolerance
            ),
        );
    }
    if small_regions > 0 {
        report.push(
            "small-region",
            format!(
                "{small_regions} region(s) covering {small_region_pixels} pixel(s) below \
                 min_region_area {} were dropped",
                options.min_region_area
            ),
        );
    }
    if noise_merged > 0 || noise_dropped_holes > 0 {
        report.push(
            "noise-removal",
            format!(
                "{noise_merged} pixel(s) in regions below noise {} merged into their most common \
                 neighbour; {noise_dropped_holes} hole(s) below the noise floor filled",
                options.noise
            ),
        );
    }
    if skipped_contour_components > 0 {
        report.push(
            "polygon-limit",
            format!(
                "emitted {emitted_contours} contour(s); {skipped_contour_components} \
                 component(s) skipped at max_contours {}",
                options.max_contours
            ),
        );
    }
    if skipped_vertex_components > 0 {
        report.push(
            "vertex-limit",
            format!(
                "emitted {emitted_vertices} vertices; {skipped_vertex_components} \
                 component(s) skipped at max_vertices {}",
                options.max_vertices
            ),
        );
    }

    let drawing = Drawing {
        canvas: Canvas {
            width: f64::from(surface_width),
            height: f64::from(surface_height),
            preamble: Preamble { tx: 0.0, ty: 0.0 },
            degenerate_y_repair: false,
            alias_namespace: false,
            scale: 1,
        },
        items: emitted
            .into_iter()
            .map(crate::drawing::Item::Draw)
            .collect(),
    };
    Ok(drawing)
}
