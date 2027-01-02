//! Text rasterization: font selection, shaping, outline extraction, and
//! decoration geometry.
//!
//! Text runs are rasterized only when the caller supplies font bytes in
//! [`RasterOptions::fonts`](super::RasterOptions::fonts). With no supplied
//! fonts a text run keeps the historical `text` loss.
//!
//! # Model semantics
//!
//! The rasterizer reads [`TextDraw`] the way the model's producers and
//! serializers carry it (`eikogram-to-svg`'s `emit_text`, the EMF/WMF
//! producers' `push_text`, the CGM alignment mapping, and the PDF/PS text
//! matrices):
//!
//! * **baseline** — [`BaselineMode::AtY`] places the glyph baseline at `y`.
//!   [`BaselineMode::Raised`] places the run's reference top edge at `y`, so
//!   the baseline sits at `y + 0.9 * font_height` (the serializer's
//!   `raise = font_height * 0.9`).
//! * **anchor** — [`TextAnchor::Start`] puts the run origin at `x`;
//!   [`TextAnchor::Middle`] centres the total shaped advance on `x`
//!   (`-advance / 2`); [`TextAnchor::End`] ends the run at `x`
//!   (`-advance`). This is the SVG `text-anchor` convention the model emits.
//!   With the `layout` feature, a right-to-left paragraph anchors at its start
//!   (right) edge for `Start` and at its end (left) edge for `End`.
//! * **rotation** — whole degrees, clockwise positive in the y-down output
//!   space (the SVG `rotate()` sign, matching the PDF text matrix, the PS
//!   `Rotate(-rotation)` operator, the EMF/WMF escapement conversion, and
//!   the CGM base-vector mapping). The run rotates about its anchor point
//!   `(x, baseline_y)` after the anchor shift, so advances and decorations
//!   rotate with the glyphs.
//! * **font height** — the em square (`head.unitsPerEm`) maps to
//!   `font_height` output units, matching the SVG `font-size`.
//! * **decorations** — underline and strikeout are filled rectangles
//!   spanning the run's total advance. Their top edge and thickness come
//!   from the font's `post` underline and `OS/2` strikeout metrics (font
//!   y-up, offset to the top edge from the baseline), scaled by the em
//!   scale. A font without a usable metric falls back to 10% of the em
//!   below the baseline (underline) or 30% above (strikeout), with 5% of
//!   the em thickness.
//!
//! # Bidirectional and line layout
//!
//! With the `layout` feature enabled (see [`crate::layout`]) a run's content
//! is laid out with UAX #9 bidirectional levels and UAX #14 line breaks
//! instead of assuming one left-to-right line:
//!
//! * **bidi** — the paragraph's embedding levels are resolved over the whole
//!   run; each line is reordered into visual runs (rules L1 and L2), every
//!   directional run is shaped in its own direction (a right-to-left run is
//!   shaped right-to-left, the shaper mirroring characters per rule L4), and
//!   the runs are placed left to right. A right-to-left or mixed run is no
//!   longer a `text-layout-unsupported` loss.
//! * **mandatory breaks** — newlines and the other UAX #14 mandatory breaks
//!   split the run into lines laid downward, each line advancing
//!   `1.2 * font_height` from the previous baseline. The line-separator
//!   characters are not drawn.
//! * **soft wrapping** — when [`RasterOptions::text_wrap`](super::RasterOptions::text_wrap)
//!   is set to a positive finite width, the run is wrapped to that measure
//!   with UAX #14 and kinsoku ([`RasterOptions::text_breaks`](super::RasterOptions::text_breaks):
//!   JLREQ/CLREQ kinsoku, Korean word rules, Indic akshara breaks), breaking
//!   overlong words between extended grapheme clusters. Lines are aligned to
//!   the anchor (`Start`, `Middle`, `End`) within the measure, direction-
//!   aware for right-to-left paragraphs. Nothing is wrapped when the width is
//!   `None`.
//! * **decorations** span each line's advance on the line's baseline.
//!
//! Without the `layout` feature only single-line, left-to-right horizontal
//! runs are laid out; a right-to-left or vertical run records
//! `text-layout-unsupported`.
//!
//! # Font selection
//!
//! Each supplied font blob is parsed with skrifa (a TrueType collection
//! contributes each of its faces, in index order). A run's
//! [`TextDraw::face`] is matched case-insensitively against the fonts'
//! typographic or legacy family name. Among the faces of a matching family,
//! the italic/oblique style matching the run is preferred, then the closest
//! weight (a `TextDraw::weight` of zero means 400), with supplied order
//! breaking the remaining ties. A run with no family identity uses the
//! first supplied face. A requested family that matches nothing falls back
//! deterministically to the first supplied face and records
//! `text-font-substituted`. No synthetic italics or bolding are applied.
//!
//! # Loss codes
//!
//! * `text` — the run cannot be rasterized at all: no fonts were supplied,
//!   every supplied font was unusable, or the run's placement or font
//!   height is non-finite or non-positive (or, with `layout`, the configured
//!   text wrap width is).
//! * `text-font-invalid` — a supplied font blob (or a face inside it) could
//!   not be parsed, or the selected face has no usable framing data.
//! * `text-font-substituted` — the requested family is not among the
//!   supplied fonts; the first usable face was used instead.
//! * `text-missing-glyph` — the selected font has no glyph for a character
//!   in the run (the `.notdef` glyph is not drawn).
//! * `text-layout-unsupported` — shaping resolved to a vertical flow, which
//!   this rasterizer does not lay out; without the `layout` feature a
//!   right-to-left flow is reported here too.
//! * `text-outline-unavailable` — the selected font has no usable vector
//!   outline for a shaped glyph (e.g. a bitmap-only font), or the outline
//!   failed to draw.

