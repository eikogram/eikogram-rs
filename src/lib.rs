//! # eikogram — the Vector Image Model (VIM)
//!
//! The format-neutral vector drawing super-model (eikogram/eikogram-svg-ruby#102): one
//! internal model for DRAWING semantics, of which file formats are encodings.
//! SVG is one serialization of it (the `eikogram` projection in the
//! `eikogram-svg` SVG model); EMF is another encoding (the emf workspace's
//! projection); pixel rasterization is a third lane.
//!
//! ## The projection contract
//!
//! Format models implement [`ToDrawing`] / [`FromDrawing`] in their own
//! `eikogram.rs` module, and every projection carries a [`LossReport`]
//! (faithful or loud). The hub composes `format -> drawing -> format`.
//!
//! ## What the VIM holds
//!
//! Format-free drawing semantics only — no EMF record names, no SVG element
//! names, no PS operators:
//!
//! * **canvas state** — output dimensions, the preamble anchor applied to all
//!   content, and transform groups opened/closed around content;
//! * **geometry** — paths (move/line/cubic arc segments over f64 points,
//!   y-down document pixels), rects, rounded rects, ellipses;
//! * **painting** — fills (solid/none/pattern/hatch references), strokes
//!   (resolved width, dash, caps, joins, miter limit), clip references. The
//!   `gradients` feature adds linear and radial gradient fills with
//!   colour+alpha stops and the opacity fields on the fill, stroke, and run
//!   paint (eikogram/eikogram-svg-ruby#178);
//! * **text runs** — resolved placement, font identity, anchors, content;
//! * **raster references** — embedded images as opaque payload handles (the
//!   pixel data itself belongs to the raster side, claricle/emf#89).
//!
//! ## Determinism as a design property
//!
//! The parity gate compares FINAL serialized bytes, so the VIM carries
//! everything the serializers need and nothing format-specific:
//!
//! * every coordinate is already in output space (the producing transformer
//!   applies its device/viewport mapping before constructing geometry);
//! * paint carries resolved values (a stroke width is either the literal
//!   one-pixel form or a scaled number — never "depends on the source
//!   units");
//! * identifiers (clip defs, pattern defs) are carried as values so a
//!   producing transformer can reproduce its reference ID stream exactly;
//! * geometry carries its linear join style (tuple vs sequence) because the
//!   two authoring families serialize differently.
//!
//! ## Arrangements
//!
//! A drawn shape's paint attaches to its geometry in an authoring-specific
//! arrangement (a filled region outlines differently than a stroked contour,
//! and a deferred path paints when its closing action lands). The VIM carries
//! that arrangement as an enum value so a serializer needs no format
//! knowledge to emit — see [`paint::Arrangement`].
//!
//! ## The rasterization lane
//!
//! The optional `raster` feature carries the eikogram -> eikopixel
//! projection: [`raster::rasterize`] turns a [`Drawing`] into an
//! `eikopixel::Surface`. With the `gradients` feature also enabled, linear
//! and radial gradient fills are rasterized (in `UserSpaceOnUse` or
//! `ObjectBoundingBox` units, with optional gradient transforms, focal
//! circles, and spread modes). When the caller supplies fonts in
//! [`RasterOptions::fonts`], text runs are shaped with rustybuzz, outlined
//! with skrifa, and painted with the run colour. The feature is off by
//! default so model-only consumers keep the crate's zero-dependency
//! footprint.
//!
//! The optional `tracing` feature carries the inverse projection
//! (claricle/claricle#148): [`tracing::trace`] turns an `eikopixel::Surface`
//! into a [`Drawing`]. The default `TracingMode::Exact` is the 0.1.x
//! pipeline (colour-region extraction, boundary tracing, polygon
//! simplification); `TracingMode::BlackAndWhite`, `TracingMode::Grayscale`
//! and `TracingMode::Color` (also reachable through `TracingPreset`) run
//! the enhanced pipeline ported from craft-trace: quantisation modes, noise
//! removal, sub-pixel contour placement, shared curve fitting, shape
//! recognition and centre-line strokes. Everything pixels cannot represent is
//! reported in a [`LossReport`]. The feature depends only on `eikopixel` and
//! is off by default.
//!
//! The optional `gradients` feature carries the gradient/alpha paint
//! vocabulary: the `Gradient*` types, `FillStyle::Gradient`, and the
//! opacity fields on [`Fill`], [`Stroke`], and [`PathPaint`]. It is
//! off by default because the published format crates match the 0.1.x
//! vocabulary exhaustively; with the feature off the public types, variants,
//! fields, and behaviour are exactly those of `eikogram` 0.1.x.
//!
//! The optional `diagnostics` feature carries the diagnostics-v1 report
//! model ([`diagnostics`]): a `Report` carrying a `Producer`, the `Profile`
//! checked, the verdict, the derived `Summary` and the ordered `Diagnostic`
//! list, with its canonical serde JSON wire form. The feature is off by
//! default so model-only consumers keep the crate's zero-dependency
//! footprint.
//!
//! The optional `layout` feature carries the text layout module
//! ([`layout`]): UAX #14 line-break opportunities with JLREQ/CLREQ kinsoku,
//! Korean word rules, Indic akshara breaks and mandatory breaks
//! ([`layout::segment`]); UAX #9 bidirectional levels, line reordering and
//! mirroring ([`layout::bidi`]); Knuth–Plass box/glue/penalty line breaking
//! ([`layout::linebreak`]); smart quotes ([`layout::quotes`]); and a
//! multi-run paragraph API ([`layout::paragraph`]). With `raster` also
//! enabled, rasterized text runs are laid out through this module
//! (bidirectional runs, mandatory line breaks, and the
//! [`raster::RasterOptions::text_wrap`] soft-wrap measure). The feature is
//! off by default so model-only consumers keep the crate's zero-dependency
//! footprint.
//!
//! The optional `pathops` feature carries the geometry and path-operations
//! module ([`pathops`]): the anchor-based editable path model with adapters
//! to and from [`PathGeometry`], curve-preserving booleans, Pathfinder /
//! Shape Builder regions, Live Paint, offset path and outline stroke,
//! simplify, cubic fitting, live corners, shape recognition, arc-length
//! parameterisation, fill/stroke containment and flattening, adapted from
//! Photocraft's `craft-geom` and `craft-pathops` (MIT OR Apache-2.0). It
//! depends on `kurbo`, `serde`, `thiserror` and the vendored patched
//! `linesweeper` fork, so it is off by default and model-only consumers keep
//! the crate's zero-dependency footprint.
//!
//! ## Boundaries
//!
//! Pure data; deterministic construction; zero format concepts. EMF mapping
//! lives in the emf workspace; SVG projection lives in the `eikogram-svg`
//! crate; this crate serializes nothing outside the optional `diagnostics`
//! wire form.

