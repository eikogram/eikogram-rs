//! The raster -> vector tracing projection (`eikopixel::Surface` ->
//! [`Drawing`]).
//!
//! The optional `tracing` feature adds the inverse of the rasterization
//! lane: [`trace`] turns an `eikopixel::Surface` into an Eikogram
//! [`Drawing`]. The feature depends only on `eikopixel` and is off by
//! default so model-only consumers keep the crate's zero-dependency footprint.
//!
//! ## Two pipelines
//!
//! * **[`TracingMode::Exact`]** is the 0.1.x pipeline and the default: every
//!   distinct colour is kept exactly, each 4-connected single-colour region
//!   becomes one filled path on the pixel grid, and boundaries are simplified
//!   only when [`TracingOptions::simplify_tolerance`] is set. The default
//!   options and behaviour of `eikogram` 0.1.x are unchanged.
//! * **The enhanced pipeline** ([`TracingMode::BlackAndWhite`],
//!   [`TracingMode::Grayscale`], [`TracingMode::Color`], selected by a
//!   [`TracingPreset`] or by setting [`TracingOptions::mode`]) ports the
//!   high-quality raster-to-vector pipeline of craft-trace (`craft-libs`
//!   `crates/trace`, clean-room from the potrace paper and classic colour
//!   quantisation, MIT OR Apache-2.0; see the repository `NOTICE`):
//!
//!   1. **Quantise** — luminance threshold (Black and White), 1-D k-means over
//!      the luminance histogram (Grayscale), or a colour palette
//!      ([`TracingPalette`]): exact colours, median cut (Otsu-gain cuts) + Oklab
//!      weighted k-means (Limited), Full Tone, Automatic (flat-art detection
//!      and clean levels), or Document Library swatches. Anti-aliased blend
//!      pixels take no palette entry, colours noise split are merged, and
//!      continuous-tone images are smoothed within their tones first.
//!   2. **Remove noise** — whole 4-connected regions below
//!      [`TracingOptions::noise`] merge, smallest first, into their most common
//!      neighbouring colour.
//!   3. **Follow boundaries** — pixel-crack edges of each colour layer link
//!      into closed loops (outer loops clockwise, holes counter-clockwise,
//!      diagonal pixels kept apart).
//!   4. **Sub-pixel edges** — each crack moves to where the image says the edge
//!      really is (read from the anti-aliased pixel column across it), and
//!      outlines are cut at junctions so abutting regions share one curve.
//!   5. **Curves** — corners are restored, straight runs become lines, round
//!      outlines snap to true circles and arcs (with
//!      [`TracingOptions::snap_curves_to_lines`]), and the rest is fitted with
//!      least-squares cubic Béziers (Schneider's algorithm) within the
//!      [`TracingOptions::paths`] tolerance.
//!   6. **Shapes** — with [`TracingOptions::shapes`], outlines that are exactly
//!      a circle/ellipse, rectangle (square or rounded, rotated) or regular
//!      polygon are recognised and emitted as that shape (an ellipse as
//!      `ArcTo` segments).
//!   7. **Centre lines** — with [`TracingOptions::strokes`], colour components
//!      no wider than [`TracingOptions::stroke_width`] are thinned to a
//!      skeleton, moved to the middle of the ink and fitted as stroked open or
//!      closed paths.
//!
//!   The drawing is mapped onto [`PathGeometry`] segments: `MoveTo`, `LineTo`,
//!   `CubicTo`, `ArcTo` (recognised ellipses), and `Close`.
//!
//!   **Covered vs remaining from craft-trace** — not yet ported: full Flat Logo
//!   field/unmixing mode (approximated by Automatic flat-colour quantisation
//!   with sub-pixel edges and corner restoration), gradient detection and
//!   gradient fills, `seam_fills`, auto grouping (parent paths), overlapping
//!   layer stacking with enclosed-fill recursion (an `Overlapping` request falls
//!   back to abutting and records `overlap-flattened`), JPEG deblocking,
//!   cut-edge settlement of semi-transparent pixels, rare-colour preservation
//!   for Automatic, and thin-arm extraction from wider shapes in centre-line
//!   mode. Those are documented in the crate README.
//!
//! ## Geometry and conventions
//!
//! Every pixel `(x, y)` occupies the unit square `[x, x + 1] x [y, y + 1]`
//! in the drawing's y-down document-pixel space, exactly the convention the
//! [`crate::raster`] rasterizer reads at scale 1. The traced drawing has a
//! canvas of `surface.width x surface.height` device units (`scale = 1`, zero
//! preamble), so `rasterize(trace(surface))` reproduces the surface.
//!
//! In the exact mode each 4-connected, single-colour region becomes one filled
//! path draw painted with that colour. The boundary loops of one region (outer
//! contours and holes) are emitted together in one path with interior-on-the-
//! right orientation, so the non-zero winding fill rule the rasterizer applies
//! leaves holes unfilled and preserves nested and overlapping regions.
//!
//! ## Faithful or loud
//!
//! Anything the pixel grid cannot represent is recorded in the returned
//! [`LossReport`] rather than dropped silently. The stable loss codes are:
//!
//! * `partial-alpha` — antialiased / partly transparent pixels (0 < alpha <
//!   255) were flattened to opaque colour or, at the threshold, treated as
//!   background;
//! * `color-quantization` — distinct colours exceeded the palette and were
//!   reduced (median cut / k-means / swatches);
//! * `color-bands` — more distinct colours than `color_bands_threshold` were
//!   traced as flat regions (a non-flat gradient becomes colour bands);
//! * `subpixel-boundary` — boundary vertices were moved by polygon
//!   simplification (the exact pipeline) or `simplify_tolerance` was ignored by
//!   the curve-fitting pipeline;
//! * `small-region` — regions below `min_region_area` were dropped;
//! * `polygon-limit` / `vertex-limit` — the contour or vertex budget was
//!   exhausted and components were skipped;
//! * `color-space` — the surface declared a non-sRGB colour space, treated as
//!   sRGB;
//! * `thresholded` — Black and White mode reduced the image's colours to black
//!   and white at the luminance threshold;
//! * `grayscale` — Grayscale mode reduced the image's colours to gray levels;
//! * `smooth-filter` — a continuous-tone image was smoothed with the
//!   edge-preserving bilateral filter before quantisation;
//! * `noise-removal` — regions below `noise` were merged into their neighbours
//!   and/or small holes were filled;
//! * `overlap-flattened` — `TracingMethod::Overlapping` was requested but the
//!   trace used abutting layers.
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