use skrifa::attribute::Style;
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::Decoration;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};
use tiny_skia::{Path, PathBuilder, Rect, Transform};

use crate::{BaselineMode, LossReport, TextAnchor, TextDraw};

use super::RasterOptions;

/// The raised baseline offset as a fraction of the font height (the model
/// serializer's `raise = font_height * 0.9`).
const RAISED_BASELINE_FRACTION: f64 = 0.9;

/// Fallback underline offset from the baseline, in ems (font y-up: below
/// the baseline).
const FALLBACK_UNDERLINE_OFFSET_EM: f64 = -0.1;

/// Fallback strikeout offset from the baseline, in ems (above the
/// baseline).
const FALLBACK_STRIKEOUT_OFFSET_EM: f64 = 0.3;

/// Fallback decoration thickness, in ems.
const FALLBACK_DECORATION_THICKNESS_EM: f64 = 0.05;

/// The normal weight used when a run carries the omitted zero weight.
const NORMAL_WEIGHT: f32 = 400.0;

/// A parsed supplied font face: the selection facts read from its name and
/// classification tables.
#[derive(Clone, Debug)]
struct FontFace {
    /// Index into the supplied font blobs.
    blob: usize,
    /// Face index inside the blob (a single font is always 0; a TrueType
    /// collection enumerates its faces).
    face_index: u32,
    /// The normalized (trimmed, lowercased) family names: the typographic
    /// family name and the legacy family name, when the font carries them.
    families: Vec<String>,
    /// A display label for loss details.
    label: String,
    /// The font weight class.
    weight: f32,
    /// Whether the face is italic or oblique.
    italic: bool,
}

impl FontFace {
    /// Reads the selection metadata of one face. Returns `None` when the
    /// face has no usable `head` table (e.g. a truncated or malformed blob).
    fn read(font: &FontRef<'_>, blob: usize, face_index: u32) -> Option<Self> {
        let metrics = font.metrics(Size::unscaled(), LocationRef::default());
        if metrics.units_per_em == 0 {
            return None;
        }
        let attributes = font.attributes();
        let typographic = localized_name(font, StringId::TYPOGRAPHIC_FAMILY_NAME);
        let legacy = localized_name(font, StringId::FAMILY_NAME);
        let label = typographic
            .clone()
            .or_else(|| legacy.clone())
            .unwrap_or_else(|| format!("supplied font #{blob} face {face_index}"));
        let families = typographic
            .into_iter()
            .chain(legacy)
            .map(|family| normalize_family(&family))
            .collect();
        Some(FontFace {
            blob,
            face_index,
            families,
            label,
            weight: attributes.weight.value(),
            italic: !matches!(attributes.style, Style::Normal),
        })
    }
}

