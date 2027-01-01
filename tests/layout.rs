//! Text layout tests: the multi-run paragraph API, multilingual wrapping
//! (Latin, CJK kinsoku, Korean, Indic, RTL and mixed bidi), and the line
//! break, bidi and quote vector checks at the public boundary.
#![cfg(feature = "layout")]

use eikogram::layout::bidi::{self, Direction};
use eikogram::layout::linebreak::{Item, Params, Rag};
use eikogram::layout::paragraph::{layout, LaidOutLine, LineAlign, ParagraphStyle, Run};
use eikogram::layout::quotes::{smart_quotes, QuoteStyle};
use eikogram::layout::segment::{self, Kinsoku, Options as SegmentOptions};
use eikogram::Color;

/// A monospaced measurer: every character is half the run's font height wide.
fn mono(run: &Run, text: &str) -> f64 {
    text.chars().count() as f64 * run.font_height * 0.5
}

fn run(text: &str) -> Run {
    Run::new(text).with_font_height(10.0)
}

fn texts(line: &LaidOutLine) -> Vec<&str> {
    line.runs.iter().map(|r| r.text.as_str()).collect()
}

/// The line as displayed, left to right: right-to-left runs reversed.
fn shown(line: &LaidOutLine) -> String {
    line.runs
        .iter()
        .map(|r| {
            if r.is_rtl() {
                r.text.chars().rev().collect::<String>()
            } else {
                r.text.clone()
            }
        })
        .collect()
}

fn layout_one(text: &str, width: f64) -> Vec<LaidOutLine> {
    layout(&[run(text)], &ParagraphStyle::new(width), &mut mono)
}

#[test]
fn wraps_a_single_run_ragged_to_the_measure() {
    // 5 units per character; "hello world" is 55 wide in a 40 measure.
    let lines = layout_one("hello world", 40.0);
    assert_eq!(lines.len(), 2);
    assert_eq!(texts(&lines[0]), ["hello"]);
    assert_eq!(texts(&lines[1]), ["world"]);
    assert_eq!(
        (lines[0].top, lines[0].baseline, lines[0].height),
        (0.0, 9.0, 12.0)
    );
    assert_eq!(lines[0].width, 25.0);
    assert_eq!(lines[0].measure, 40.0);
    assert_eq!(lines[0].level, 0);
    assert!(!lines[0].forced);
    assert_eq!(lines[0].runs[0].x, 0.0);
    // The second line steps down by the first line's advance and ends at the
    // forced break of the paragraph.
    assert_eq!(
        (lines[1].top, lines[1].baseline, lines[1].height),
        (12.0, 21.0, 12.0)
    );
    assert_eq!(lines[1].width, 25.0);
    assert!(lines[1].forced);
    assert_eq!(lines[1].runs[0].x, 0.0);
    assert_eq!(lines[0].runs[0].run, 0);
    assert_eq!(lines[0].runs[0].range, 0..5);
}

#[test]
fn multi_run_spans_keep_their_styles_and_positions() {
    let runs = [
        Run::new("Hello ").with_font_height(10.0),
        Run::new("big").with_font_height(20.0).with_italic(true),
        Run::new(" world").with_font_height(10.0),
    ];
    let style = ParagraphStyle::new(60.0);
    let lines = layout(&runs, &style, &mut mono);
    assert_eq!(lines.len(), 2);
    // "Hello " is 30 wide, "big" is 30 (20-height glyphs at 10 units each):
    // the first line holds both, exactly at the 60 measure.
    assert_eq!(texts(&lines[0]), ["Hello ", "big"]);
    assert_eq!(
        lines[0]
            .runs
            .iter()
            .map(|r| (r.run, r.x, r.width))
            .collect::<Vec<_>>(),
        [(0, 0.0, 30.0), (1, 30.0, 30.0)]
    );
    assert_eq!(lines[0].width, 60.0);
    // The tallest run (20) sets the line box: baseline 18, advance 24.
    assert_eq!(
        (lines[0].top, lines[0].baseline, lines[0].height),
        (0.0, 18.0, 24.0)
    );
    // The second line is the 10-height "world" run, offset to its own range.
    assert_eq!(texts(&lines[1]), ["world"]);
    assert_eq!(lines[1].runs[0].run, 2);
    assert_eq!(lines[1].runs[0].range, 1..6);
    assert_eq!(
        (lines[1].top, lines[1].baseline, lines[1].height),
        (24.0, 33.0, 12.0)
    );
}

