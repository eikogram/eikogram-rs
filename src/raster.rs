//! Raster references and the rasterization lane.
//!
//! The VIM carries embedded images as opaque [`Raster`] payload handles:
//! pixel data itself belongs to the raster side (claricle/emf#89), so the
//! model carries only the resolved payload plus its wire format.
//!
//! The optional `raster` feature adds the rasterization lane — the
//! eikogram -> eikopixel projection: [`rasterize`] turns a [`Drawing`] into
//! an `eikopixel::Surface` with a pure-Rust anti-aliased scanline engine
//! (`tiny-skia`). The feature is off by default so model-only consumers keep
//! the crate's zero-dependency footprint.
#![allow(dead_code)]

#[cfg(feature = "raster")]
mod geometry;
#[cfg(all(feature = "raster", feature = "gradients"))]
mod gradient;
#[cfg(feature = "raster")]
mod text;
#[cfg(feature = "raster")]
mod walk;

#[cfg(feature = "raster")]
use crate::{Drawing, LossReport};
#[cfg(feature = "raster")]
use eikopixel::Surface;

/// The payload format of a raster reference. JPEG carries whether its payload
/// was zero-padded to a triple boundary (a reference-emission quirk that
/// changes the encoded form; the producing transformer resolves it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RasterFormat {
    Png,
    Jpeg { zero_padded: bool },
}

/// An embedded raster payload: opaque bytes plus their format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub format: RasterFormat,
    pub payload: Vec<u8>,
}

/// Options for rasterizing an Eikogram drawing.
#[cfg(feature = "raster")]
#[derive(Clone, Debug, PartialEq)]
pub struct RasterOptions {
    /// Output pixels per drawing unit (canvas user unit). Must be finite and
    /// positive.
    pub scale: f64,
    /// Optional background colour as straight-alpha RGBA; `None` leaves the
    /// surface transparent.
    pub background: Option<[u8; 4]>,
    /// Font blobs (TTF/OTF/TTC bytes) available to text runs. Empty by
    /// default: a drawing carrying text then records the `text` loss. When
    /// supplied, a run selects its face by family name (see
    /// [`RasterOptions::with_font`]).
    pub fonts: Vec<Vec<u8>>,
    /// Soft-wrap width for rasterized text runs, in drawing units. `None`
    /// (the default) lays each run out on one line per mandatory break
    /// (newline); a positive finite width wraps lines to that measure with
    /// UAX #14 line breaks and kinsoku, aligning them to the run's anchor.
    /// Requires the `layout` feature.
    #[cfg(feature = "layout")]
    pub text_wrap: Option<f64>,
    /// Line-break options for rasterized text runs: JLREQ/CLREQ kinsoku and
    /// the Korean word setting (see [`crate::layout::segment::Options`]).
    /// Requires the `layout` feature.
    #[cfg(feature = "layout")]
    pub text_breaks: crate::layout::segment::Options,
}

#[cfg(feature = "raster")]
impl Default for RasterOptions {
    fn default() -> Self {
        RasterOptions {
            scale: 1.0,
            background: None,
            fonts: Vec::new(),
            #[cfg(feature = "layout")]
            text_wrap: None,
            #[cfg(feature = "layout")]
            text_breaks: crate::layout::segment::Options::default(),
        }
    }
}

#[cfg(feature = "raster")]
impl RasterOptions {
    /// Options at the given pixels-per-drawing-unit scale with a transparent
    /// background and no supplied fonts.
    #[must_use]
    pub fn new(scale: f64) -> Self {
        RasterOptions {
            scale,
            background: None,
            fonts: Vec::new(),
            #[cfg(feature = "layout")]
            text_wrap: None,
            #[cfg(feature = "layout")]
            text_breaks: crate::layout::segment::Options::default(),
        }
    }

    /// Sets the soft-wrap width for rasterized text runs, in drawing units:
    /// lines wrap to this measure with UAX #14 line breaks and the configured
    /// kinsoku ([`RasterOptions::text_breaks`]). Requires the `layout`
    /// feature.
    #[cfg(feature = "layout")]
    #[must_use]
    pub fn with_text_wrap(mut self, width: f64) -> Self {
        self.text_wrap = Some(width);
        self
    }

    /// Sets the line-break options for rasterized text runs (kinsoku rules
    /// and the Korean word setting). Requires the `layout` feature.
    #[cfg(feature = "layout")]
    #[must_use]
    pub fn with_text_breaks(mut self, breaks: crate::layout::segment::Options) -> Self {
        self.text_breaks = breaks;
        self
    }

    /// Sets the background to a straight-alpha RGBA colour.
    #[must_use]
    pub fn with_background(mut self, background: [u8; 4]) -> Self {
        self.background = Some(background);
        self
    }

    /// Appends one supplied font (TTF, OTF, or TTC bytes) to the font set.
    ///
    /// Supplying fonts enables text run rasterization: shape with rustybuzz,
    /// extract outlines with skrifa, and paint them with the run colour.
    /// Without any supplied font, text runs keep their `text` loss.
    #[must_use]
    pub fn with_font(mut self, font: impl AsRef<[u8]>) -> Self {
        self.fonts.push(font.as_ref().to_vec());
        self
    }

    /// Replaces the supplied font set with the given font blobs (TTF, OTF,
    /// or TTC bytes).
    #[must_use]
    pub fn with_fonts<I, F>(mut self, fonts: I) -> Self
    where
        I: IntoIterator<Item = F>,
        F: AsRef<[u8]>,
    {
        self.fonts = fonts
            .into_iter()
            .map(|font| font.as_ref().to_vec())
            .collect();
        self
    }
}