/// Reads the best localized string for `id`, trimmed and non-empty.
fn localized_name(font: &FontRef<'_>, id: StringId) -> Option<String> {
    let name = font.localized_strings(id).english_or_first()?.to_string();
    let trimmed = name.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Normalizes a family name for matching: trimmed, lowercased.
fn normalize_family(name: &str) -> String {
    name.trim()
        .trim_matches(['"', '\''])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The supplied font set, parsed for face selection.
pub(super) struct TextEngine<'a> {
    blobs: &'a [Vec<u8>],
    faces: Vec<FontFace>,
    /// Soft-wrap width for text runs, when the caller configured one.
    #[cfg(feature = "layout")]
    wrap: Option<f64>,
    /// Line-break options for text runs.
    #[cfg(feature = "layout")]
    breaks: crate::layout::segment::Options,
}

/// A laid-out text run: the filled path in anchor-local coordinates
/// (baseline along +x from the anchor, y downward, unrotated) and the
/// transform that rotates it about the anchor point and places it at the
/// resolved output position.
pub(super) struct TextLayout {
    pub(super) path: Path,
    pub(super) transform: Transform,
}

/// Shaped glyphs with their positions, as HarfBuzz returns them.
type ShapedGlyphs = Vec<(rustybuzz::GlyphInfo, rustybuzz::GlyphPosition)>;

/// A shaped slice of a text run placed in the anchor-local frame.
struct PlacedPiece {
    /// The shaped glyphs with their positions.
    glyphs: ShapedGlyphs,
    /// The shaped slice; glyph clusters index into it.
    text: String,
    /// Pen origin along the baseline, output units (includes the anchor
    /// shift).
    x: f64,
    /// Baseline offset below the run's first baseline, output units (positive
    /// downward).
    baseline: f64,
}

/// The horizontal span of a decoration on one line.
struct DecorationSpan {
    x: f64,
    advance: f64,
    baseline: f64,
}

/// Shapes one slice with HarfBuzz (rustybuzz) and returns the resolved
/// direction, the shaped glyphs and the advance in font units.
fn shape_slice(
    shaper: &rustybuzz::Face<'_>,
    text: &str,
    direction: Option<rustybuzz::Direction>,
) -> (rustybuzz::Direction, ShapedGlyphs, f64) {
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    if let Some(direction) = direction {
        buffer.set_direction(direction);
    }
    let resolved = buffer.direction();
    let glyphs = rustybuzz::shape(shaper, &[], buffer);
    let positions = glyphs.glyph_positions();
    let advance = positions
        .iter()
        .map(|position| f64::from(position.x_advance))
        .sum::<f64>();
    let shaped = glyphs
        .glyph_infos()
        .iter()
        .copied()
        .zip(positions.iter().copied())
        .collect();
    (resolved, shaped, advance)
}

/// Whether a shaping direction is horizontal (laid out by this rasterizer).
fn is_horizontal(direction: rustybuzz::Direction) -> bool {
    matches!(
        direction,
        rustybuzz::Direction::LeftToRight
            | rustybuzz::Direction::RightToLeft
            | rustybuzz::Direction::Invalid
    )
}

/// The anchor's pen offset for a line of `advance` width. `rtl`: the line's
/// paragraph direction is right to left, so `Start` is the right edge and
/// `End` the left.
fn anchor_shift(anchor: TextAnchor, advance: f64, rtl: bool) -> f64 {
    match anchor {
        TextAnchor::Start => {
            if rtl {
                -advance
            } else {
                0.0
            }
        }
        TextAnchor::Middle => -advance / 2.0,
        TextAnchor::End => {
            if rtl {
                0.0
            } else {
                -advance
            }
        }
    }
}

/// The transform that rotates the anchor-local frame about the anchor point
/// `(x, baseline_y)` and places it at the resolved output position.
fn run_transform(text: &TextDraw) -> Transform {
    let baseline_y = match text.baseline {
        BaselineMode::AtY => text.y,
        BaselineMode::Raised => text.y + text.font_height * RAISED_BASELINE_FRACTION,
    };
    let radians = f64::from(text.rotation.unwrap_or(0)).to_radians();
    let (sin, cos) = radians.sin_cos();
    Transform::from_row(
        cos as f32,
        sin as f32,
        -sin as f32,
        cos as f32,
        text.x as f32,
        baseline_y as f32,
    )
}

/// Builds the filled path of the placed pieces and decorations and attaches
/// the run's placement transform. Records missing-glyph and unavailable-
/// outline losses.
#[allow(clippy::too_many_arguments)]
fn finish_layout(
    font: &FontRef<'_>,
    scale: f64,
    units_per_em: f64,
    pieces: &[PlacedPiece],
    decorations: &[DecorationSpan],
    text: &TextDraw,
    face_label: &str,
    losses: &mut LossReport,
) -> Option<TextLayout> {
    let metrics = font.metrics(Size::unscaled(), LocationRef::default());
    let outlines = font.outline_glyphs();
    let mut builder = PathBuilder::new();
    let mut missing_cluster: Option<(usize, u32)> = None;
    let mut outline_loss = false;
    for (piece_index, piece) in pieces.iter().enumerate() {
        let mut pen_font_units = 0.0_f64;
        for (info, position) in &piece.glyphs {
            let glyph_id = info.glyph_id;
            if glyph_id == 0 {
                let key = (piece_index, info.cluster);
                if missing_cluster != Some(key) {
                    missing_cluster = Some(key);
                    let character = piece
                        .text
                        .get(info.cluster as usize..)
                        .and_then(|rest| rest.chars().next());
                    let description = match character {
                        Some(character) => {
                            format!("{character:?} (U+{:04X})", u32::from(character))
                        }
                        None => format!("cluster {}", info.cluster),
                    };
                    losses.push(
                        "text-missing-glyph",
                        format!(
                            "text run {:?} has no glyph for {description} in {}",
                            text.content, face_label
                        ),
                    );
                }
            } else if let Some(outline) = outlines.get(skrifa::GlyphId::new(glyph_id)) {
                let dx = piece.x + (pen_font_units + f64::from(position.x_offset)) * scale;
                let dy = piece.baseline - f64::from(position.y_offset) * scale;
                let mut glyph_pen = GlyphPen {
                    builder: &mut builder,
                    dx,
                    dy,
                    scale,
                };
                let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
                if let Err(error) = outline.draw(settings, &mut glyph_pen) {
                    if !outline_loss {
                        outline_loss = true;
                        losses.push(
                            "text-outline-unavailable",
                            format!(
                                "glyph {glyph_id} in {face_label} has no usable outline: {error}"
                            ),
                        );
                    }
                }
            } else if !outline_loss {
                outline_loss = true;
                losses.push(
                    "text-outline-unavailable",
                    format!("glyph {glyph_id} in {face_label} has no usable vector outline"),
                );
            }
            pen_font_units += f64::from(position.x_advance);
        }
    }
    for span in decorations {
        if text.underline {
            let (top, thickness) = decoration_vertical(
                metrics.underline,
                scale,
                units_per_em,
                FALLBACK_UNDERLINE_OFFSET_EM,
                FALLBACK_DECORATION_THICKNESS_EM,
            );
            push_decoration(
                &mut builder,
                span.x,
                span.advance,
                span.baseline + top,
                thickness,
            );
        }
        if text.strikeout {
            let (top, thickness) = decoration_vertical(
                metrics.strikeout,
                scale,
                units_per_em,
                FALLBACK_STRIKEOUT_OFFSET_EM,
                FALLBACK_DECORATION_THICKNESS_EM,
            );
            push_decoration(
                &mut builder,
                span.x,
                span.advance,
                span.baseline + top,
                thickness,
            );
        }
    }
    let path = builder.finish()?;
    Some(TextLayout {
        path,
        transform: run_transform(text),
    })
}

/// Splits `content` at mandatory line breaks: each returned range is one
/// line's displayed text, without the line-separator characters. A trailing
/// break adds no trailing empty line.
#[cfg(feature = "layout")]
fn mandatory_line_ranges(
    content: &str,
    options: &crate::layout::segment::Options,
) -> Vec<std::ops::Range<usize>> {
    let len = content.len();
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for brk in crate::layout::segment::line_breaks(content, options) {
        if !brk.mandatory {
            continue;
        }
        let offset = brk.offset.min(len);
        let mut end = offset;
        while end > start {
            match content[..end].chars().next_back() {
                Some(c) if is_line_break_char(c) => end -= c.len_utf8(),
                _ => break,
            }
        }
        ranges.push(start..end.max(start));
        start = offset;
    }
    if ranges.is_empty() {
        ranges.push(0..len);
    }
    ranges
}

/// Whether `c` is a mandatory line break character (UAX #14 class BK, CR, LF
/// or NL).
#[cfg(feature = "layout")]
fn is_line_break_char(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{0085}' | '\u{000B}' | '\u{000C}' | '\u{2028}' | '\u{2029}'
    )
}