#[test]
fn justification_stretches_word_spaces() {
    let mut style = ParagraphStyle::new(35.0);
    style.params = Params {
        rag: None,
        ..Params::default()
    };
    // "aa bb cc dd" is 55 wide naturally: in a 35 measure the first line
    // holds "aa bb" (25) and stretches its single 5-unit space to fill the
    // measure; the last line keeps its natural width.
    let lines = layout(&[run("aa bb cc dd")], &style, &mut mono);
    assert_eq!(lines.len(), 2);
    assert_eq!(texts(&lines[0]), ["aa bb"]);
    assert_eq!(lines[0].width, 35.0);
    assert_eq!(lines[0].runs[0].x, 0.0);
    assert_eq!(lines[0].runs[0].width, 35.0);
    assert!(!lines[0].forced);
    assert_eq!(texts(&lines[1]), ["cc dd"]);
    assert_eq!(lines[1].width, 25.0);
    assert!(lines[1].forced);

    // Ragged paragraphs never stretch spaces.
    let ragged = ParagraphStyle::new(35.0);
    let lines = layout(&[run("aa bb cc dd")], &ragged, &mut mono);
    assert_eq!(texts(&lines[0]), ["aa bb"]);
    assert_eq!(lines[0].width, 25.0);
}

#[test]
fn alignment_places_lines_within_the_measure() {
    let lines_for = |align: LineAlign| {
        let mut style = ParagraphStyle::new(40.0);
        style.align = align;
        layout(&[run("hello")], &style, &mut mono)
    };
    assert_eq!(lines_for(LineAlign::Start)[0].runs[0].x, 0.0);
    assert_eq!(lines_for(LineAlign::Middle)[0].runs[0].x, 7.5);
    assert_eq!(lines_for(LineAlign::End)[0].runs[0].x, 15.0);
}

#[test]
fn cjk_kinsoku_modes_choose_line_starts() {
    // 5 units per CJK character, 10-unit measure (two characters).
    let lines_for = |text: &str, kinsoku: Kinsoku| {
        let mut style = ParagraphStyle::new(10.0);
        style.breaks.kinsoku = kinsoku;
        layout(&[run(text)], &style, &mut mono)
    };
    let texts_of = |lines: Vec<LaidOutLine>| -> Vec<Vec<String>> {
        lines
            .iter()
            .map(|l| l.runs.iter().map(|r| r.text.clone()).collect())
            .collect()
    };

    // Hard kinsoku keeps the small kana ッ off the line start: "あカッ" is
    // "あ" / "カッ". Soft and None let ッ start: "あカ" / "ッ".
    assert_eq!(
        texts_of(lines_for("あカッ", Kinsoku::Hard)),
        [vec!["あ".to_string()], vec!["カッ".to_string()]]
    );
    assert_eq!(
        texts_of(lines_for("あカッ", Kinsoku::Soft)),
        [vec!["あカ".to_string()], vec!["ッ".to_string()]]
    );
    assert_eq!(
        texts_of(lines_for("あカッ", Kinsoku::None)),
        [vec!["あカ".to_string()], vec!["ッ".to_string()]]
    );

    // A full stop never starts a line under Hard or Soft ("あ" / "カ。"), but
    // None lets it ("あカ" / "。").
    assert_eq!(
        texts_of(lines_for("あカ。", Kinsoku::Hard)),
        [vec!["あ".to_string()], vec!["カ。".to_string()]]
    );
    assert_eq!(
        texts_of(lines_for("あカ。", Kinsoku::Soft)),
        [vec!["あ".to_string()], vec!["カ。".to_string()]]
    );
    assert_eq!(
        texts_of(lines_for("あカ。", Kinsoku::None)),
        [vec!["あカ".to_string()], vec!["。".to_string()]]
    );
}

#[test]
fn korean_words_are_set_word_by_word() {
    // "한국어 문장" is 30 wide naturally (5 per character) in a 25 measure.
    let korean_style = |korean_words: bool| {
        let mut style = ParagraphStyle::new(25.0);
        style.breaks = SegmentOptions::for_language(Some("ko"));
        style.breaks.korean_words = korean_words;
        style
    };
    let lines_of = |style: &ParagraphStyle| -> Vec<String> {
        layout(&[run("한국어 문장")], style, &mut mono)
            .iter()
            .map(shown)
            .collect()
    };
    // Word by word: the word stays whole and the break is at the space.
    assert_eq!(lines_of(&korean_style(true)), ["한국어", "문장"]);
    // Off: UAX #14 breaks between syllables, filling the line with "문".
    assert_eq!(lines_of(&korean_style(false)), ["한국어 문", "장"]);
}

