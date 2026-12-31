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
//!   height is non-finite or non-positive.
//! * `text-font-invalid` — a supplied font blob (or a face inside it) could
//!   not be parsed, or the selected face has no usable framing data.
//! * `text-font-substituted` — the requested family is not among the
//!   supplied fonts; the first usable face was used instead.
//! * `text-missing-glyph` — the selected font has no glyph for a character
//!   in the run (the `.notdef` glyph is not drawn).
//! * `text-layout-unsupported` — shaping resolved to a non-left-to-right or
//!   vertical flow, which this rasterizer does not lay out.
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
    name.trim().to_lowercase()
}

/// The supplied font set, parsed for face selection.
pub(super) struct TextEngine<'a> {
    blobs: &'a [Vec<u8>],
    faces: Vec<FontFace>,
}

/// A laid-out text run: the filled path in anchor-local coordinates
/// (baseline along +x from the anchor, y downward, unrotated) and the
/// transform that rotates it about the anchor point and places it at the
/// resolved output position.
pub(super) struct TextLayout {
    pub(super) path: Path,
    pub(super) transform: Transform,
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
        let needle = normalize_family(requested);
        let wanted_weight = requested_weight(text.weight);
        let mut best: Option<(u8, f32, &FontFace)> = None;
        for face in &self.faces {
            if !face.families.iter().any(|family| family == &needle) {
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

        // Shape the whole run with HarfBuzz's algorithm. Only horizontal,
        // left-to-right runs are laid out; a right-to-left or vertical
        // resolution is reported rather than mirrored silently.
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(&text.content);
        buffer.guess_segment_properties();
        match buffer.direction() {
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
        let glyphs = rustybuzz::shape(&shaper, &[], buffer);

        let positions = glyphs.glyph_positions();
        let total_advance = positions
            .iter()
            .map(|position| f64::from(position.x_advance))
            .sum::<f64>()
            * scale;
        let anchor_dx = match text.anchor {
            TextAnchor::Start => 0.0,
            TextAnchor::Middle => -total_advance / 2.0,
            TextAnchor::End => -total_advance,
        };

        let outlines = font.outline_glyphs();
        let mut builder = PathBuilder::new();
        let mut pen_font_units = 0.0_f64;
        let mut missing_cluster = None;
        let mut outline_loss = false;
        for (info, position) in glyphs.glyph_infos().iter().zip(positions) {
            let glyph_id = info.glyph_id;
            if glyph_id == 0 {
                if missing_cluster != Some(info.cluster) {
                    missing_cluster = Some(info.cluster);
                    let character = text
                        .content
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
                            text.content, face.label
                        ),
                    );
                }
            } else if let Some(outline) = outlines.get(skrifa::GlyphId::new(glyph_id)) {
                let dx = anchor_dx + (pen_font_units + f64::from(position.x_offset)) * scale;
                let dy = -f64::from(position.y_offset) * scale;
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
                                "glyph {glyph_id} in {} has no usable outline: {error}",
                                face.label
                            ),
                        );
                    }
                }
            } else if !outline_loss {
                outline_loss = true;
                losses.push(
                    "text-outline-unavailable",
                    format!(
                        "glyph {glyph_id} in {} has no usable vector outline",
                        face.label
                    ),
                );
            }
            pen_font_units += f64::from(position.x_advance);
        }

        // Underline and strikeout span the run's advance in the same
        // anchor-local frame as the glyphs.
        if text.underline {
            let (top, thickness) = decoration_vertical(
                metrics.underline,
                scale,
                f64::from(units_per_em),
                FALLBACK_UNDERLINE_OFFSET_EM,
                FALLBACK_DECORATION_THICKNESS_EM,
            );
            push_decoration(&mut builder, anchor_dx, total_advance, top, thickness);
        }
        if text.strikeout {
            let (top, thickness) = decoration_vertical(
                metrics.strikeout,
                scale,
                f64::from(units_per_em),
                FALLBACK_STRIKEOUT_OFFSET_EM,
                FALLBACK_DECORATION_THICKNESS_EM,
            );
            push_decoration(&mut builder, anchor_dx, total_advance, top, thickness);
        }

        let path = builder.finish()?;
        let baseline_y = match text.baseline {
            BaselineMode::AtY => text.y,
            BaselineMode::Raised => text.y + text.font_height * RAISED_BASELINE_FRACTION,
        };
        let radians = f64::from(text.rotation.unwrap_or(0)).to_radians();
        let (sin, cos) = radians.sin_cos();
        let transform = Transform::from_row(
            cos as f32,
            sin as f32,
            -sin as f32,
            cos as f32,
            text.x as f32,
            baseline_y as f32,
        );
        Some(TextLayout { path, transform })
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