mod bezier;
mod centerline;
mod contour;
mod fit;
mod geom;
mod outline;
mod pipeline;
mod quantize;
mod restore;
mod shapes;
mod subpixel;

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

/// The tracing mode.
///
/// [`TracingMode::Exact`] is the default and reproduces the 0.1.x pixel-region
/// pipeline exactly. The other modes select the enhanced pipeline (quantise,
/// noise removal, sub-pixel edges, curve fitting).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TracingMode {
    /// The 0.1.x pipeline: every distinct colour exact, boundary loops on the
    /// pixel grid, optional Douglas–Peucker simplification (default).
    #[default]
    Exact,
    /// Black and white: pixels darker than [`TracingOptions::threshold`] are
    /// ink, then sub-pixel contours and curve fitting.
    BlackAndWhite,
    /// Grayscale: 1-D k-means over the luminance histogram
    /// ([`TracingOptions::colors`] levels).
    Grayscale,
    /// Colour: palette quantisation as [`TracingOptions::palette`] asks.
    Color,
}

/// Where Color mode's palette comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TracingPalette {
    /// Keep every distinct colour exactly (the 0.1.x palette order). In Color
    /// mode, [`TracingOptions::max_colors`] still triggers a Limited palette
    /// when the surface exceeds it.
    #[default]
    Exact,
    /// Median cut (Otsu-gain cuts) to [`TracingOptions::colors`] colours,
    /// followed by Oklab-weighted k-means.
    Limited,
    /// As many colours as the image's tones need (photos, gradients), up to
    /// 256; [`TracingOptions::color_detail`] sets how close two colours may be
    /// and stay apart.
    FullTone,
    /// Flat art traces with exactly its own colours; other images use Full
    /// Tone.
    Automatic,
    /// The most used colours of [`TracingOptions::swatches`], at most
    /// [`TracingOptions::colors`], exactly as supplied.
    DocumentLibrary,
}