#[test]
fn mandatory_breaks_start_new_lines() {
    let lines = layout(&[run("a\nb")], &ParagraphStyle::new(100.0), &mut mono);
    assert_eq!(lines.len(), 2);
    assert_eq!(texts(&lines[0]), ["a"]);
    assert!(lines[0].forced);
    assert_eq!(texts(&lines[1]), ["b"]);
    assert_eq!(
        (
            lines[0].top,
            lines[0].baseline,
            lines[1].top,
            lines[1].baseline
        ),
        (0.0, 9.0, 12.0, 21.0)
    );

    // Two consecutive newlines make an empty middle line that still takes a
    // line advance, with no positioned runs.
    let lines = layout(&[run("a\n\nb")], &ParagraphStyle::new(100.0), &mut mono);
    assert_eq!(lines.len(), 3);
    assert!(lines[1].runs.is_empty());
    assert_eq!(lines[1].width, 0.0);
    assert_eq!(lines[1].top, 12.0);
    assert_eq!(lines[1].height, 12.0);
    assert_eq!(texts(&lines[2]), ["b"]);
    assert_eq!(lines[2].top, 24.0);

    // A trailing newline ends the line: the text end is the same byte
    // offset, so no trailing empty line is added.
    let lines = layout(&[run("a\n")], &ParagraphStyle::new(100.0), &mut mono);
    assert_eq!(lines.len(), 1);
    assert_eq!(texts(&lines[0]), ["a"]);
    assert!(lines[0].forced);
}

#[test]
fn rtl_paragraph_orders_and_aligns_visually() {
    // Arabic: the first strong character makes the paragraph right to left.
    // 4 letters + space + 5 letters = 10 characters, 50 units wide.
    let wide = layout(&[run("سلام عليكم")], &ParagraphStyle::new(100.0), &mut mono);
    assert_eq!(wide.len(), 1);
    let line = &wide[0];
    assert_eq!(line.level, 1);
    assert_eq!(line.width, 50.0);
    // Start in a right-to-left paragraph is the right edge: the line ends at
    // the measure.
    assert_eq!(line.runs.len(), 1);
    assert_eq!(line.runs[0].text, "سلام عليكم");
    assert_eq!(line.runs[0].level, 1);
    assert!(line.runs[0].is_rtl());
    assert_eq!(line.runs[0].width, 50.0);
    assert_eq!(line.runs[0].x, 50.0);
    assert_eq!(shown(line), "مكيلع مالس");

    // A narrow measure breaks at the space; each word is flush right within
    // the 30-unit measure ("سلام" is 20 wide, "عليكم" is 25).
    let wrapped = layout(&[run("سلام عليكم")], &ParagraphStyle::new(30.0), &mut mono);
    assert_eq!(wrapped.len(), 2);
    assert_eq!(texts(&wrapped[0]), ["سلام"]);
    assert_eq!(wrapped[0].width, 20.0);
    assert_eq!(wrapped[0].runs[0].x, 10.0);
    assert_eq!(texts(&wrapped[1]), ["عليكم"]);
    assert_eq!(wrapped[1].width, 25.0);
    assert_eq!(wrapped[1].runs[0].x, 5.0);
    assert!(wrapped[1].forced);
}

