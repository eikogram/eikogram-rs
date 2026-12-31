//! The raster -> vector tracing projection (`eikopixel::Surface` ->
//! [`Drawing`]).
//!
//! The optional `tracing` feature adds the inverse of the rasterization
//! lane: [`trace`] turns an `eikopixel::Surface` into an Eikogram
//! [`Drawing`] by colour-region extraction, pixel-boundary contour
//! following, and polygon simplification. The feature depends only on
//! `eikopixel` and is off by default so model-only consumers keep the
//! crate's zero-dependency footprint.
//!
//! ## Geometry and conventions
//!
//! Every pixel `(x, y)` occupies the unit square `[x, x + 1] x [y, y + 1]`
//! in the drawing's y-down document-pixel space, exactly the convention the
//! [`crate::raster`] rasterizer reads at scale 1. The traced drawing has a
//! canvas of `surface.width x surface.height` device units (`scale = 1`, zero
//! preamble), so `rasterize(trace(surface))` reproduces the surface.
//!
//! Each 4-connected, single-colour region becomes one filled path draw
//! painted with that colour. The boundary loops of one region (outer
//! contours and holes) are emitted together in one path with interior-on-the-
//! right orientation, so the non-zero winding fill rule the rasterizer applies
//! leaves holes unfilled and preserves nested and overlapping regions.
//!
//! ## Algorithm
//!
//! 1. **Surface decode** — any eikopixel colour type is read into straight
//!    RGBA-8 (with stride handling). Pixels with alpha at or below
//!    [`TracingOptions::alpha_threshold`] are background (transparent by
//!    default).
//! 2. **Palette** — distinct foreground colours are collected exactly; a
//!    deterministic median-cut quantiser runs only when
//!    [`TracingOptions::max_colors`] is set and the surface exceeds it.
//! 3. **Regions** — the label grid is scanned row-major and each 4-connected
//!    same-colour component is flood-filled.
//! 4. **Contours** — boundary crack edges are directed with the region
//!    interior on the right and followed into closed loops with a rightmost-
//!    turn rule at diagonal pinch vertices, which separates touching loops.
//! 5. **Simplification** — collinear grid vertices are merged exactly; an
//!    optional Douglas–Peucker pass ([`TracingOptions::simplify_tolerance`])
//!    reduces staircase boundaries within the tolerance.
//! 6. **Emission** — regions are emitted in deterministic order (palette
//!    colour order, then topmost/leftmost pixel), with contour and vertex
//!    budgets bounding the output.
//!
//! ## Faithful or loud
//!
//! Anything the pixel grid cannot represent is recorded in the returned
//! [`LossReport`] rather than dropped silently. The stable loss codes are:
//!
//! * `partial-alpha` — antialiased / partly transparent pixels (0 < alpha <
//!   255) were flattened to opaque colour or, at the threshold, treated as
//!   background;
//! * `color-quantization` — distinct colours exceeded `max_colors` and were
//!   reduced by median cut;
//! * `color-bands` — more distinct colours than `color_bands_threshold` were
//!   traced as flat regions (a non-flat gradient becomes colour bands);
//! * `subpixel-boundary` — boundary vertices were moved by polygon
//!   simplification (the boundary is otherwise snapped to the pixel grid);
//! * `small-region` — regions below `min_region_area` were dropped;
//! * `polygon-limit` / `vertex-limit` — the contour or vertex budget was
//!   exhausted and components were skipped;
//! * `color-space` — the surface declared a non-sRGB colour space, treated as
//!   sRGB.
//!
//! Failures that prevent tracing altogether answer as a [`TracingError`]
//! (`invalid-options`, `empty-surface`, `surface-too-large`,
//! `invalid-surface`).

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use eikopixel::{ColorSpace, ColorType, Surface};

use crate::drawing::{Canvas, Draw, DrawBody, Drawing, PathDraw, Preamble};
use crate::geometry::{CoordJoin, PathGeometry, Segment};
use crate::paint::{Arrangement, Color, Fill, PathPaint};
use crate::projection::LossReport;

/// The default pixel-count bound for tracing (16 Mi pixels, e.g. 4096x4096).
pub const DEFAULT_MAX_PIXELS: u64 = 16 * 1024 * 1024;
/// The default contour budget.
pub const DEFAULT_MAX_CONTOURS: usize = 65_536;
/// The default vertex budget.
pub const DEFAULT_MAX_VERTICES: usize = 1_000_000;
/// The default distinct-colour threshold above which `color-bands` is
/// recorded.
pub const DEFAULT_COLOR_BANDS_THRESHOLD: usize = 256;