/// How colour layers relate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TracingMethod {
    /// Each colour traced on its own; neighbouring shapes share their edge
    /// (default).
    #[default]
    Abutting,
    /// Stacked layers. Not yet implemented: the trace falls back to Abutting
    /// and records an `overlap-flattened` loss.
    Overlapping,
}

/// Built-in tracing presets (craft-trace's Image Trace panel parameter sets).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TracingPreset {
    /// The 0.1.x default: exact colours on the pixel grid (same as
    /// [`TracingOptions::new`]).
    #[default]
    Exact,
    /// Posterised colours: Automatic palette, 6 colours, Color detail 85.
    AutoColor,
    /// A photo's tones in Full Tone, 64 colours, Color detail 85, Noise 5.
    HighFidelityPhoto,
    /// A photo in 20 colours, Noise 10 (Overlapping requested; currently
    /// recorded as `overlap-flattened`).
    LowFidelityPhoto,
    /// Colour, Limited, 3 colours, Noise 15.
    ThreeColors,
    /// Colour, Limited, 6 colours, Noise 8.
    SixColors,
    /// Colour, Limited, 16 colours, Noise 8.
    SixteenColors,
    /// Grayscale, 8 levels, Noise 15.
    ShadesOfGray,
    /// Black and White, threshold 128, Noise 5, snap curves to lines, white
    /// ignored.
    BlackAndWhiteLogo,
    /// Black and White, threshold 150, Noise 20.
    SketchedArt,
    /// Black and White, threshold 200, Noise 90.
    Silhouettes,
    /// Black and White, threshold 128, Noise 20, white ignored.
    LineArt,
    /// Black and White, threshold 128, Corners 100, Noise 1, snap curves to
    /// lines, white ignored.
    TechnicalDrawing,
    /// Black and White centre-line outlines: thin areas as centre-line
    /// strokes, wider areas as 1 px outlines, white ignored.
    Outline,
    /// Flat-colour logos: Automatic palette, 8 colours, Paths 60, Noise 6,
    /// snap curves to lines (approximates craft-trace's Flat Logo mode).
    FlatLogo,
}

impl TracingPreset {
    /// Every built-in preset in panel order.
    pub const ALL: [TracingPreset; 15] = [
        TracingPreset::Exact,
        TracingPreset::AutoColor,
        TracingPreset::HighFidelityPhoto,
        TracingPreset::LowFidelityPhoto,
        TracingPreset::ThreeColors,
        TracingPreset::SixColors,
        TracingPreset::SixteenColors,
        TracingPreset::ShadesOfGray,
        TracingPreset::BlackAndWhiteLogo,
        TracingPreset::SketchedArt,
        TracingPreset::Silhouettes,
        TracingPreset::LineArt,
        TracingPreset::TechnicalDrawing,
        TracingPreset::Outline,
        TracingPreset::FlatLogo,
    ];

    /// The preset's display name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            TracingPreset::Exact => "Exact",
            TracingPreset::AutoColor => "Auto Color",
            TracingPreset::HighFidelityPhoto => "High Fidelity Photo",
            TracingPreset::LowFidelityPhoto => "Low Fidelity Photo",
            TracingPreset::ThreeColors => "3 Colors",
            TracingPreset::SixColors => "6 Colors",
            TracingPreset::SixteenColors => "16 Colors",
            TracingPreset::ShadesOfGray => "Shades of Gray",
            TracingPreset::BlackAndWhiteLogo => "Black and White Logo",
            TracingPreset::SketchedArt => "Sketched Art",
            TracingPreset::Silhouettes => "Silhouettes",
            TracingPreset::LineArt => "Line Art",
            TracingPreset::TechnicalDrawing => "Technical Drawing",
            TracingPreset::Outline => "Outline",
            TracingPreset::FlatLogo => "Flat Logo",
        }
    }

    /// Looks a preset up by display name (case-insensitive; surrounding
    /// brackets are ignored, as in `[Default]`).
    #[must_use]
    pub fn from_name(name: &str) -> Option<TracingPreset> {
        let key = name
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        TracingPreset::ALL
            .iter()
            .copied()
            .find(|preset| preset.name().to_ascii_lowercase() == key)
    }
}