#[test]
fn mixed_direction_paragraph_displays_runs_in_visual_order() {
    // The upstream bidi vector: Arabic letters at the paragraph level,
    // digits and Latin at level 2, brackets swapped by reordering.
    let s = "سنة 2024 (Retrait) فقط";
    let lines = layout(&[run(s)], &ParagraphStyle::new(1000.0), &mut mono);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_eq!(line.level, 1);
    // The displayed text as the shaper would draw it (RTL runs reversed,
    // ruled L4 mirroring applied by the shaper).
    assert_eq!(shown(line), "طقف )Retrait( 2024 ةنس");
    // Every character is 5 units wide, and the runs partition the line.
    assert_eq!(line.width, s.chars().count() as f64 * 5.0);
    let mut cursor = line.runs[0].x;
    for positioned in &line.runs {
        assert_eq!(positioned.x, cursor);
        assert!(positioned.width > 0.0);
        cursor += positioned.width;
    }
    assert_eq!(cursor, line.runs[0].x + line.width);
    // Arabic-letter runs are right to left; the Latin and digit runs are even.
    for positioned in &line.runs {
        let has_arabic = positioned
            .text
            .chars()
            .any(|c| ('\u{0621}'..='\u{064A}').contains(&c));
        let has_latin_or_digits = positioned.text.chars().any(|c| c.is_ascii_alphanumeric());
        if has_arabic {
            assert_eq!(positioned.level % 2, 1, "{positioned:?}");
        }
        if has_latin_or_digits {
            assert_eq!(positioned.level % 2, 0, "{positioned:?}");
            assert!(!positioned.is_rtl());
        }
    }
    // Visual order puts the trailing Arabic word "فقط" leftmost and the first
    // word "سنة" rightmost.
    assert!(line.runs.first().unwrap().text.contains("فقط"));
    assert!(line.runs.last().unwrap().text.contains("سنة"));
}

#[test]
fn ltr_paragraph_keeps_rtl_runs_in_place() {
    // Latin-led paragraph (Auto resolves left to right): "abc " level 0,
    // the Hebrew word and the space before the digits at level 1, the digits
    // at level 2; the Latin stays leftmost and the digits move next to it.
    let lines = layout(
        &[run("abc שלום 123")],
        &ParagraphStyle::new(1000.0),
        &mut mono,
    );
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_eq!(line.level, 0);
    assert_eq!(line.runs[0].x, 0.0);
    assert_eq!(line.runs[0].text, "abc ");
    assert_eq!(shown(line), "abc 123 םולש");
    assert_eq!(line.width, 12.0 * 5.0);
    let hebrew = line
        .runs
        .iter()
        .find(|r| r.text.contains('ש'))
        .expect("Hebrew run");
    assert_eq!(hebrew.level % 2, 1);
    assert!(hebrew.is_rtl());
    assert_eq!(hebrew.text, "שלום ");
    let digits = line
        .runs
        .iter()
        .find(|r| r.text.contains('1'))
        .expect("digit run");
    assert_eq!(digits.level, 2);
    assert!(!digits.is_rtl());
}

#[test]
fn multi_run_bidi_paragraph_carries_each_run_style() {
    // A right-to-left sentence made of a Hebrew run, a Latin run (level 2)
    // and another Hebrew run: the visual order reverses the two Hebrew runs
    // around the Latin one.
    let runs = [
        Run::new("שלום ")
            .with_font_height(10.0)
            .with_color(Color::new(255, 0, 0)),
        Run::new("abc").with_font_height(10.0).with_italic(true),
        Run::new(" עולם").with_font_height(10.0),
    ];
    let style = ParagraphStyle::new(1000.0);
    let lines = layout(&runs, &style, &mut mono);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_eq!(line.level, 1);
    // Left to right: the last Hebrew run comes first, the Latin "abc"
    // (level 2) is in the middle, the first Hebrew run comes last; the run
    // indices tell the caller which style to draw.
    let order: Vec<(usize, bool)> = line.runs.iter().map(|r| (r.run, r.is_rtl())).collect();
    assert_eq!(order, [(2, true), (1, false), (0, true)]);
    assert_eq!(shown(line), "םלוע abc םולש");
    assert_eq!(line.runs[1].text, "abc");
    assert_eq!(line.runs[1].level, 2);
}

#[test]
fn emergency_breaks_split_overlong_words_between_clusters() {
    // "abcdefghij" is 50 wide; the 20 measure gives grapheme clusters of 2
    // characters per line.
    let lines = layout_one("abcdefghij", 20.0);
    assert_eq!(
        lines.iter().map(shown).collect::<Vec<_>>(),
        ["abcd", "efgh", "ij"]
    );
    for line in &lines {
        assert!(line.width <= 20.0);
    }
    // A ZWJ emoji sequence is never split by an emergency break.
    let family = "ab👩‍👩‍👧‍👦cd";
    let lines = layout_one(family, 10.0);
    for line in &lines {
        for positioned in &line.runs {
            assert!(!positioned.text.ends_with('\u{200D}'));
            assert!(!positioned.text.starts_with('\u{200D}'));
        }
    }
    // Every displayed slice lies on grapheme boundaries of the source run.
    let mut from = 0;
    for line in &lines {
        for positioned in &line.runs {
            assert_eq!(positioned.range.start, from);
            assert!(family.is_char_boundary(positioned.range.end));
            from = positioned.range.end;
        }
    }
    assert_eq!(from, family.len());
}