impl<'a> TextEngine<'a> {
    /// Parses the supplied fonts' selection metadata, recording a
    /// `text-font-invalid` loss for each blob (or face) that cannot be
    /// parsed.
    pub(super) fn new(options: &'a RasterOptions, losses: &mut LossReport) -> Self {
        let mut faces = Vec::new();
        for (blob, data) in options.fonts.iter().enumerate() {
            match FileRef::new(data) {
                Ok(file) => {
                    for (index, font) in file.fonts().enumerate() {
                        match font {
                            Ok(font) => match FontFace::read(&font, blob, index as u32) {
                                Some(face) => faces.push(face),
                                None => losses.push(
                                    "text-font-invalid",
                                    format!(
                                        "supplied font #{blob} face {index} has no usable \
                                         units per em"
                                    ),
                                ),
                            },
                            Err(error) => losses.push(
                                "text-font-invalid",
                                format!(
                                    "supplied font #{blob} face {index} could not be read: {error}"
                                ),
                            ),
                        }
                    }
                }
                Err(error) => losses.push(
                    "text-font-invalid",
                    format!("supplied font #{blob} could not be parsed: {error}"),
                ),
            }
        }
        TextEngine {
            blobs: &options.fonts,
            faces,
            #[cfg(feature = "layout")]
            wrap: options.text_wrap,
            #[cfg(feature = "layout")]
            breaks: options.text_breaks,
        }
    }