/// Options for the raster -> vector tracing projection.
#[derive(Clone, Debug, PartialEq)]
pub struct TracingOptions {
    /// Pixels with alpha at or below this value are background. The default
    /// `0` treats only fully transparent pixels as background. The enhanced
    /// modes use `max(alpha_threshold, 128)` so that anti-aliased cut-out
    /// edges trace as background, and record any partial-alpha pixels in the
    /// `partial-alpha` loss.
    pub alpha_threshold: u8,
    /// Douglas–Peucker simplification tolerance in output units (pixels).
    /// `0.0` (the default) keeps the exact pixel-boundary geometry after
    /// collinear merging. In the enhanced modes the fitting tolerance comes
    /// from [`TracingOptions::paths`]; a positive value here is ignored and
    /// recorded as a `subpixel-boundary` loss.
    pub simplify_tolerance: f64,
    /// Maximum number of palette colours; `None` (the default) keeps every
    /// distinct colour exactly. When a surface exceeds the limit its colours
    /// are quantised by median cut and a `color-quantization` loss is
    /// recorded. In the enhanced Color mode with [`TracingPalette::Exact`]
    /// this also triggers a Limited palette when exceeded.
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
    /// The tracing mode. [`TracingMode::Exact`] (the default) keeps the 0.1.x
    /// pipeline; the other modes select the enhanced pipeline.
    pub mode: TracingMode,
    /// Where Color mode's palette comes from. Ignored in Exact mode.
    pub palette: TracingPalette,
    /// How colour layers relate. Ignored in Exact mode.
    pub method: TracingMethod,
    /// Palette colour count for Limited / Full Tone / Automatic / Document
    /// Library (clamped to 2–256 when used). Default `6`.
    pub colors: u32,
    /// Color detail, 0 (few) – 100 (many), for Full Tone and Automatic.
    /// Default `50.0`.
    pub color_detail: f64,
    /// Black and White: pixels whose Rec. 601 luminance is below this (0–255)
    /// are ink. Default `128`.
    pub threshold: u8,
    /// Noise floor: 4-connected regions smaller than this many pixels are
    /// merged into their most common neighbour. Default `0` (no noise removal).
    pub noise: u32,
    /// Paths (fidelity) 0–100: higher follows the pixels more tightly.
    /// Default `50.0`.
    pub paths: f64,
    /// Corners 0–100: higher keeps more corners. Default `75.0`.
    pub corners: f64,
    /// Replace nearly-straight curves with straight lines; also snaps parts of
    /// circles to true arcs. Default `false`.
    pub snap_curves_to_lines: bool,
    /// Recognise circles/ellipses, rectangles and regular polygons and emit
    /// them as exact shapes. Default `false`.
    pub shapes: bool,
    /// Trace components no wider than [`TracingOptions::stroke_width`] as
    /// stroked centre lines (Create Strokes). Default `false`.
    pub strokes: bool,
    /// Trace areas as filled shapes (Create Fills). Default `true`.
    pub fills: bool,
    /// The widest feature (px) traced as a centre-line stroke. Default `10.0`.
    pub stroke_width: f64,
    /// Swatch colours for [`TracingPalette::DocumentLibrary`], sRGB.
    pub swatches: Vec<[u8; 3]>,
    /// Leave out areas whose palette colour is white or near-white (every
    /// channel at least 245). Default `false`.
    pub ignore_white: bool,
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
            mode: TracingMode::Exact,
            palette: TracingPalette::Exact,
            method: TracingMethod::Abutting,
            colors: 6,
            color_detail: 50.0,
            threshold: 128,
            noise: 0,
            paths: 50.0,
            corners: 75.0,
            snap_curves_to_lines: false,
            shapes: false,
            strokes: false,
            fills: true,
            stroke_width: 10.0,
            swatches: Vec::new(),
            ignore_white: false,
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

