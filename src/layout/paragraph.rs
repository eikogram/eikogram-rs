//! Multi-run paragraph layout: styled runs in, positioned runs on lines out.
//!
//! [`layout`] joins the editable runs of a paragraph, resolves bidirectional
//! levels with [`super::bidi`], finds break opportunities with
//! [`super::segment`], chooses line breaks with [`super::linebreak`], and
//! returns lines of [`PositionedRun`]s in visual (left-to-right) order with
//! widths and positions.
//!
//! The API is font-independent: the caller measures text through the `measure`
//! closure (the raster lane shapes with rustybuzz). Widths and positions are
//! in the caller's output units, the same units as [`Run::font_height`].
//!
//! ```
//! use eikogram::layout::paragraph::{layout, ParagraphStyle, Run};
//!
//! // Measure on a monospaced model: every character is half the font height.
//! let runs = [Run::new("hello world").with_font_height(10.0)];
//! let style = ParagraphStyle::new(40.0);
//! let lines = layout(&runs, &style, &mut |run, text| {
//!     text.chars().count() as f64 * run.font_height * 0.5
//! });
//! assert_eq!(lines.len(), 2);
//! assert_eq!(lines[0].runs[0].text, "hello");
//! assert_eq!(lines[1].runs[0].text, "world");
//! ```
//!
//! Adapted from Photocraft's `craft-text` (MIT OR Apache-2.0); see the
//! repository `NOTICE`.

use std::ops::Range;

use crate::{BaselineMode, Color, TextAnchor, TextDraw};

use super::bidi::{self, Direction};
use super::linebreak::{self, Item, Params, Rag};
use super::segment::{self, Options};
use unicode_segmentation::UnicodeSegmentation;

/// Baseline offset from the top of a line, as a fraction of the line's font
/// height (the model's raised-baseline fraction).
pub const BASELINE_FRACTION: f64 = 0.9;

/// Default line advance, as a multiple of the line's tallest font height.
pub const DEFAULT_LEADING: f64 = 1.2;

/// A styled run of paragraph text, in logical order.
///
/// The style fields mirror the text run vocabulary of [`TextDraw`] (everything
/// except placement: position, anchor, baseline, rotation and the native and
/// device facts).
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// The run's text.
    pub text: String,
    /// Font family identity (see [`TextDraw::face`]).
    pub face: Option<String>,
    /// Font height in output units (see [`TextDraw::font_height`]).
    pub font_height: f64,
    /// Run colour.
    pub color: Color,
    /// Italic/oblique selection.
    pub italic: bool,
    /// Underline decoration.
    pub underline: bool,
    /// Strikeout decoration.
    pub strikeout: bool,
    /// Font weight (zero is the normal weight, as in [`TextDraw::weight`]).
    pub weight: i64,
}

impl Run {
    /// A run of `text` with no family identity, font height 12, black, normal
    /// weight, upright and no decorations.
    pub fn new(text: impl Into<String>) -> Self {
        Run {
            text: text.into(),
            face: None,
            font_height: 12.0,
            color: Color::black(),
            italic: false,
            underline: false,
            strikeout: false,
            weight: 0,
        }
    }

    /// The style of `draw`'s text run, with its content.
    pub fn from_draw(draw: &TextDraw) -> Self {
        Run {
            text: draw.content.clone(),
            face: draw.face.clone(),
            font_height: draw.font_height,
            color: draw.color,
            italic: draw.italic,
            underline: draw.underline,
            strikeout: draw.strikeout,
            weight: draw.weight,
        }
    }

    /// Sets the font family identity.
    #[must_use]
    pub fn with_face(mut self, face: impl Into<String>) -> Self {
        self.face = Some(face.into());
        self
    }

    /// Sets the font height in output units.
    #[must_use]
    pub fn with_font_height(mut self, font_height: f64) -> Self {
        self.font_height = font_height;
        self
    }

    /// Sets the font weight.
    #[must_use]
    pub fn with_weight(mut self, weight: i64) -> Self {
        self.weight = weight;
        self
    }