    /// Selects the face for a run: the requested family's best weight and
    /// italic match, first supplied face for an unqualified run, or a
    /// deterministic first-face fallback with a `text-font-substituted`
    /// loss.
    fn select(&self, text: &TextDraw, losses: &mut LossReport) -> Option<FontFace> {
        let Some(requested) = text
            .face
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return self.faces.first().cloned();
        };
        let wanted_weight = requested_weight(text.weight);
        // CSS font-family is a fallback list: try each family in order and
        // select the best matching face for the first family present.
        for family in requested.split(',') {
            let needle = normalize_family(family);
            if needle.is_empty() {
                continue;
            }
            let mut best: Option<(u8, f32, &FontFace)> = None;
            for face in &self.faces {
                if !face.families.iter().any(|name| name == &needle) {
                    continue;
                }
                let italic_penalty = u8::from(face.italic != text.italic);
                let weight_penalty = (face.weight - wanted_weight).abs();
                let better = match best {
                    None => true,
                    Some((best_italic, best_weight, _)) => {
                        italic_penalty < best_italic
                            || (italic_penalty == best_italic && weight_penalty < best_weight)
                    }
                };
                if better {
                    best = Some((italic_penalty, weight_penalty, face));
                }
            }
            if let Some((_, _, face)) = best {
                return Some(face.clone());
            }
        }
        let fallback = self.faces.first()?.clone();
        losses.push(
            "text-font-substituted",
            format!(
                "font family {requested:?} is not among the supplied fonts; using {}",
                fallback.label
            ),
        );
        Some(fallback)
    }

    /// Lays out a text run into its anchor-local filled path and placement
    /// transform. Returns `None` when the run cannot be laid out (a loss is
    /// recorded) or has no visible geometry.
    pub(super) fn layout(&self, text: &TextDraw, losses: &mut LossReport) -> Option<TextLayout> {
        if self.faces.is_empty() {
            losses.push(
                "text",
                format!(
                    "text run {:?} is not rasterized (no fonts supplied in RasterOptions)",
                    text.content
                ),
            );
            return None;
        }
        if !text.x.is_finite()
            || !text.y.is_finite()
            || !text.font_height.is_finite()
            || text.font_height <= 0.0
        {
            losses.push(
                "text",
                format!(
                    "text run {:?} has a non-finite or non-positive placement",
                    text.content
                ),
            );
            return None;
        }
        let face = self.select(text, losses)?;
        let data = self.blobs[face.blob].as_slice();
        let Some(font) = FontRef::from_index(data, face.face_index).ok() else {
            losses.push(
                "text-font-invalid",
                format!("font {} could not be loaded for layout", face.label),
            );
            return None;
        };
        let metrics = font.metrics(Size::unscaled(), LocationRef::default());
        let units_per_em = metrics.units_per_em;
        if units_per_em == 0 {
            losses.push(
                "text-font-invalid",
                format!("font {} has no units per em", face.label),
            );
            return None;
        }
        let Some(shaper) = rustybuzz::Face::from_slice(data, face.face_index) else {
            losses.push(
                "text-font-invalid",
                format!("font {} could not be loaded for shaping", face.label),
            );
            return None;
        };
        let scale = text.font_height / f64::from(units_per_em);
        #[cfg(feature = "layout")]
        {
            self.layout_laid_out(
                text,
                &font,
                &shaper,
                scale,
                f64::from(units_per_em),
                &face,
                losses,
            )
        }
        #[cfg(not(feature = "layout"))]
        {
            self.layout_single_ltr(
                text,
                &font,
                &shaper,
                scale,
                f64::from(units_per_em),
                &face,
                losses,
            )
        }
    }

    /// The single-line, left-to-right layout (without the `layout` feature):
    /// only horizontal left-to-right runs are laid out; any other resolved
    /// direction is reported as `text-layout-unsupported`.
    #[cfg(not(feature = "layout"))]
    #[allow(clippy::too_many_arguments)]
    fn layout_single_ltr(
        &self,
        text: &TextDraw,
        font: &FontRef<'_>,
        shaper: &rustybuzz::Face<'_>,
        scale: f64,
        units_per_em: f64,
        face: &FontFace,
        losses: &mut LossReport,
    ) -> Option<TextLayout> {
        let (direction, glyphs, advance) = shape_slice(shaper, &text.content, None);
        match direction {
            rustybuzz::Direction::LeftToRight | rustybuzz::Direction::Invalid => {}
            direction => {
                losses.push(
                    "text-layout-unsupported",
                    format!(
                        "text run {:?} shapes as {direction:?}; only left-to-right horizontal \
                         runs are rasterized",
                        text.content
                    ),
                );
                return None;
            }
        }
        let total_advance = advance * scale;
        let anchor_dx = match text.anchor {
            TextAnchor::Start => 0.0,
            TextAnchor::Middle => -total_advance / 2.0,
            TextAnchor::End => -total_advance,
        };
        let pieces = [PlacedPiece {
            glyphs,
            text: text.content.clone(),
            x: anchor_dx,
            baseline: 0.0,
        }];
        let decorations = [DecorationSpan {
            x: anchor_dx,
            advance: total_advance,
            baseline: 0.0,
        }];
        finish_layout(
            font,
            scale,
            units_per_em,
            &pieces,
            &decorations,
            text,
            &face.label,
            losses,
        )
    }

    /// The laid-out path (with the `layout` feature): bidirectional visual
    /// runs, mandatory line breaks, and optional soft wrapping to
    /// [`RasterOptions::text_wrap`](super::RasterOptions::text_wrap).
    #[cfg(feature = "layout")]
    #[allow(clippy::too_many_arguments)]
    fn layout_laid_out(
        &self,
        text: &TextDraw,
        font: &FontRef<'_>,
        shaper: &rustybuzz::Face<'_>,
        scale: f64,
        units_per_em: f64,
        face: &FontFace,
        losses: &mut LossReport,
    ) -> Option<TextLayout> {
        let mut pieces: Vec<PlacedPiece> = Vec::new();
        let mut decorations: Vec<DecorationSpan> = Vec::new();
        match self.wrap {
            Some(width) => {
                if !width.is_finite() || width <= 0.0 {
                    losses.push(
                        "text",
                        format!(
                            "text run {:?} has a non-finite or non-positive text wrap width \
                             {width}",
                            text.content
                        ),
                    );
                    return None;
                }
                self.wrap_lines(
                    text,
                    width,
                    shaper,
                    scale,
                    &mut pieces,
                    &mut decorations,
                    losses,
                )?;
            }
            None => {
                self.break_lines(text, shaper, scale, &mut pieces, &mut decorations, losses)?;
            }
        }
        finish_layout(
            font,
            scale,
            units_per_em,
            &pieces,
            &decorations,
            text,
            &face.label,
            losses,
        )
    }

    /// Lays out a run on one line per mandatory break (UAX #14), with UAX #9
    /// bidirectional ordering: the content is split at mandatory breaks, each
    /// line's visual runs are shaped in their own direction and placed left to
    /// right.
    #[cfg(feature = "layout")]
    #[allow(clippy::too_many_arguments)]
    fn break_lines(
        &self,
        text: &TextDraw,
        shaper: &rustybuzz::Face<'_>,
        scale: f64,
        pieces: &mut Vec<PlacedPiece>,
        decorations: &mut Vec<DecorationSpan>,
        losses: &mut LossReport,
    ) -> Option<()> {
        let content = text.content.as_str();
        let line_advance = text.font_height * crate::layout::paragraph::DEFAULT_LEADING;
        let ranges = mandatory_line_ranges(content, &self.breaks);
        for (line_index, range) in ranges.iter().enumerate() {
            let slice = &content[range.clone()];
            let para =
                crate::layout::bidi::Paragraph::new(slice, crate::layout::bidi::Direction::Auto);
            let visual = para.visual_runs(0..slice.len());
            let mut shaped_runs: Vec<(String, ShapedGlyphs, f64)> = Vec::new();
            let mut advance = 0.0_f64;
            for run in &visual {
                let run_text = &slice[run.range.clone()];
                if run_text.is_empty() {
                    continue;
                }
                let direction = if run.is_rtl() {
                    rustybuzz::Direction::RightToLeft
                } else {
                    rustybuzz::Direction::LeftToRight
                };
                let (resolved, glyphs, run_advance) =
                    shape_slice(shaper, run_text, Some(direction));
                if !is_horizontal(resolved) {
                    losses.push(
                        "text-layout-unsupported",
                        format!(
                            "text run {:?} shapes as {resolved:?}; only horizontal runs are \
                             rasterized",
                            text.content
                        ),
                    );
                    return None;
                }
                advance += run_advance * scale;
                shaped_runs.push((run_text.to_string(), glyphs, run_advance));
            }
            let anchor_dx = anchor_shift(text.anchor, advance, para.level() % 2 == 1);
            let baseline = line_index as f64 * line_advance;
            let mut x = anchor_dx;
            for (run_text, glyphs, run_advance) in shaped_runs {
                pieces.push(PlacedPiece {
                    glyphs,
                    text: run_text,
                    x,
                    baseline,
                });
                x += run_advance * scale;
            }
            if advance > 0.0 {
                decorations.push(DecorationSpan {
                    x: anchor_dx,
                    advance,
                    baseline,
                });
            }
        }
        Some(())
    }

    /// Soft-wraps a run to `width` through the layout module's multi-run
    /// paragraph layout (UAX #14 and kinsoku breaks, bidi reordering, line
    /// alignment to the anchor), shapes each positioned run, and places it.
    #[cfg(feature = "layout")]
    #[allow(clippy::too_many_arguments)]
    fn wrap_lines(
        &self,
        text: &TextDraw,
        width: f64,
        shaper: &rustybuzz::Face<'_>,
        scale: f64,
        pieces: &mut Vec<PlacedPiece>,
        decorations: &mut Vec<DecorationSpan>,
        losses: &mut LossReport,
    ) -> Option<()> {
        use crate::layout::paragraph::{self, LineAlign, ParagraphStyle, Run};
        let run = Run::from_draw(text);
        let mut style = ParagraphStyle::new(width);
        style.breaks = self.breaks;
        style.align = match text.anchor {
            TextAnchor::Start => LineAlign::Start,
            TextAnchor::Middle => LineAlign::Middle,
            TextAnchor::End => LineAlign::End,
        };
        let mut measure = |_run: &Run, slice: &str| -> f64 {
            let (_, _, advance) = shape_slice(shaper, slice, None);
            advance * scale
        };
        let lines = paragraph::layout(std::slice::from_ref(&run), &style, &mut measure);
        let first_baseline = lines.first().map_or(0.0, |line| line.baseline);
        for line in &lines {
            let baseline = line.baseline - first_baseline;
            let rtl_paragraph = line.level % 2 == 1;
            let local_origin = match text.anchor {
                TextAnchor::Start => {
                    if rtl_paragraph {
                        -width
                    } else {
                        0.0
                    }
                }
                TextAnchor::Middle => -width / 2.0,
                TextAnchor::End => {
                    if rtl_paragraph {
                        0.0
                    } else {
                        -width
                    }
                }
            };
            let mut first_x: Option<f64> = None;
            for positioned in &line.runs {
                let direction = if positioned.is_rtl() {
                    rustybuzz::Direction::RightToLeft
                } else {
                    rustybuzz::Direction::LeftToRight
                };
                let (resolved, glyphs, _advance) =
                    shape_slice(shaper, &positioned.text, Some(direction));
                if !is_horizontal(resolved) {
                    losses.push(
                        "text-layout-unsupported",
                        format!(
                            "text run {:?} shapes as {resolved:?}; only horizontal runs are \
                             rasterized",
                            text.content
                        ),
                    );
                    return None;
                }
                let x = local_origin + positioned.x;
                first_x.get_or_insert(x);
                pieces.push(PlacedPiece {
                    glyphs,
                    text: positioned.text.clone(),
                    x,
                    baseline,
                });
            }
            if let Some(first) = first_x {
                decorations.push(DecorationSpan {
                    x: first,
                    advance: line.width,
                    baseline,
                });
            }
        }
        Some(())
    }
}