    /// The full option set of a built-in preset. `Exact` equals
    /// [`TracingOptions::new`].
    #[must_use]
    pub fn preset(preset: TracingPreset) -> Self {
        let d = TracingOptions::default();
        let color = |colors: u32, paths: f64, corners: f64, noise: u32, method: TracingMethod| {
            TracingOptions {
                mode: TracingMode::Color,
                palette: TracingPalette::Limited,
                colors,
                paths,
                corners,
                noise,
                method,
                ..TracingOptions::default()
            }
        };
        let bw = |threshold: u8, paths: f64, corners: f64, noise: u32, snap: bool| TracingOptions {
            mode: TracingMode::BlackAndWhite,
            threshold,
            paths,
            corners,
            noise,
            ignore_white: true,
            snap_curves_to_lines: snap,
            ..TracingOptions::default()
        };
        match preset {
            TracingPreset::Exact => d,
            TracingPreset::AutoColor => TracingOptions {
                palette: TracingPalette::Automatic,
                color_detail: 85.0,
                ..color(6, 65.0, 60.0, 16, TracingMethod::Abutting)
            },
            TracingPreset::HighFidelityPhoto => TracingOptions {
                palette: TracingPalette::FullTone,
                color_detail: 85.0,
                ..color(64, 50.0, 50.0, 5, TracingMethod::Abutting)
            },
            TracingPreset::LowFidelityPhoto => {
                color(20, 50.0, 50.0, 10, TracingMethod::Overlapping)
            }
            TracingPreset::ThreeColors => color(3, 50.0, 50.0, 15, TracingMethod::Abutting),
            TracingPreset::SixColors => color(6, 50.0, 50.0, 8, TracingMethod::Abutting),
            TracingPreset::SixteenColors => color(16, 50.0, 50.0, 8, TracingMethod::Abutting),
            TracingPreset::ShadesOfGray => TracingOptions {
                mode: TracingMode::Grayscale,
                colors: 8,
                paths: 50.0,
                corners: 50.0,
                noise: 15,
                method: TracingMethod::Overlapping,
                ..TracingOptions::default()
            },
            TracingPreset::BlackAndWhiteLogo => bw(128, 50.0, 75.0, 5, true),
            TracingPreset::SketchedArt => bw(150, 50.0, 50.0, 20, false),
            TracingPreset::Silhouettes => bw(200, 50.0, 50.0, 90, false),
            TracingPreset::LineArt => bw(128, 50.0, 75.0, 20, false),
            TracingPreset::TechnicalDrawing => bw(128, 50.0, 100.0, 1, true),
            TracingPreset::Outline => TracingOptions {
                fills: false,
                strokes: true,
                ..bw(128, 50.0, 75.0, 20, false)
            },
            TracingPreset::FlatLogo => TracingOptions {
                mode: TracingMode::Color,
                palette: TracingPalette::Automatic,
                colors: 8,
                paths: 60.0,
                corners: 50.0,
                noise: 6,
                snap_curves_to_lines: true,
                ..TracingOptions::default()
            },
        }
    }

    /// Replaces the options with a built-in preset's option set.
    #[must_use]
    pub fn with_preset(self, preset: TracingPreset) -> Self {
        TracingOptions::preset(preset)
    }

    /// Sets the tracing mode (`Exact` is the 0.1.x pipeline).
    #[must_use]
    pub fn with_mode(mut self, mode: TracingMode) -> Self {
        self.mode = mode;
        self
    }

    /// Sets the Color mode palette source.
    #[must_use]
    pub fn with_palette(mut self, palette: TracingPalette) -> Self {
        self.palette = palette;
        self
    }