/// Why a surface could not be traced at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TracingError {
    /// A stable machine-readable code.
    pub code: String,
    /// A human-readable detail.
    pub detail: String,
}

impl TracingError {
    fn new(code: &str, detail: impl Into<String>) -> Self {
        TracingError {
            code: code.to_string(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for TracingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for TracingError {}

/// Options for the raster -> vector tracing projection.
#[derive(Clone, Debug, PartialEq)]
pub struct TracingOptions {
    /// Pixels with alpha at or below this value are background. The default
    /// `0` treats only fully transparent pixels as background.
    pub alpha_threshold: u8,
    /// Douglas–Peucker simplification tolerance in output units (pixels).
    /// `0.0` (the default) keeps the exact pixel-boundary geometry after
    /// collinear merging.
    pub simplify_tolerance: f64,
    /// Maximum number of palette colours; `None` (the default) keeps every
    /// distinct colour exactly. When a surface exceeds the limit its colours
    /// are quantised by median cut and a `color-quantization` loss is
    /// recorded.
    pub max_colors: Option<usize>,
    /// Regions with fewer pixels than this are dropped with a `small-region`
    /// loss. The default `0` keeps every region, including single-pixel ones.
    pub min_region_area: u32,
    /// Maximum number of emitted contours (one region may carry several:
    /// outer boundary plus holes). Components over the budget are skipped
    /// with a `polygon-limit` loss.
    pub max_contours: usize,
    /// Maximum number of emitted boundary vertices. Components over the
    /// budget are skipped with a `vertex-limit` loss.
    pub max_vertices: usize,
    /// Maximum surface pixel count accepted; larger surfaces answer as a
    /// `surface-too-large` error. The default bounds memory at roughly
    /// 16 Mi pixels.
    pub max_pixels: u64,
    /// Distinct foreground colour count above which a `color-bands` loss is
    /// recorded (a non-flat gradient is represented as flat colour bands).
    pub color_bands_threshold: usize,
}

impl Default for TracingOptions {
    fn default() -> Self {
        TracingOptions {
            alpha_threshold: 0,
            simplify_tolerance: 0.0,
            max_colors: None,
            min_region_area: 0,
            max_contours: DEFAULT_MAX_CONTOURS,
            max_vertices: DEFAULT_MAX_VERTICES,
            max_pixels: DEFAULT_MAX_PIXELS,
            color_bands_threshold: DEFAULT_COLOR_BANDS_THRESHOLD,
        }
    }
}

impl TracingOptions {
    /// The default options: exact colours, exact pixel-boundary geometry,
    /// transparent pixels as background.
    #[must_use]
    pub fn new() -> Self {
        TracingOptions::default()
    }

    /// Sets the alpha threshold: pixels with alpha at or below it are
    /// background.
    #[must_use]
    pub fn with_alpha_threshold(mut self, alpha_threshold: u8) -> Self {
        self.alpha_threshold = alpha_threshold;
        self
    }

    /// Sets the Douglas–Peucker simplification tolerance in pixels.
    #[must_use]
    pub fn with_simplify_tolerance(mut self, simplify_tolerance: f64) -> Self {
        self.simplify_tolerance = simplify_tolerance;
        self
    }

    /// Sets the maximum palette size (median-cut quantisation above it).
    #[must_use]
    pub fn with_max_colors(mut self, max_colors: usize) -> Self {
        self.max_colors = Some(max_colors);
        self
    }

    /// Sets the minimum region area in pixels (smaller regions are dropped
    /// with a loss).
    #[must_use]
    pub fn with_min_region_area(mut self, min_region_area: u32) -> Self {
        self.min_region_area = min_region_area;
        self
    }

    fn validate(&self) -> Result<(), TracingError> {
        if !self.simplify_tolerance.is_finite() || self.simplify_tolerance < 0.0 {
            return Err(TracingError::new(
                "invalid-options",
                format!(
                    "simplify tolerance must be finite and non-negative, got {}",
                    self.simplify_tolerance
                ),
            ));
        }
        if self.max_colors == Some(0) {
            return Err(TracingError::new(
                "invalid-options",
                "max_colors must be at least 1",
            ));
        }
        Ok(())
    }
}

/// A model that can be projected from an `eikopixel::Surface`.
///
/// The eikogram counterpart of `eikopixel::FromSurface`: the projection
/// answers with the built model and the [`LossReport`] of the tracing. The
/// lossy details are carried in the report rather than refused, so a caller
/// can inspect them and decide.
pub trait FromSurface: Sized {
    /// Projects the raster surface into this model.
    ///
    /// # Errors
    ///
    /// Returns a [`TracingError`] when the options or the surface prevent
    /// tracing at all (`invalid-options`, `empty-surface`,
    /// `surface-too-large`, `invalid-surface`).
    fn from_surface(
        surface: &Surface,
        options: &TracingOptions,
    ) -> Result<(Self, LossReport), TracingError>;
}

impl FromSurface for Drawing {
    fn from_surface(
        surface: &Surface,
        options: &TracingOptions,
    ) -> Result<(Self, LossReport), TracingError> {
        trace(surface, options)
    }
}

/// Traces an `eikopixel::Surface` into an Eikogram [`Drawing`].
///
/// The returned drawing has a canvas of `surface.width x surface.height`
/// document pixels (`scale = 1`); every 4-connected single-colour region of
/// the surface becomes one filled path draw (outer contours and holes in one
/// non-zero-winding path), in deterministic order. Pixels with alpha at or
/// below [`TracingOptions::alpha_threshold`] are background.
///
/// The returned [`LossReport`] records what the pixel grid cannot represent
/// faithfully (see the module documentation for the code list). A non-empty
/// report does not fail the trace: the drawing is still returned.
///
/// # Errors
///
/// Returns a [`TracingError`] when the options are invalid
/// (`invalid-options`), the surface has zero width or height
/// (`empty-surface`), exceeds `options.max_pixels` (`surface-too-large`), or
/// its pixel buffer, stride, or palette is malformed (`invalid-surface`).
pub fn trace(
    surface: &Surface,
    options: &TracingOptions,
) -> Result<(Drawing, LossReport), TracingError> {
    options.validate()?;
    let width = surface.width as usize;
    let height = surface.height as usize;
    if width == 0 || height == 0 {
        return Err(TracingError::new(
            "empty-surface",
            format!(
                "surface is {}x{}; a traced drawing needs a non-zero extent",
                surface.width, surface.height
            ),
        ));
    }
    let pixel_count = (width as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| TracingError::new("surface-too-large", "surface pixel count overflows"))?;
    if pixel_count > options.max_pixels {
        return Err(TracingError::new(
            "surface-too-large",
            format!(
                "surface has {pixel_count} pixels, above max_pixels {}",
                options.max_pixels
            ),
        ));
    }

    let mut report = LossReport::faithful();
    if surface.color_space != ColorSpace::Srgb {
        report.push(
            "color-space",
            format!(
                "surface colour space {:?} is treated as sRGB",
                surface.color_space
            ),
        );
    }
    let rgba = decode_surface(surface)?;

    // Collect the foreground colour histogram and partial-alpha statistics.
    let threshold = options.alpha_threshold;
    let mut counts: HashMap<[u8; 3], u64> = HashMap::new();
    let mut partial_total: u64 = 0;
    let mut partial_flattened: u64 = 0;
    let mut partial_dropped: u64 = 0;
    for pixel in &rgba {
        let alpha = pixel[3];
        if alpha == 0 {
            continue;
        }
        if alpha < 255 {
            partial_total += 1;
            if alpha <= threshold {
                partial_dropped += 1;
                continue;
            }
            partial_flattened += 1;
        }
        if alpha <= threshold {
            continue;
        }
        let rgb = [pixel[0], pixel[1], pixel[2]];
        *counts.entry(rgb).or_insert(0) += 1;
    }
    if partial_total > 0 {
        report.push(
            "partial-alpha",
            format!(
                "{partial_total} antialiased/partial-alpha pixel(s) (0 < alpha < 255): \
                 {partial_flattened} flattened to opaque RGB, {partial_dropped} treated as \
                 background (alpha_threshold {threshold})"
            ),
        );
    }

    // Build the palette (exact, or median-cut quantised when over budget).
    let distinct = counts.len();
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut colour_label: HashMap<[u8; 3], u32> = HashMap::new();
    if distinct > 0 {
        let mut entries: Vec<([u8; 3], u64)> = counts.iter().map(|(&c, &n)| (c, n)).collect();
        entries.sort_unstable_by_key(|&(colour, _)| colour);
        if let Some(limit) = options.max_colors {
            if entries.len() > limit {
                let mapping = median_cut(&entries, limit);
                let mut representatives: Vec<[u8; 3]> = entries
                    .iter()
                    .map(|&(colour, _)| mapping[&colour])
                    .collect();
                representatives.sort_unstable();
                representatives.dedup();
                palette = representatives;
                for &(colour, _) in &entries {
                    let rep = mapping[&colour];
                    let index = palette
                        .binary_search(&rep)
                        .expect("quantised representative is in the palette");
                    colour_label.insert(colour, (index + 1) as u32);
                }
                report.push(
                    "color-quantization",
                    format!(
                        "{} distinct colours quantised to {} (max_colors {limit})",
                        entries.len(),
                        palette.len()
                    ),
                );
            }
        }
        if palette.is_empty() {
            palette = entries.iter().map(|&(colour, _)| colour).collect();
            for (index, &colour) in palette.iter().enumerate() {
                colour_label.insert(colour, (index + 1) as u32);
            }
        }
        if distinct > options.color_bands_threshold {
            report.push(
                "color-bands",
                format!(
                    "{distinct} distinct colours traced as flat regions; \
                     non-flat gradients render as colour bands"
                ),
            );
        }
    }

    // Label grid: 0 is background, 1..=palette.len() are palette colours.
    let mut labels: Vec<u32> = vec![0; width * height];
    for (index, pixel) in rgba.iter().enumerate() {
        let alpha = pixel[3];
        if alpha <= threshold || alpha == 0 {
            continue;
        }
        let rgb = [pixel[0], pixel[1], pixel[2]];
        labels[index] = colour_label[&rgb];
    }
    drop(rgba);

    // Region extraction and contour following.
    let mut visited: Vec<u64> = vec![0; (width * height).div_ceil(64)];
    let mut emitted: Vec<RegionDraw> = Vec::new();
    let mut emitted_contours: usize = 0;
    let mut emitted_vertices: usize = 0;
    let mut skipped_contour_components: usize = 0;
    let mut skipped_vertex_components: usize = 0;
    let mut small_regions: usize = 0;
    let mut small_region_pixels: usize = 0;
    let mut simplified_removed: usize = 0;
    let mut simplified_total: usize = 0;
    let tolerance = options.simplify_tolerance;

    for start in 0..labels.len() {
        if labels[start] == 0 || bit_get(&visited, start) {
            continue;
        }
        let colour = labels[start];
        let component = flood_component(&labels, &mut visited, width, height, start, colour);
        let area = component.len();
        if area < options.min_region_area as usize {
            small_regions += 1;
            small_region_pixels += area;
            continue;
        }
        let edges = boundary_edges(&labels, width, height, &component, colour);
        let raw_loops = trace_loops(edges);
        if raw_loops.is_empty() {
            continue;
        }
        // Simplify each loop: exact collinear merge, then optional DP.
        let mut loops: Vec<Vec<(f64, f64)>> = Vec::with_capacity(raw_loops.len());
        let mut vertex_count: usize = 0;
        for raw in &raw_loops {
            let merged = merge_collinear(raw);
            let simplified = simplify_loop(&merged, tolerance);
            simplified_total += merged.len();
            simplified_removed += merged.len().saturating_sub(simplified.len());
            vertex_count += simplified.len();
            loops.push(simplified);
        }
        if emitted_contours + loops.len() > options.max_contours {
            skipped_contour_components += 1;
            continue;
        }
        if emitted_vertices + vertex_count > options.max_vertices {
            skipped_vertex_components += 1;
            continue;
        }
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        for points in &loops {
            if points.len() < 3 {
                continue;
            }
            geometry.push(Segment::MoveTo {
                x: points[0].0,
                y: points[0].1,
            });
            for &(x, y) in &points[1..] {
                geometry.push(Segment::LineTo { x, y });
            }
            geometry.push(Segment::Close);
        }
        if geometry.segments.is_empty() {
            continue;
        }
        emitted_contours += loops.len();
        emitted_vertices += vertex_count;
        let min_y = component.iter().map(|&p| p / width).min().unwrap_or(0);
        let min_x = component.iter().map(|&p| p % width).min().unwrap_or(0);
        emitted.push(RegionDraw {
            palette_index: colour,
            min_y,
            min_x,
            draw: Draw {
                paint: PathPaint {
                    fill: Some(Fill::solid(Color::new(
                        palette[(colour - 1) as usize][0],
                        palette[(colour - 1) as usize][1],
                        palette[(colour - 1) as usize][2],
                    ))),
                    stroke: None,
                    clip: None,
                    stroke_from_fill: false,
                    #[cfg(feature = "gradients")]
                    opacity: 1.0,
                },
                arrangement: Arrangement::RegionFillFirst,
                body: DrawBody::Path(PathDraw {
                    geometry,
                    program: Some(crate::drawing::PathProgram::MultiContour { closed: true }),
                }),
                ..Draw::default()
            },
        });
    }

    if tolerance > 0.0 && simplified_removed > 0 {
        report.push(
            "subpixel-boundary",
            format!(
                "{simplified_removed} of {simplified_total} boundary vertices removed by \
                 simplification tolerance {tolerance} output units; boundaries snap to \
                 the pixel grid"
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

    emitted.sort_by_key(|region| (region.palette_index, region.min_y, region.min_x));
    let drawing = Drawing {
        canvas: Canvas {
            width: surface.width as f64,
            height: surface.height as f64,
            preamble: Preamble { tx: 0.0, ty: 0.0 },
            degenerate_y_repair: false,
            alias_namespace: false,
            scale: 1,
        },
        items: emitted
            .into_iter()
            .map(|region| crate::drawing::Item::Draw(region.draw))
            .collect(),
    };
    Ok((drawing, report))
}

struct RegionDraw {
    palette_index: u32,
    min_y: usize,
    min_x: usize,
    draw: Draw,
}

fn bit_get(bits: &[u64], index: usize) -> bool {
    bits[index / 64] & (1u64 << (index % 64)) != 0
}

fn bit_set(bits: &mut [u64], index: usize) {
    bits[index / 64] |= 1u64 << (index % 64);
}

/// Decodes any eikopixel surface colour type into straight RGBA-8 pixels,
/// row-major with tightly packed rows.
fn decode_surface(surface: &Surface) -> Result<Vec<[u8; 4]>, TracingError> {
    let width = surface.width as usize;
    let height = surface.height as usize;
    let bytes_per_pixel = match surface.color_type {
        ColorType::Rgba8 => 4,
        ColorType::Rgb8 => 3,
        ColorType::Indexed8 | ColorType::Gray8 => 1,
        ColorType::GrayAlpha8 => 2,
    };
    let row_bytes = width
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| TracingError::new("surface-too-large", "surface row overflows"))?;
    if surface.stride < row_bytes {
        return Err(TracingError::new(
            "invalid-surface",
            format!(
                "stride {} is smaller than the row width {row_bytes} for {:?}",
                surface.stride, surface.color_type
            ),
        ));
    }
    let required = (height - 1)
        .checked_mul(surface.stride)
        .and_then(|prefix| prefix.checked_add(row_bytes))
        .ok_or_else(|| TracingError::new("surface-too-large", "surface buffer overflows"))?;
    if surface.pixels.len() < required {
        return Err(TracingError::new(
            "invalid-surface",
            format!(
                "pixel buffer holds {} bytes, needs at least {required} for {}x{} {:?}",
                surface.pixels.len(),
                surface.width,
                surface.height,
                surface.color_type
            ),
        ));
    }
    if surface.color_type == ColorType::Indexed8 && surface.palette.is_empty() {
        return Err(TracingError::new(
            "invalid-surface",
            "indexed surface carries an empty palette",
        ));
    }
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height {
        let row = &surface.pixels[y * surface.stride..y * surface.stride + row_bytes];
        for x in 0..width {
            let base = x * bytes_per_pixel;
            let pixel = match surface.color_type {
                ColorType::Rgba8 => [row[base], row[base + 1], row[base + 2], row[base + 3]],
                ColorType::Rgb8 => [row[base], row[base + 1], row[base + 2], 255],
                ColorType::Gray8 => [row[base], row[base], row[base], 255],
                ColorType::GrayAlpha8 => {
                    let g = row[base];
                    [g, g, g, row[base + 1]]
                }
                ColorType::Indexed8 => {
                    let index = row[base] as usize;
                    let entry = surface.palette.get(index).ok_or_else(|| {
                        TracingError::new(
                            "invalid-surface",
                            format!(
                                "palette index {index} at ({x}, {y}) is outside the {}-entry palette",
                                surface.palette.len()
                            ),
                        )
                    })?;
                    [entry.red, entry.green, entry.blue, entry.alpha]
                }
            };
            out.push(pixel);
        }
    }
    Ok(out)
}

/// Deterministic median-cut quantization.
///
/// Returns a map from every input colour to its box's weighted-average
/// representative. Boxes split at the median of the widest channel; ties
/// break on the first box in order and the channel order R, G, B.
fn median_cut(entries: &[([u8; 3], u64)], target: usize) -> HashMap<[u8; 3], [u8; 3]> {
    let mut boxes: Vec<Vec<usize>> = vec![(0..entries.len()).collect()];
    while boxes.len() < target {
        // Choose the box with the largest channel range (ties: first box).
        let mut best: Option<(usize, usize, usize)> = None; // (range, box index, channel)
        for (box_index, members) in boxes.iter().enumerate() {
            if members.len() <= 1 {
                continue;
            }
            for channel in 0..3 {
                let mut min = u8::MAX;
                let mut max = u8::MIN;
                for &member in members {
                    let value = entries[member].0[channel];
                    min = min.min(value);
                    max = max.max(value);
                }
                let range = (max - min) as usize;
                if range > 0 && best.is_none_or(|(best_range, _, _)| range > best_range) {
                    best = Some((range, box_index, channel));
                }
            }
        }
        let Some((_, box_index, channel)) = best else {
            break;
        };
        let mut members = boxes[box_index].clone();
        members.sort_unstable_by_key(|&i| {
            let colour = entries[i].0;
            (colour[channel], colour[0], colour[1], colour[2])
        });
        let mid = members.len() / 2;
        let right = members.split_off(mid);
        boxes[box_index] = members;
        boxes.push(right);
    }
    let mut mapping = HashMap::new();
    for members in &boxes {
        let mut total: u64 = 0;
        let mut sums = [0u64; 3];
        for &member in members {
            let (colour, count) = entries[member];
            total += count;
            for channel in 0..3 {
                sums[channel] += u64::from(colour[channel]) * count;
            }
        }
        let representative = if let (Some(red), Some(green), Some(blue)) = (
            (sums[0] + total / 2).checked_div(total),
            (sums[1] + total / 2).checked_div(total),
            (sums[2] + total / 2).checked_div(total),
        ) {
            [red as u8, green as u8, blue as u8]
        } else {
            entries[members[0]].0
        };
        for &member in members {
            mapping.insert(entries[member].0, representative);
        }
    }
    mapping
}

/// Flood-fills the 4-connected component of `colour` containing `start`.
fn flood_component(
    labels: &[u32],
    visited: &mut [u64],
    width: usize,
    height: usize,
    start: usize,
    colour: u32,
) -> Vec<usize> {
    let mut pixels = vec![start];
    bit_set(visited, start);
    let mut head = 0;
    while head < pixels.len() {
        let index = pixels[head];
        head += 1;
        let x = index % width;
        let y = index / width;
        if x > 0 {
            let n = index - 1;
            if labels[n] == colour && !bit_get(visited, n) {
                bit_set(visited, n);
                pixels.push(n);
            }
        }
        if x + 1 < width {
            let n = index + 1;
            if labels[n] == colour && !bit_get(visited, n) {
                bit_set(visited, n);
                pixels.push(n);
            }
        }
        if y > 0 {
            let n = index - width;
            if labels[n] == colour && !bit_get(visited, n) {
                bit_set(visited, n);
                pixels.push(n);
            }
        }
        if y + 1 < height {
            let n = index + width;
            if labels[n] == colour && !bit_get(visited, n) {
                bit_set(visited, n);
                pixels.push(n);
            }
        }
    }
    pixels
}

/// Directions, clockwise in the y-down pixel grid: E, S, W, N.
const DIR_E: u8 = 0;
const DIR_S: u8 = 1;
const DIR_W: u8 = 2;
const DIR_N: u8 = 3;

fn step(vertex: (u32, u32), dir: u8) -> (u32, u32) {
    match dir {
        DIR_E => (vertex.0 + 1, vertex.1),
        DIR_S => (vertex.0, vertex.1 + 1),
        DIR_W => (vertex.0 - 1, vertex.1),
        _ => (vertex.0, vertex.1 - 1),
    }
}

/// Builds the directed boundary crack edges of one component, with the
/// region interior on the right of every edge.
fn boundary_edges(
    labels: &[u32],
    width: usize,
    height: usize,
    component: &[usize],
    colour: u32,
) -> BTreeMap<(u32, u32), u8> {
    let member = |x: usize, y: usize| -> bool { labels[y * width + x] == colour };
    let mut edges: BTreeMap<(u32, u32), u8> = BTreeMap::new();
    let mut add = |vertex: (u32, u32), dir: u8| {
        *edges.entry(vertex).or_insert(0) |= 1u8 << dir;
    };
    for &index in component {
        let x = index % width;
        let y = index / width;
        let xu = x as u32;
        let yu = y as u32;
        // Top edge: no component pixel above.
        if y == 0 || !member(x, y - 1) {
            add((xu, yu), DIR_E);
        }
        // Right edge: no component pixel to the right.
        if x + 1 == width || !member(x + 1, y) {
            add((xu + 1, yu), DIR_S);
        }
        // Bottom edge: no component pixel below.
        if y + 1 == height || !member(x, y + 1) {
            add((xu + 1, yu + 1), DIR_W);
        }
        // Left edge: no component pixel to the left.
        if x == 0 || !member(x - 1, y) {
            add((xu, yu + 1), DIR_N);
        }
    }
    edges
}

fn take_dir(edges: &mut BTreeMap<(u32, u32), u8>, vertex: (u32, u32), dir: u8) -> bool {
    if let Some(mask) = edges.get_mut(&vertex) {
        let bit = 1u8 << dir;
        if *mask & bit != 0 {
            *mask &= !bit;
            if *mask == 0 {
                edges.remove(&vertex);
            }
            return true;
        }
    }
    false
}

/// Picks the rightmost turn relative to the incoming direction: right turn,
/// straight, left turn, reverse.
fn choose_dir(mask: u8, incoming: u8) -> Option<u8> {
    for turn in [1u8, 0, 3, 2] {
        let dir = (incoming + turn) % 4;
        if mask & (1u8 << dir) != 0 {
            return Some(dir);
        }
    }
    None
}

/// Follows the directed crack edges into closed loops.
fn trace_loops(mut edges: BTreeMap<(u32, u32), u8>) -> Vec<Vec<(u32, u32)>> {
    let mut loops = Vec::new();
    while let Some((&start, &mask)) = edges.iter().next() {
        let start_dir = mask.trailing_zeros() as u8;
        take_dir(&mut edges, start, start_dir);
        let mut points = vec![start];
        let mut vertex = step(start, start_dir);
        let mut incoming = start_dir;
        while vertex != start {
            points.push(vertex);
            let Some(&mask) = edges.get(&vertex) else {
                break;
            };
            let Some(dir) = choose_dir(mask, incoming) else {
                break;
            };
            take_dir(&mut edges, vertex, dir);
            vertex = step(vertex, dir);
            incoming = dir;
        }
        if vertex == start && points.len() >= 4 {
            loops.push(points);
        }
    }
    loops
}

/// Whether `b` is a redundant vertex between `a` and `c`: the two segments
/// are collinear and run in the same direction.
fn collinear_forward(a: (u32, u32), b: (u32, u32), c: (u32, u32)) -> bool {
    let abx = i64::from(b.0) - i64::from(a.0);
    let aby = i64::from(b.1) - i64::from(a.1);
    let bcx = i64::from(c.0) - i64::from(b.0);
    let bcy = i64::from(c.1) - i64::from(b.1);
    abx * bcy - aby * bcx == 0 && abx * bcx + aby * bcy > 0
}

/// Removes redundant collinear vertices from a closed grid loop (exact: the
/// represented area is unchanged).
fn merge_collinear(points: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let n = points.len();
    if n <= 4 {
        return points.to_vec();
    }
    let is_corner = |i: usize| {
        let prev = points[(i + n - 1) % n];
        let cur = points[i];
        let next = points[(i + 1) % n];
        !collinear_forward(prev, cur, next)
    };
    let Some(start) = (0..n).find(|&i| is_corner(i)) else {
        return points.to_vec();
    };
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(n);
    for offset in 0..n {
        let point = points[(start + offset) % n];
        while out.len() >= 2 {
            let m = out.len();
            if collinear_forward(out[m - 2], out[m - 1], point) {
                out.pop();
            } else {
                break;
            }
        }
        out.push(point);
    }
    // Wrap-around: the pass starts on a corner, so only the tail end can
    // still be collinear across the closing vertex.
    loop {
        let m = out.len();
        if m <= 3 {
            break;
        }
        if collinear_forward(out[m - 2], out[m - 1], out[0]) {
            out.pop();
        } else if collinear_forward(out[m - 1], out[0], out[1]) {
            out.remove(0);
        } else {
            break;
        }
    }
    out
}

fn distance_squared_to_segment(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let length_squared = dx * dx + dy * dy;
    let (ex, ey) = if length_squared == 0.0 {
        (p.0 - a.0, p.1 - a.1)
    } else {
        let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length_squared).clamp(0.0, 1.0);
        (p.0 - (a.0 + t * dx), p.1 - (a.1 + t * dy))
    };
    ex * ex + ey * ey
}

/// Iterative Douglas–Peucker on an open chain: returns the keep mask.
fn douglas_peucker(chain: &[(f64, f64)], tolerance: f64) -> Vec<bool> {
    let n = chain.len();
    let mut keep = vec![false; n];
    if n == 0 {
        return keep;
    }
    keep[0] = true;
    keep[n - 1] = true;
    if n <= 2 {
        return keep;
    }
    let tolerance_squared = tolerance * tolerance;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((first, last)) = stack.pop() {
        if last <= first + 1 {
            continue;
        }
        let mut best = first;
        let mut best_distance = -1.0f64;
        for (i, &point) in chain.iter().enumerate().take(last).skip(first + 1) {
            let distance = distance_squared_to_segment(point, chain[first], chain[last]);
            if distance > best_distance {
                best_distance = distance;
                best = i;
            }
        }
        if best_distance > tolerance_squared {
            keep[best] = true;
            stack.push((first, best));
            stack.push((best, last));
        }
    }
    keep
}

fn polygon_area(points: &[(f64, f64)]) -> f64 {
    let n = points.len();
    let mut sum = 0.0;
    for i in 0..n {
        let (x1, y1) = points[i];
        let (x2, y2) = points[(i + 1) % n];
        sum += x1 * y2 - x2 * y1;
    }
    (sum * 0.5).abs()
}

/// Simplifies a closed loop: exact collinear merge points are converted to
/// floats, then (for a positive tolerance) Douglas–Peucker thinning is
/// applied to the two chains split at the vertex farthest from the first
/// point. A thinning that collapses the loop below a non-degenerate polygon
/// falls back to the unsimplified loop.
fn simplify_loop(points: &[(u32, u32)], tolerance: f64) -> Vec<(f64, f64)> {
    let base: Vec<(f64, f64)> = points.iter().map(|&(x, y)| (x as f64, y as f64)).collect();
    if tolerance <= 0.0 || base.len() <= 4 {
        return base;
    }
    let mut far = 0usize;
    let mut far_distance = -1.0f64;
    for (i, &point) in base.iter().enumerate().skip(1) {
        let dx = point.0 - base[0].0;
        let dy = point.1 - base[0].1;
        let distance = dx * dx + dy * dy;
        if distance > far_distance {
            far_distance = distance;
            far = i;
        }
    }
    if far == 0 {
        return base;
    }
    let chain_a = base[..=far].to_vec();
    let mut chain_b = base[far..].to_vec();
    chain_b.push(base[0]);
    let keep_a = douglas_peucker(&chain_a, tolerance);
    let keep_b = douglas_peucker(&chain_b, tolerance);
    let mut out = Vec::new();
    for (i, &keep) in keep_a.iter().enumerate() {
        if keep {
            out.push(chain_a[i]);
        }
    }
    for (i, &keep) in keep_b.iter().enumerate() {
        if keep && i > 0 && i + 1 < chain_b.len() {
            out.push(chain_b[i]);
        }
    }
    if out.len() < 3 || polygon_area(&out) <= 1e-9 {
        return base;
    }
    out
}