    /// Sets whether the run is italic/oblique.
    #[must_use]
    pub fn with_italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    /// Sets the run colour.
    #[must_use]
    pub fn with_color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// A [`TextDraw`] of this run's style carrying `content`, with its
    /// baseline at `y`, starting at `x`, unrotated.
    pub fn draw(&self, content: impl Into<String>, x: f64, y: f64) -> TextDraw {
        TextDraw {
            x,
            y,
            font_height: self.font_height,
            face: self.face.clone(),
            color: self.color,
            rotation: None,
            italic: self.italic,
            underline: self.underline,
            strikeout: self.strikeout,
            weight: self.weight,
            anchor: TextAnchor::Start,
            baseline: BaselineMode::AtY,
            content: content.into(),
            native: None,
            font_continuation: false,
            device_run: None,
        }
    }
}

/// How a line is aligned within the paragraph's measure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineAlign {
    /// Aligned to the line's start edge: left in a left-to-right paragraph,
    /// right in a right-to-left one.
    #[default]
    Start,
    /// Centred in the measure.
    Middle,
    /// Aligned to the line's end edge: right in a left-to-right paragraph,
    /// left in a right-to-left one.
    End,
}

/// How a paragraph is laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct ParagraphStyle {
    /// Base direction: [`Direction::Auto`] takes each paragraph's direction
    /// from its first strong character.
    pub direction: Direction,
    /// The measure (line width) in output units.
    pub width: f64,
    /// Line-break options: kinsoku and the Korean word setting.
    pub breaks: Options,
    /// The line breaker's parameters. `rag: None` justifies lines through
    /// their word spaces (tier-0 glue stretch and shrink); the default is
    /// ragged.
    pub params: Params,
    /// Knuth–Plass tolerances tried in order; the last pass accepts overfull
    /// lines. An empty list breaks greedily.
    pub tolerances: Vec<f64>,
    /// Line alignment within the measure.
    pub align: LineAlign,
    /// Line advance as a multiple of the line's tallest font height.
    pub leading: f64,
}

impl ParagraphStyle {
    /// A ragged paragraph style with the given measure, automatic direction,
    /// default line-break options, start alignment and [`DEFAULT_LEADING`].
    pub fn new(width: f64) -> Self {
        ParagraphStyle {
            direction: Direction::Auto,
            width,
            breaks: Options::default(),
            params: Params {
                rag: Some(Rag::default()),
                ..Params::default()
            },
            tolerances: vec![2.5, 12.0, f64::INFINITY],
            align: LineAlign::Start,
            leading: DEFAULT_LEADING,
        }
    }
}

/// A positioned piece of laid-out text: a slice of one input run, on one line,
/// in visual (left-to-right) order among the line's runs.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionedRun {
    /// Index of the source run in the paragraph's input runs.
    pub run: usize,
    /// Byte range of the displayed slice within the source run's text.
    pub range: Range<usize>,
    /// The displayed slice, in logical order (the source run's text of
    /// `range`).
    pub text: String,
    /// Left edge relative to the line box origin (output units).
    pub x: f64,
    /// The shaped advance of `text` (output units).
    pub width: f64,
    /// Embedding level: even displays left to right, odd right to left (the
    /// characters of `text` appear from its end to its start).
    pub level: u8,
}

impl PositionedRun {
    /// Does the run display right to left (its characters from the end of
    /// `text` to its start)?
    pub fn is_rtl(&self) -> bool {
        self.level % 2 == 1
    }
}

/// One laid-out line of a paragraph.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidOutLine {
    /// Top of the line box, relative to the paragraph origin (output units).
    pub top: f64,
    /// Baseline, relative to the paragraph origin: `top` plus
    /// [`BASELINE_FRACTION`] times the line's tallest font height.
    pub baseline: f64,
    /// Line advance (the line box height): the tallest font height times the
    /// style's leading. The next line's `top` is this line's `top` plus
    /// `height`.
    pub height: f64,
    /// Width of the line's content (the sum of its runs' advances).
    pub width: f64,
    /// The line's measure: the style's `width` when finite, else the content
    /// width.
    pub measure: f64,
    /// The paragraph embedding level of the line: even is left to right, odd
    /// right to left.
    pub level: u8,
    /// The runs on the line, left to right as displayed.
    pub runs: Vec<PositionedRun>,
    /// The line ended at a forced break (or the end of the text).
    pub forced: bool,
    /// The line ended at a flagged break.
    pub flagged: bool,
    /// Adjustment ratio as rated by the breaker.
    pub ratio: f64,
}

/// A measured slice of one run within the paragraph text.
#[derive(Clone)]
struct Fragment {
    run: usize,
    range: Range<usize>,
    /// Width after justification adjustment.
    width: f64,
    /// Measured width before adjustment.
    base: f64,
}