/// Rasterizes `drawing` into an RGBA-8 [`eikopixel::Surface`].
///
/// The output surface is `ceil(canvas.width * options.scale)` by
/// `ceil(canvas.height * options.scale)` pixels with stride `width * 4`.
///
/// The rasterizer walks the drawing's display list in order, applying
/// transform groups, state pushes, clips, fills, and strokes:
///
/// * **geometry** — rects, rounded rects, ellipses, path geometry (move /
///   line / cubic / elliptical arc / close), and the native circular arc
///   family (arc, chord, pie);
/// * **paint** — solid fills and strokes, stroke widths (all [`crate::Width`]
///   forms), caps, joins, miter limits, and dash arrays, from either the
///   normalized [`crate::PathPaint`] or the resolved [`crate::DevicePaint`];
/// * **gradient fills** (`gradients` feature) — linear gradients and
///   two-circle radial gradients (with optional focal point and focal
///   radius), in `UserSpaceOnUse` or `ObjectBoundingBox` units, with an
///   optional gradient transform, all three spread modes (`Pad`, `Reflect`,
///   `Repeat`), stop alpha, fill opacity, and run opacity, honouring group
///   transforms and clips;
/// * **pattern fills** — raster patterns ([`crate::Item::DefineRasterPattern`])
///   are decoded (PNG and JPEG) and tiled in the path's coordinate space
///   with the tile grid anchored at the path's bounding-box origin; hatch
///   patterns ([`crate::Item::DefineHatchPattern`]) are lowered to geometric
///   lines on the GDI 8-unit hatch tile with 1-unit strokes (`ForwardDiagonal`
///   runs downward left-to-right, `BackDiagonal` upward left-to-right) and
///   their optional background colour;
/// * **embedded images** — a [`crate::DrawBody::Image`] payload is decoded
///   and composited into its arrangement rectangle (all four
///   [`crate::ImageArrangement`] families; negative extents are normalised)
///   with nearest-neighbour sampling, honouring transforms and clips;
/// * **text runs** — when the caller supplies fonts in
///   [`RasterOptions::fonts`], a [`crate::DrawBody::Text`] run selects its
///   face by family/weight/italic from the fonts' name tables, is shaped
///   with rustybuzz, outlined with skrifa, and painted with the run colour.
///   Placement follows the model's serializer semantics: `AtY` puts the
///   baseline at `y` and `Raised` at `y + 0.9 * font_height`; `Start` /
///   `Middle` / `End` anchor the total shaped advance at `x`; the
///   whole-degree rotation turns the run about its anchor point
///   (`(x, baseline_y)`, clockwise-positive in the y-down output space).
///   Underline and strikeout are drawn as filled rectangles spanning the
///   advance from the font's `post`/`OS/2` decoration metrics (with
///   documented fallbacks). With the `layout` feature also enabled, runs are
///   laid out with UAX #9 bidirectional levels (right-to-left and mixed runs
///   render instead of recording `text-layout-unsupported`), mandatory
///   breaks start new lines, and `RasterOptions::text_wrap` soft-wraps lines
///   with UAX #14 and kinsoku. Transforms, clips, masks, and state apply as
///   for any other draw; fill opacity and run opacity scale the text alpha
///   under the `gradients` feature. With no supplied fonts a text run keeps
///   the `text` loss;
/// * **state** — transform groups, state push/pop, the canvas preamble
///   anchor, the canvas device-scale mapping, run-local origins and finer
///   device-scale overrides, run world transforms;
/// * **clipping** — clip rectangles, clip definitions referenced by paint,
///   per-run clip brackets (including the joined-bracket chain), clip resets,
///   and `ClipFromPath` (which clips to the most recent drawn path, keeping
///   the transform it was drawn under, and intersects any existing clip);
/// * **provenance rectangles** — bare rects with parseable numeric and hex
///   colour attributes.
///
/// Anything the drawing carries that is not representable is recorded in the
/// returned [`LossReport`] rather than silently dropped — text runs without
/// supplied fonts, gradient fills with no colour stops or invalid/non-finite
/// geometry or a non-invertible transform, pattern or hatch references with
/// no matching definition (or an undecodable pattern payload), embedded
/// images whose payload cannot be decoded, and a `ClipFromPath` with no
/// current drawing path. Text rasterization adds its own codes: `text` (the
/// run has no usable font or an invalid placement), `text-font-invalid` (a
/// supplied font blob could not be parsed), `text-font-substituted` (the
/// requested family is not supplied; the first usable face was used),
/// `text-missing-glyph` (the selected font has no glyph for a character),
/// `text-layout-unsupported` (a vertical run, and without `layout` a
/// right-to-left one), and `text-outline-unavailable` (a shaped glyph has no
/// usable vector outline).
/// Per the eikogram projection contract, a non-empty report is answered
/// as `Err` (faithful or loud).
///
/// # Errors
///
/// Returns a [`LossReport`] when the options or canvas cannot produce a
/// surface (`invalid-options`, `invalid-canvas`), or when any item in the
/// drawing cannot be represented faithfully (one entry per loss, e.g. `text`,
/// `text-font-invalid`, `image`, `pattern-fill`, `hatch-fill`,
/// `gradient-fill`, `clip-from-path`).
#[cfg(feature = "raster")]
pub fn rasterize(drawing: &Drawing, options: &RasterOptions) -> Result<Surface, LossReport> {
    walk::render(drawing, options)
}