/// The weight a run asks for: the omitted zero weight is the normal weight.
fn requested_weight(weight: i64) -> f32 {
    if weight == 0 {
        NORMAL_WEIGHT
    } else {
        weight.clamp(1, 1000) as f32
    }
}

/// Computes a decoration's top edge (in the y-down anchor-local frame) and
/// thickness from the font's y-up metric, falling back to the documented
/// fractions of the em when the metric is absent or unusable.
fn decoration_vertical(
    decoration: Option<Decoration>,
    scale: f64,
    units_per_em: f64,
    fallback_offset_em: f64,
    fallback_thickness_em: f64,
) -> (f64, f64) {
    let (offset_units, thickness_units) = match decoration {
        Some(decoration)
            if decoration.offset.is_finite()
                && decoration.thickness.is_finite()
                && decoration.thickness > 0.0 =>
        {
            (
                f64::from(decoration.offset),
                f64::from(decoration.thickness),
            )
        }
        _ => (
            fallback_offset_em * units_per_em,
            fallback_thickness_em * units_per_em,
        ),
    };
    (-offset_units * scale, thickness_units * scale)
}

/// Appends a decoration rectangle spanning `advance` from `anchor_dx`.
fn push_decoration(
    builder: &mut PathBuilder,
    anchor_dx: f64,
    advance: f64,
    top: f64,
    thickness: f64,
) {
    if !(anchor_dx.is_finite() && advance.is_finite() && top.is_finite() && thickness.is_finite())
        || advance <= 0.0
        || thickness <= 0.0
    {
        return;
    }
    let bottom = top + thickness;
    let Some(rect) = Rect::from_ltrb(
        anchor_dx as f32,
        top as f32,
        (anchor_dx + advance) as f32,
        bottom as f32,
    ) else {
        return;
    };
    builder.push_rect(rect);
}