/// A box or glue piece of the paragraph, as the line breaker sees it.
struct Piece {
    glue: bool,
    fragments: Vec<Fragment>,
    width: f64,
    stretch: f64,
    shrink: f64,
}

/// A displayed piece before positions are assigned.
struct Emitted {
    run: usize,
    range: Range<usize>,
    text: String,
    width: f64,
    level: u8,
}

/// Whether `c` is a line separator removed at a mandatory break (UAX #14
/// paragraph/line separators).
fn is_line_break_char(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{0085}' | '\u{000B}' | '\u{000C}' | '\u{2028}' | '\u{2029}'
    )
}

/// Whether `c` is trimmed from the end of a line.
fn is_trim_whitespace(c: char) -> bool {
    c.is_whitespace() && !is_line_break_char(c)
}

/// The run containing byte `byte` of the paragraph text.
fn run_at(spans: &[Range<usize>], byte: usize) -> usize {
    let index = spans.partition_point(|r| r.end <= byte);
    index.min(spans.len().saturating_sub(1))
}

/// Measured fragments of `text[range]`, split at run boundaries and at
/// changes of the embedding level's parity (the shaping direction).
fn fragments_for(
    runs: &[Run],
    spans: &[Range<usize>],
    text: &str,
    para: &bidi::Paragraph<'_>,
    range: Range<usize>,
    measure: &mut dyn FnMut(&Run, &str) -> f64,
) -> Vec<Fragment> {
    let mut out = Vec::new();
    let mut start = range.start;
    while start < range.end {
        let run = run_at(spans, start);
        let parity = para.level_at(start) % 2;
        let mut end = start;
        for (offset, c) in text[start..range.end].char_indices() {
            let at = start + offset;
            if at > start && (run_at(spans, at) != run || para.level_at(at) % 2 != parity) {
                break;
            }
            end = at + c.len_utf8();
        }
        let width = measure(&runs[run], &text[start..end]);
        out.push(Fragment {
            run,
            range: start..end,
            width,
            base: width,
        });
        start = end;
    }
    out
}