#[test]
fn indic_paragraph_breaks_between_aksharas() {
    // Devanagari "नमस्ते" is five grapheme clusters; a 12-unit measure
    // (2 clusters at 5 units for base letters plus marks) keeps every
    // conjunct whole.
    use unicode_segmentation::UnicodeSegmentation;

    let text = "नमस्ते";
    let lines = layout_one(text, 12.0);
    assert!(lines.len() >= 2);
    let boundaries: Vec<usize> = text
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let mut joined = String::new();
    for line in &lines {
        for positioned in &line.runs {
            assert!(
                boundaries.contains(&positioned.range.start)
                    && boundaries.contains(&positioned.range.end),
                "{positioned:?} splits a grapheme cluster"
            );
            joined.push_str(&positioned.text);
        }
    }
    assert_eq!(joined, text);
    // The first line keeps two aksharas (the measure holds two 5-unit base
    // letters); the conjunct stays whole on the next line.
    assert_eq!(texts(&lines[0]), ["नम"]);
    assert_eq!(texts(&lines[1]), ["स्ते"]);
}

#[test]
fn empty_text_lays_out_no_lines() {
    assert!(layout(&[], &ParagraphStyle::new(100.0), &mut mono).is_empty());
    assert!(layout(&[run("")], &ParagraphStyle::new(100.0), &mut mono).is_empty());
    assert!(layout_one("", 100.0).is_empty());
}

#[test]
fn public_segment_bidi_quote_vectors() {
    // Line-break opportunities: kinsoku modes and mandatory end-of-text.
    let segments = segment::line_breaks("あカッ", &SegmentOptions::default());
    let offsets: Vec<usize> = segments.iter().map(|b| b.offset).collect();
    assert_eq!(offsets, [3, 9]);
    assert!(segments.last().unwrap().mandatory);
    assert!(segment::kinsoku_allows('。', Some('あ'), Kinsoku::Hard));
    assert!(!segment::kinsoku_allows('(', Some('あ'), Kinsoku::Hard));
    assert_eq!(
        segment::emergency_breaks("a\u{0301}b", 0.."a\u{0301}b".len()),
        [3]
    );

    // Bidi: paragraph direction, levels, visual runs and mirroring.
    assert!(bidi::is_rtl_paragraph("سلام"));
    let paragraph = bidi::Paragraph::new("abc שלום", Direction::Auto);
    assert_eq!(paragraph.level(), 0);
    assert!(paragraph.needs_reordering());
    let runs = paragraph.visual_runs(0.."abc שלום".len());
    let levels: Vec<u8> = runs.iter().map(|r| r.level).collect();
    assert_eq!(levels, [0, 1]);
    assert!(runs[1].is_rtl());
    assert_eq!(bidi::mirror('('), Some(')'));
    let order = bidi::visual_order(&[0, 1, 1]);
    assert_eq!(order, [0, 2, 1]);

    // Smart quotes: language marks and apostrophes.
    assert_eq!(
        smart_quotes("\"Hi\" 'there'", None, QuoteStyle::ENGLISH),
        "“Hi” ‘there’"
    );
    assert_eq!(smart_quotes("don't", None, QuoteStyle::ENGLISH), "don’t");
    assert_eq!(QuoteStyle::for_language("de"), QuoteStyle::GERMAN);
}

#[test]
fn box_glue_penalty_items_are_constructible() {
    // The breaker's public items and parameters compose as documented.
    let items = [
        Item::boxed(3.0),
        Item::glue(1.0, 0.5, 0.2),
        Item::boxed(3.0),
        Item::fill(),
        Item::forced(),
    ];
    let ragged = Params {
        rag: Some(Rag::default()),
        ..Params::default()
    };
    let lines = eikogram::layout::linebreak::break_paragraph(&items, &|_| 8.0, &ragged, &[2.5]);
    assert_eq!(lines.lines.len(), 1);
    assert_eq!(lines.lines[0].width, 7.0);
    let emergency = Item::emergency();
    assert!(emergency.emergency);
}