#[cfg(feature = "diagnostics")]
pub mod diagnostics;
pub mod drawing;
pub mod geometry;
#[cfg(feature = "layout")]
pub mod layout;
pub mod paint;
#[cfg(feature = "pathops")]
pub mod pathops;
pub mod projection;
pub mod raster;
pub mod text;
#[cfg(feature = "tracing")]
pub mod tracing;

pub use drawing::{
    ArcForm, ArcKind, BareRect, Canvas, ClipDef, ClipShape, DevicePoint, DeviceRect, Draw,
    DrawBody, Drawing, FigurePaint, HatchPatternDef, ImageArrangement, ImageDraw, Item, PathDraw,
    PathProgram, Preamble, Provenance, RasterPatternDef, ShapeDraw, ShapeKind,
};
pub use geometry::{CoordJoin, Matrix, PathGeometry, Segment};
pub use paint::{
    Arrangement, Color, Dash, DeviceBrush, DevicePaint, DevicePen, Fill, FillStyle, HatchStyle,
    LineCap, LineJoin, PathPaint, Stroke, Width,
};
#[cfg(feature = "gradients")]
pub use paint::{
    Gradient, GradientKind, GradientPoint, GradientSpread, GradientStop, GradientUnits,
};
pub use projection::{FromDrawing, LossEntry, LossReport, ToDrawing};
#[cfg(feature = "raster")]
pub use raster::{rasterize, RasterOptions};
pub use raster::{Raster, RasterFormat};
pub use text::{BaselineMode, TextAnchor, TextDraw, TextNative, TextRun};
#[cfg(feature = "tracing")]
pub use tracing::{
    trace, FromSurface, TracingError, TracingMethod, TracingMode, TracingOptions, TracingPalette,
    TracingPreset,
};