/// Lays out a paragraph of styled runs to the given measure.
///
/// The runs' texts are joined in logical order into one paragraph; hard line
/// breaks (newlines and the other UAX #14 mandatory breaks) end lines at any
/// measure. `measure(&run, text)` returns the advance of `text` in the run's
/// style, in output units. Empty text lays out no lines.
///
/// Returns one [`LaidOutLine`] per line, in top-to-bottom order. Each line's
/// runs are in visual left-to-right order with `x` positions relative to the
/// line box's left edge, aligned within the measure by
/// [`ParagraphStyle::align`]. The paragraph origin is the top-left of the
/// first line box; `top` and `baseline` are relative to it.
pub fn layout(
    runs: &[Run],
    style: &ParagraphStyle,
    measure: &mut dyn FnMut(&Run, &str) -> f64,
) -> Vec<LaidOutLine> {
    let mut text = String::new();
    let mut spans: Vec<Range<usize>> = Vec::with_capacity(runs.len());
    for run in runs {
        let start = text.len();
        text.push_str(&run.text);
        spans.push(start..text.len());
    }
    if text.is_empty() {
        return Vec::new();
    }
    let para = bidi::Paragraph::new(&text, style.direction);
    let breaks = segment::line_breaks(&text, &style.breaks);
    let finite_width = style.width.is_finite();
    let clamp_width = if style.width.is_nan() {
        0.0
    } else {
        style.width.max(0.0)
    };

    // Build the line breaker's items, one piece per box or glue item.
    let mut items: Vec<Item> = Vec::new();
    let mut pieces: Vec<Option<Piece>> = Vec::new();
    let mut seg_start = 0usize;
    for brk in &breaks {
        let offset = brk.offset.min(text.len());
        let mut display_end = offset;
        if brk.mandatory {
            while display_end > seg_start {
                match text[..display_end].chars().next_back() {
                    Some(c) if is_line_break_char(c) => display_end -= c.len_utf8(),
                    _ => break,
                }
            }
        }
        let display = &text[seg_start..display_end];
        let content_end = seg_start + display.trim_end_matches(is_trim_whitespace).len();

        if content_end > seg_start {
            let range = seg_start..content_end;
            let fragments = fragments_for(runs, &spans, &text, &para, range.clone(), measure);
            let width: f64 = fragments.iter().map(|f| f.width).sum();
            let graphemes = text[range.clone()].grapheme_indices(true).count();
            if finite_width && width > clamp_width && graphemes > 1 {
                // An overlong piece breaks between extended grapheme clusters.
                let mut first = true;
                for (offset_in, grapheme) in text[range.clone()].grapheme_indices(true) {
                    if !first {
                        items.push(Item::emergency());
                        pieces.push(None);
                    }
                    first = false;
                    let g_range = seg_start + offset_in..seg_start + offset_in + grapheme.len();
                    let g_fragments = fragments_for(runs, &spans, &text, &para, g_range, measure);
                    let g_width: f64 = g_fragments.iter().map(|f| f.width).sum();
                    items.push(Item::boxed(g_width));
                    pieces.push(Some(Piece {
                        glue: false,
                        fragments: g_fragments,
                        width: g_width,
                        stretch: 0.0,
                        shrink: 0.0,
                    }));
                }
            } else {
                items.push(Item::boxed(width));
                pieces.push(Some(Piece {
                    glue: false,
                    fragments,
                    width,
                    stretch: 0.0,
                    shrink: 0.0,
                }));
            }
        }

        if !brk.mandatory && display_end > content_end {
            // Trailing spaces become elastic glue; the break is taken at the
            // glue item itself.
            let range = content_end..display_end;
            let fragments = fragments_for(runs, &spans, &text, &para, range, measure);
            let width: f64 = fragments.iter().map(|f| f.width).sum();
            let stretch = width / 2.0;
            let shrink = width / 5.0;
            items.push(Item::glue(width, stretch, shrink));
            pieces.push(Some(Piece {
                glue: true,
                fragments,
                width,
                stretch,
                shrink,
            }));
        } else if !brk.mandatory && content_end > seg_start {
            // A break opportunity with no trailing space (CJK and other
            // scripts): a zero-width penalty.
            items.push(Item::penalty(0.0, 0.0, false));
            pieces.push(None);
        }

        if brk.mandatory {
            items.push(Item::fill());
            pieces.push(None);
            items.push(Item::forced());
            pieces.push(None);
        }
        seg_start = offset;
    }

    let width_fn = |_line: usize| style.width;
    let result = linebreak::break_paragraph(&items, &width_fn, &style.params, &style.tolerances);
    let leading = if style.leading.is_finite() && style.leading > 0.0 {
        style.leading
    } else {
        DEFAULT_LEADING
    };
    let fallback_height = runs
        .first()
        .map(|run| run.font_height)
        .filter(|h| h.is_finite() && *h > 0.0)
        .unwrap_or(0.0);

    let mut out = Vec::with_capacity(result.lines.len());
    let mut top = 0.0;
    for line in &result.lines {
        let line_start = line.start.min(items.len());
        let line_end = line.end.min(items.len());
        let tier = if line.tiers[0].is_finite() {
            line.tiers[0]
        } else {
            0.0
        };

        // The fragments of this line's items in logical order, with
        // justification applied to glue: tier-0 stretch and shrink plus, when
        // word spaces are exhausted, any slack the breaker rated as excess.
        let mut total_stretch = 0.0;
        let mut total_shrink = 0.0;
        for piece in pieces[line_start..line_end].iter().flatten() {
            if piece.glue {
                total_stretch += piece.stretch;
                total_shrink += piece.shrink;
            }
        }
        let slack = if tier > 0.0 && total_stretch > 0.0 {
            tier * total_stretch
                + if line.excess.is_finite() {
                    line.excess.max(0.0)
                } else {
                    0.0
                }
        } else {
            0.0
        };
        let mut fragments: Vec<Fragment> = Vec::new();
        for piece in pieces[line_start..line_end].iter().flatten() {
            let extra = if piece.glue && piece.width > 0.0 && total_stretch > 0.0 {
                if slack > 0.0 {
                    slack * piece.stretch / total_stretch
                } else if tier < 0.0 && total_shrink > 0.0 {
                    tier * total_shrink * piece.shrink / total_shrink
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let factor = if piece.width > 0.0 {
                1.0 + extra / piece.width
            } else {
                1.0
            };
            for fragment in &piece.fragments {
                fragments.push(Fragment {
                    run: fragment.run,
                    range: fragment.range.clone(),
                    width: fragment.width * factor,
                    base: fragment.base,
                });
            }
        }
        // Drop trailing whitespace (a space that ended up at the line end).
        while let Some(last) = fragments.last() {
            if text[last.range.clone()].chars().all(is_trim_whitespace) {
                fragments.pop();
            } else {
                break;
            }
        }

        // Reorder the line into visual runs (rules L1 and L2) and split each
        // visual run into the line's fragments, laid left to right.
        let mut emitted: Vec<Emitted> = Vec::new();
        if let (Some(first), Some(last)) = (fragments.first(), fragments.last()) {
            let visual = para.visual_runs(first.range.start..last.range.end);
            for run in visual {
                let rtl = run.is_rtl();
                let mut overlaps: Vec<(usize, usize, usize, f64)> = Vec::new();
                for fragment in &fragments {
                    if fragment.range.start >= run.range.end
                        || fragment.range.end <= run.range.start
                    {
                        continue;
                    }
                    let start = fragment.range.start.max(run.range.start);
                    let end = fragment.range.end.min(run.range.end);
                    let width = if start == fragment.range.start && end == fragment.range.end {
                        fragment.width
                    } else {
                        let scale = if fragment.base > 0.0 {
                            fragment.width / fragment.base
                        } else {
                            1.0
                        };
                        measure(&runs[fragment.run], &text[start..end]) * scale
                    };
                    overlaps.push((fragment.run, start, end, width));
                }
                // A right-to-left visual run displays its characters from its
                // end to its start: its pieces sit left to right in reverse
                // logical order.
                if rtl {
                    overlaps.reverse();
                }
                for (run_index, start, end, width) in overlaps {
                    if let Some(last) = emitted.last_mut() {
                        if last.run == run_index && last.level == run.level {
                            // Merge contiguous pieces of the same run and level:
                            // a run of text, not a piece per word or space.
                            if !rtl && last.range.end == start {
                                last.range.end = end;
                                last.text = text[last.range.clone()].to_string();
                                last.width += width;
                                continue;
                            }
                            if rtl && end == last.range.start {
                                last.range.start = start;
                                last.text = text[last.range.clone()].to_string();
                                last.width += width;
                                continue;
                            }
                        }
                    }
                    emitted.push(Emitted {
                        run: run_index,
                        range: start..end,
                        text: text[start..end].to_string(),
                        width,
                        level: run.level,
                    });
                }
            }
        }
        // The line's paragraph level (for alignment): that of its first
        // displayed run, or the paragraph's first otherwise.
        let level = emitted
            .first()
            .map(|piece| para.paragraph_level_at(piece.range.start))
            .unwrap_or_else(|| para.level());
        let content_width: f64 = emitted.iter().map(|piece| piece.width).sum();
        let measure_width = if finite_width {
            clamp_width
        } else {
            content_width
        };
        let offset = match style.align {
            LineAlign::Start => {
                if level % 2 == 1 {
                    measure_width - content_width
                } else {
                    0.0
                }
            }
            LineAlign::End => {
                if level % 2 == 1 {
                    0.0
                } else {
                    measure_width - content_width
                }
            }
            LineAlign::Middle => (measure_width - content_width) / 2.0,
        };
        let mut x = offset;
        let mut positioned = Vec::with_capacity(emitted.len());
        for piece in emitted {
            let run_start = spans[piece.run].start;
            positioned.push(PositionedRun {
                run: piece.run,
                range: piece.range.start - run_start..piece.range.end - run_start,
                text: piece.text,
                x,
                width: piece.width,
                level: piece.level,
            });
            x += piece.width;
        }

        // Vertical metrics: the tallest displayed run sets the line height.
        let displayed_height = positioned
            .iter()
            .map(|piece| runs[piece.run].font_height)
            .filter(|h| h.is_finite() && *h > 0.0)
            .fold(0.0_f64, f64::max);
        let font_height = if displayed_height > 0.0 {
            displayed_height
        } else {
            fallback_height
        };
        let height = font_height * leading;
        let baseline = top + BASELINE_FRACTION * font_height;
        out.push(LaidOutLine {
            top,
            baseline,
            height,
            width: content_width,
            measure: measure_width,
            level,
            runs: positioned,
            forced: line.forced,
            flagged: line.flagged,
            ratio: line.ratio,
        });
        top += height;
    }
    out
}