/// Maps glyph outline coordinates (font design units, y-up, origin at the
/// glyph's pen position) into the anchor-local y-down frame, applying the
/// pen advance, the glyph positioning offset, and the em scale.
struct GlyphPen<'a> {
    builder: &'a mut PathBuilder,
    dx: f64,
    dy: f64,
    scale: f64,
}

impl GlyphPen<'_> {
    fn point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let x = f64::from(x);
        let y = f64::from(y);
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        let u = (self.dx + x * self.scale) as f32;
        let v = (self.dy - y * self.scale) as f32;
        if u.is_finite() && v.is_finite() {
            Some((u, v))
        } else {
            None
        }
    }
}

impl OutlinePen for GlyphPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        if let Some((u, v)) = self.point(x, y) {
            self.builder.move_to(u, v);
        }
    }

    fn line_to(&mut self, x: f32, y: f32) {
        if let Some((u, v)) = self.point(x, y) {
            self.builder.line_to(u, v);
        }
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        if let (Some((cu, cv)), Some((u, v))) = (self.point(cx0, cy0), self.point(x, y)) {
            self.builder.quad_to(cu, cv, u, v);
        }
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        if let (Some((c0u, c0v)), Some((c1u, c1v)), Some((u, v))) =
            (self.point(cx0, cy0), self.point(cx1, cy1), self.point(x, y))
        {
            self.builder.cubic_to(c0u, c0v, c1u, c1v, u, v);
        }
    }

    fn close(&mut self) {
        self.builder.close();
    }
}