    /// Sets how colour layers relate.
    #[must_use]
    pub fn with_method(mut self, method: TracingMethod) -> Self {
        self.method = method;
        self
    }

    /// Sets the palette colour count.
    #[must_use]
    pub fn with_colors(mut self, colors: u32) -> Self {
        self.colors = colors;
        self
    }

    /// Sets the Color detail (0–100).
    #[must_use]
    pub fn with_color_detail(mut self, color_detail: f64) -> Self {
        self.color_detail = color_detail;
        self
    }

    /// Sets the Black and White luminance threshold.
    #[must_use]
    pub fn with_threshold(mut self, threshold: u8) -> Self {
        self.threshold = threshold;
        self
    }

    /// Sets the noise floor in pixels (0 disables noise removal).
    #[must_use]
    pub fn with_noise(mut self, noise: u32) -> Self {
        self.noise = noise;
        self
    }

    /// Sets the Paths fidelity (0–100).
    #[must_use]
    pub fn with_paths(mut self, paths: f64) -> Self {
        self.paths = paths;
        self
    }

    /// Sets the Corners sensitivity (0–100).
    #[must_use]
    pub fn with_corners(mut self, corners: f64) -> Self {
        self.corners = corners;
        self
    }

    /// Sets whether nearly-straight curves snap to lines (and arcs to
    /// circles).
    #[must_use]
    pub fn with_snap_curves_to_lines(mut self, snap: bool) -> Self {
        self.snap_curves_to_lines = snap;
        self
    }

    /// Sets whether recognised shapes are emitted exactly.
    #[must_use]
    pub fn with_shapes(mut self, shapes: bool) -> Self {
        self.shapes = shapes;
        self
    }

    /// Sets whether thin components are traced as stroked centre lines.
    #[must_use]
    pub fn with_strokes(mut self, strokes: bool) -> Self {
        self.strokes = strokes;
        self
    }

    /// Sets whether areas are traced as filled shapes.
    #[must_use]
    pub fn with_fills(mut self, fills: bool) -> Self {
        self.fills = fills;
        self
    }

    /// Sets the widest feature traced as a centre-line stroke, in pixels.
    #[must_use]
    pub fn with_stroke_width(mut self, stroke_width: f64) -> Self {
        self.stroke_width = stroke_width;
        self
    }

    /// Sets the swatch colours for [`TracingPalette::DocumentLibrary`].
    #[must_use]
    pub fn with_swatches(mut self, swatches: Vec<[u8; 3]>) -> Self {
        self.swatches = swatches;
        self
    }

    /// Sets whether white/near-white areas are left out.
    #[must_use]
    pub fn with_ignore_white(mut self, ignore_white: bool) -> Self {
        self.ignore_white = ignore_white;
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
        if self.mode != TracingMode::Exact {
            for (name, value) in [
                ("color_detail", self.color_detail),
                ("paths", self.paths),
                ("corners", self.corners),
            ] {
                if !value.is_finite() {
                    return Err(TracingError::new(
                        "invalid-options",
                        format!("{name} must be finite, got {value}"),
                    ));
                }
            }
            if self.colors == 0 {
                return Err(TracingError::new(
                    "invalid-options",
                    "colors must be at least 2",
                ));
            }
            if !self.stroke_width.is_finite() || self.stroke_width < 0.0 {
                return Err(TracingError::new(
                    "invalid-options",
                    format!(
                        "stroke_width must be finite and non-negative, got {}",
                        self.stroke_width
                    ),
                ));
            }
            if self.strokes && self.stroke_width <= 0.0 {
                return Err(TracingError::new(
                    "invalid-options",
                    "stroke_width must be positive when strokes are enabled",
                ));
            }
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
    if options.mode != TracingMode::Exact {
        let drawing = pipeline::trace_enhanced(
            width,
            height,
            surface.width,
            surface.height,
            &rgba,
            options,
            &mut report,
        )?;
        return Ok((drawing, report));
    }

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
            for (channel, _) in entries[members[0]].0.iter().enumerate() {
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
