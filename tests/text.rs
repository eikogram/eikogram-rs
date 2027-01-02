//! Text rasterization tests: glyph placement, anchors, font-height scaling,
//! colour and opacity, rotation, decorations, clipping, baseline modes,
//! font selection, losses, and determinism.
#![cfg(feature = "raster")]

#[cfg(feature = "layout")]
use eikogram::layout::segment::{Kinsoku, Options as SegmentOptions};
use eikogram::raster::{rasterize, RasterOptions};
#[cfg(feature = "gradients")]
use eikogram::Fill;
use eikogram::{
    BaselineMode, Canvas, Color, DeviceRect, Draw, DrawBody, Drawing, Item, Matrix, PathPaint,
    Preamble, TextAnchor, TextDraw,
};
use eikopixel::Surface;

/// ABeeZee Regular (SIL Open Font License 1.1; see
/// `tests/fixtures/abeezee-OFL.txt`). Metrics used below: unitsPerEm 1000,
/// "H" advance 715 with ink x 90..625, y 0..700; underline offset -75,
/// thickness 50; strikeout top 250, size 50.
const FONT: &[u8] = include_bytes!("fixtures/abeezee-reg.ttf");

/// Subsets of Noto Sans Hebrew, Noto Sans Arabic and Noto Sans CJK SC
/// (each SIL Open Font License 1.1; see the matching `-OFL.txt` fixture)
/// for the bidirectional, multilingual and CJK raster text tests.
#[cfg(feature = "layout")]
const HEBREW_FONT: &[u8] = include_bytes!("fixtures/noto-sans-hebrew-test.ttf");
#[cfg(feature = "layout")]
const ARABIC_FONT: &[u8] = include_bytes!("fixtures/noto-sans-arabic-test.ttf");
#[cfg(feature = "layout")]
const CJK_FONT: &[u8] = include_bytes!("fixtures/noto-sans-cjk-test.otf");

const RED: Color = Color::new(255, 0, 0);
const GREEN: Color = Color::new(0, 255, 0);

fn canvas(width: f64, height: f64) -> Canvas {
    Canvas {
        width,
        height,
        preamble: Preamble { tx: 0.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 1,
    }
}

fn text_draw(content: &str, x: f64, y: f64, font_height: f64) -> TextDraw {
    TextDraw {
        x,
        y,
        font_height,
        face: Some("ABeeZee".to_string()),
        color: RED,
        rotation: None,
        italic: false,
        underline: false,
        strikeout: false,
        weight: 0,
        anchor: TextAnchor::Start,
        baseline: BaselineMode::AtY,
        content: content.to_string(),
        native: None,
        font_continuation: false,
        device_run: None,
    }
}

fn text_item(text: TextDraw) -> Draw {
    Draw {
        paint: PathPaint::default(),
        body: DrawBody::Text(text),
        ..Draw::default()
    }
}

fn text_drawing(text: TextDraw, width: f64, height: f64) -> Drawing {
    let mut drawing = Drawing::new(canvas(width, height));
    drawing.items.push(Item::Draw(text_item(text)));
    drawing
}

fn with_font() -> RasterOptions {
    RasterOptions::new(1.0).with_font(FONT)
}

fn render(drawing: &Drawing) -> Surface {
    rasterize(drawing, &with_font()).expect("faithful text raster")
}

fn pixel(surface: &Surface, x: u32, y: u32) -> [u8; 4] {
    let pixels = surface.rgba8_pixels().expect("RGBA-8 surface");
    let index = y as usize * surface.stride + x as usize * 4;
    [
        pixels[index],
        pixels[index + 1],
        pixels[index + 2],
        pixels[index + 3],
    ]
}

/// The ink bounding box as (left, top, right, bottom), right/bottom
/// exclusive, or `None` when nothing was painted.
fn ink_bounds(surface: &Surface) -> Option<(u32, u32, u32, u32)> {
    let pixels = surface.rgba8_pixels().expect("RGBA-8 surface");
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for y in 0..surface.height {
        for x in 0..surface.width {
            let index = y as usize * surface.stride + x as usize * 4;
            if pixels[index + 3] > 0 {
                bounds = Some(match bounds {
                    None => (x, y, x + 1, y + 1),
                    Some((left, top, right, bottom)) => {
                        (left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1))
                    }
                });
            }
        }
    }
    bounds
}

fn total_alpha(surface: &Surface) -> f64 {
    let pixels = surface.rgba8_pixels().expect("RGBA-8 surface");
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| f64::from(pixel[3]) / 255.0)
        .sum()
}

fn assert_near(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: got {actual}, expected {expected} +/- {tolerance}"
    );
}

fn assert_blank(surface: &Surface, x: u32, y: u32) {
    assert_eq!(
        pixel(surface, x, y),
        [0, 0, 0, 0],
        "pixel ({x}, {y}) should be unpainted"
    );
}

fn assert_solid(surface: &Surface, x: u32, y: u32, expected: [u8; 4]) {
    assert_eq!(
        pixel(surface, x, y),
        expected,
        "pixel ({x}, {y}) should be {expected:?}"
    );
}

#[test]
fn glyph_ink_lands_at_expected_coordinates() {
    // "H" at baseline y=100, em scale 0.1: ink x 19..72.5, y 30..100.
    // Left stem x 19..28.5, right stem x 63..72.5, crossbar y 59.9..68.1.
    let drawing = text_drawing(text_draw("H", 10.0, 100.0, 100.0), 100.0, 150.0);
    let surface = render(&drawing);

    assert_solid(&surface, 24, 45, [255, 0, 0, 255]);
    assert_solid(&surface, 67, 45, [255, 0, 0, 255]);
    assert_solid(&surface, 45, 64, [255, 0, 0, 255]);
    // The gap between the stems above the crossbar, and everything outside
    // the glyph box, stay unpainted.
    assert_blank(&surface, 45, 40);
    assert_blank(&surface, 10, 45);
    assert_blank(&surface, 80, 45);
    assert_blank(&surface, 45, 20);
    assert_blank(&surface, 45, 110);
}

#[test]
fn anchors_shift_the_run_by_the_shaped_advance() {
    // "H" advance is 715 font units = 71.5 output units at font_height 100.
    let bounds_for = |anchor: TextAnchor| {
        let mut text = text_draw("H", 100.0, 100.0, 100.0);
        text.anchor = anchor;
        let surface = render(&text_drawing(text, 220.0, 150.0));
        ink_bounds(&surface).expect("ink")
    };
    let start = bounds_for(TextAnchor::Start);
    let middle = bounds_for(TextAnchor::Middle);
    let end = bounds_for(TextAnchor::End);
    let center = |bounds: (u32, u32, u32, u32)| (f64::from(bounds.0) + f64::from(bounds.2)) / 2.0;

    // The ink centre sits at the anchor x for Middle, and shifts by half the
    // advance for Middle and the full advance for End relative to Start.
    assert_near(
        center(middle),
        center(start) - 35.75,
        1.5,
        "middle anchor shift",
    );
    assert_near(center(end), center(start) - 71.5, 1.5, "end anchor shift");
    assert_near(center(middle), 100.0, 1.5, "middle ink centre at anchor x");
    // Vertical placement is anchor-independent.
    assert_eq!(start.1, middle.1);
    assert_eq!(start.3, middle.3);
    assert_eq!(start.1, end.1);
    assert_eq!(start.3, end.3);
}

#[test]
fn font_height_scales_the_ink() {
    let small = render(&text_drawing(
        text_draw("H", 10.0, 120.0, 50.0),
        120.0,
        160.0,
    ));
    let large = render(&text_drawing(
        text_draw("H", 10.0, 120.0, 100.0),
        120.0,
        160.0,
    ));
    let small_bounds = ink_bounds(&small).expect("small ink");
    let large_bounds = ink_bounds(&large).expect("large ink");
    let height = |bounds: (u32, u32, u32, u32)| f64::from(bounds.3 - bounds.1);
    let width = |bounds: (u32, u32, u32, u32)| f64::from(bounds.2 - bounds.0);

    // Cap height 700 units -> 35 px at font_height 50, 70 px at 100.
    assert_near(height(large_bounds), 70.0, 2.0, "large cap height");
    assert_near(height(small_bounds), 35.0, 2.0, "small cap height");
    assert_near(
        height(large_bounds) / height(small_bounds),
        2.0,
        0.1,
        "height ratio",
    );
    assert_near(
        width(large_bounds) / width(small_bounds),
        2.0,
        0.1,
        "width ratio",
    );
    // Ink area scales with the square of the em scale.
    assert_near(
        total_alpha(&large) / total_alpha(&small),
        4.0,
        0.5,
        "coverage ratio",
    );
}

#[test]
fn run_colour_paints_the_glyphs() {
    let mut text = text_draw("H", 10.0, 100.0, 100.0);
    text.color = GREEN;
    let surface = render(&text_drawing(text, 100.0, 150.0));
    assert_solid(&surface, 24, 45, [0, 255, 0, 255]);
    assert_solid(&surface, 45, 64, [0, 255, 0, 255]);
}

#[cfg(feature = "gradients")]
#[test]
fn fill_opacity_and_run_opacity_scale_text_alpha() {
    let alpha_at = |paint: PathPaint| {
        let mut drawing = Drawing::new(canvas(100.0, 150.0));
        drawing.items.push(Item::Draw(Draw {
            paint,
            body: DrawBody::Text(text_draw("H", 10.0, 100.0, 100.0)),
            ..Draw::default()
        }));
        let surface = render(&drawing);
        pixel(&surface, 24, 45)
    };
    let colour = |rgba: [u8; 4]| (rgba[0], rgba[1], rgba[2]);

    let half_fill = alpha_at(PathPaint {
        fill: Some(Fill::solid(RED).with_opacity(0.5)),
        ..PathPaint::default()
    });
    assert_eq!(colour(half_fill), (255, 0, 0));
    assert!(
        (i32::from(half_fill[3]) - 128).abs() <= 3,
        "half fill: {half_fill:?}"
    );

    let half_run = alpha_at(PathPaint {
        opacity: 0.5,
        ..PathPaint::default()
    });
    assert_eq!(colour(half_run), (255, 0, 0));
    assert!(
        (i32::from(half_run[3]) - 128).abs() <= 3,
        "half run: {half_run:?}"
    );

    let quarter = alpha_at(PathPaint {
        fill: Some(Fill::solid(RED).with_opacity(0.5)),
        opacity: 0.5,
        ..PathPaint::default()
    });
    assert_eq!(colour(quarter), (255, 0, 0));
    assert!(
        (i32::from(quarter[3]) - 64).abs() <= 5,
        "quarter alpha: {quarter:?}"
    );
}

#[test]
fn rotation_turns_the_run_about_the_anchor() {
    // +90 degrees (clockwise in the y-down output space) about (50, 50):
    // the unrotated ink x 59..112.5, y -20..50 swings to x 50..120, y 59..112.5.
    let mut clockwise = text_draw("H", 50.0, 50.0, 100.0);
    clockwise.rotation = Some(90);
    let cw = render(&text_drawing(clockwise, 160.0, 160.0));
    let (left, top, right, bottom) = ink_bounds(&cw).expect("rotated ink");
    assert_near(f64::from(left), 50.0, 2.0, "rotated left");
    assert_near(f64::from(top), 59.0, 2.0, "rotated top");
    assert_near(f64::from(right), 120.0, 2.0, "rotated right");
    assert_near(f64::from(bottom), 112.5, 2.0, "rotated bottom");
    // The left stem (font point (140, 550) -> local (14, -55)) lands at
    // (50 + 55, 50 + 14).
    assert_solid(&cw, 105, 64, [255, 0, 0, 255]);

    // -90 degrees turns the ink to the left of and above the anchor
    // (100, 100): x 30..100, y 37.5..91.
    let mut counter = text_draw("H", 100.0, 100.0, 100.0);
    counter.rotation = Some(-90);
    let ccw = render(&text_drawing(counter, 160.0, 160.0));
    let (left, top, right, bottom) = ink_bounds(&ccw).expect("counter-rotated ink");
    assert_near(f64::from(left), 30.0, 2.0, "counter left");
    assert_near(f64::from(top), 37.5, 2.0, "counter top");
    assert_near(f64::from(right), 100.0, 2.0, "counter right");
    assert_near(f64::from(bottom), 91.0, 2.0, "counter bottom");
    // The same stem point (14, -55) lands at (100 - 55, 100 - 14).
    assert_solid(&ccw, 45, 86, [255, 0, 0, 255]);
}

#[test]
fn underline_and_strikeout_draw_at_font_metrics() {
    // ABeeZee post underline: offset -75 (below baseline), thickness 50;
    // at scale 0.1 that is y 107.5..112.5, x 10..81.5.
    let mut underlined = text_draw("H", 10.0, 100.0, 100.0);
    underlined.underline = true;
    let surface = render(&text_drawing(underlined, 120.0, 180.0));
    assert_solid(&surface, 50, 110, [255, 0, 0, 255]);
    assert_solid(&surface, 12, 110, [255, 0, 0, 255]);
    assert_blank(&surface, 50, 104);
    assert_blank(&surface, 50, 116);
    assert_blank(&surface, 5, 110);
    assert_blank(&surface, 85, 110);
    assert!(ink_bounds(&surface).expect("ink").3 > 110);

    // ABeeZee OS/2 strikeout: top 250 (above baseline), size 50; at scale
    // 0.1 that is y 75..80, x 10..81.5.
    let mut struck = text_draw("H", 10.0, 100.0, 100.0);
    struck.strikeout = true;
    let surface = render(&text_drawing(struck, 120.0, 180.0));
    assert_solid(&surface, 12, 77, [255, 0, 0, 255]);
    assert_solid(&surface, 50, 77, [255, 0, 0, 255]);
    assert_blank(&surface, 50, 70);
    assert_blank(&surface, 50, 84);
    assert_blank(&surface, 5, 77);
    assert_blank(&surface, 85, 77);

    // Both decorations are drawn when both flags are set.
    let mut both = text_draw("H", 10.0, 100.0, 100.0);
    both.underline = true;
    both.strikeout = true;
    let surface = render(&text_drawing(both, 120.0, 180.0));
    assert_solid(&surface, 12, 77, [255, 0, 0, 255]);
    assert_solid(&surface, 12, 110, [255, 0, 0, 255]);
}

#[test]
fn clipping_limits_the_text_ink() {
    // A canvas clip keeps only the left stem (x < 30).
    let mut drawing = Drawing::new(canvas(120.0, 150.0));
    drawing.items.push(Item::StatePush);
    drawing.items.push(Item::ClipRectangle(DeviceRect {
        left: 0,
        top: 0,
        right: 30,
        bottom: 150,
    }));
    drawing
        .items
        .push(Item::Draw(text_item(text_draw("H", 10.0, 100.0, 100.0))));
    drawing.items.push(Item::StatePop);
    let surface = render(&drawing);
    assert_solid(&surface, 24, 45, [255, 0, 0, 255]);
    assert_blank(&surface, 45, 64);
    let bounds = ink_bounds(&surface).expect("clipped ink");
    assert!(bounds.2 <= 30, "clip right edge: {bounds:?}");

    // The per-run clip bracket produces the same clip.
    let mut bracketed = Drawing::new(canvas(120.0, 150.0));
    bracketed.items.push(Item::Draw(Draw {
        clip_bracket: Some(DeviceRect {
            left: 0,
            top: 0,
            right: 30,
            bottom: 150,
        }),
        ..text_item(text_draw("H", 10.0, 100.0, 100.0))
    }));
    let surface = render(&bracketed);
    assert_solid(&surface, 24, 45, [255, 0, 0, 255]);
    assert_blank(&surface, 45, 64);
    assert!(ink_bounds(&surface).expect("clipped ink").2 <= 30);
}

#[test]
fn group_transform_and_preamble_apply_to_text() {
    let mut drawing = Drawing::new(Canvas {
        width: 140.0,
        height: 150.0,
        preamble: Preamble { tx: 5.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 1,
    });
    drawing.items.push(Item::GroupOpen {
        transform: Matrix {
            m11: 1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            dx: 10.0,
            dy: -10.0,
        },
    });
    drawing
        .items
        .push(Item::Draw(text_item(text_draw("H", 10.0, 100.0, 100.0))));
    drawing.items.push(Item::GroupClose);
    let surface = render(&drawing);
    // The ink shifts by preamble (5, 0) and group (10, -10): left stem
    // x 34..43.5, y 20..90.
    assert_solid(&surface, 38, 45, [255, 0, 0, 255]);
    assert_blank(&surface, 24, 45);
    assert_blank(&surface, 38, 105);
}

#[test]
fn baseline_mode_raises_the_baseline_by_nine_tenths() {
    // AtY: baseline at y=80, ink y 10..80. Raised: reference top at y=80,
    // baseline at 80 + 0.9 * 100 = 170, ink y 100..170.
    let at_y = render(&text_drawing(
        text_draw("H", 10.0, 80.0, 100.0),
        120.0,
        220.0,
    ));
    let mut raised_text = text_draw("H", 10.0, 80.0, 100.0);
    raised_text.baseline = BaselineMode::Raised;
    let raised = render(&text_drawing(raised_text, 120.0, 220.0));

    let at_y_bounds = ink_bounds(&at_y).expect("AtY ink");
    let raised_bounds = ink_bounds(&raised).expect("Raised ink");
    assert_near(f64::from(at_y_bounds.1), 10.0, 2.0, "AtY ink top");
    assert_near(f64::from(raised_bounds.1), 100.0, 2.0, "Raised ink top");
    assert_near(
        f64::from(raised_bounds.1 - at_y_bounds.1),
        90.0,
        2.0,
        "Raised baseline offset",
    );
    assert_solid(&at_y, 24, 40, [255, 0, 0, 255]);
    assert_blank(&at_y, 24, 140);
    assert_solid(&raised, 24, 140, [255, 0, 0, 255]);
    assert_blank(&raised, 24, 40);
}

#[test]
fn no_supplied_fonts_keeps_the_text_loss() {
    let drawing = text_drawing(text_draw("H", 10.0, 100.0, 100.0), 100.0, 150.0);
    let report = rasterize(&drawing, &RasterOptions::new(1.0)).expect_err("text is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["text"]);
    assert!(!report.entries()[0].detail.is_empty());
}

#[test]
fn font_selection_matches_family_and_falls_back_deterministically() {
    let drawing = text_drawing(text_draw("H", 10.0, 100.0, 100.0), 100.0, 150.0);
    let expected = render(&drawing);

    // A run with no family identity uses the first supplied face, with no
    // loss and the same ink.
    let mut anonymous = text_draw("H", 10.0, 100.0, 100.0);
    anonymous.face = None;
    let surface = rasterize(
        &text_drawing(anonymous, 100.0, 150.0),
        &RasterOptions::new(1.0).with_fonts([FONT]),
    )
    .expect("anonymous face renders with the first supplied font");
    assert_eq!(
        surface.rgba8_pixels().expect("pixels"),
        expected.rgba8_pixels().expect("pixels")
    );

    // A CSS fallback list resolves in order: an absent first family falls
    // through to the next available family (quotes and whitespace ignored).
    let mut listed = text_draw("H", 10.0, 100.0, 100.0);
    listed.face = Some("No Such Family,  'ABeeZee' , sans-serif".to_string());
    let surface = rasterize(
        &text_drawing(listed, 100.0, 150.0),
        &RasterOptions::new(1.0).with_fonts([FONT]),
    )
    .expect("fallback list selects the supplied family");
    assert_eq!(
        surface.rgba8_pixels().expect("pixels"),
        expected.rgba8_pixels().expect("pixels")
    );

    // A requested family that matches nothing falls back to the first face
    // and records the substitution.
    let mut unknown = text_draw("H", 10.0, 100.0, 100.0);
    unknown.face = Some("No Such Family".to_string());
    let report = rasterize(&text_drawing(unknown, 100.0, 150.0), &with_font())
        .expect_err("substitution is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["text-font-substituted"]);
    assert!(report.entries()[0].detail.contains("No Such Family"));
    assert!(report.entries()[0].detail.contains("ABeeZee"));
}

#[test]
fn missing_glyph_is_reported() {
    let drawing = text_drawing(text_draw("H\u{4E2D}", 10.0, 100.0, 100.0), 120.0, 150.0);
    let report = rasterize(&drawing, &with_font()).expect_err("missing glyph is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["text-missing-glyph"]);
    assert!(report.entries()[0].detail.contains("U+4E2D"));
}

#[cfg(not(feature = "layout"))]
#[test]
fn right_to_left_layout_is_reported() {
    // A Hebrew character resolves the run to right-to-left shaping; without
    // the `layout` feature the rasterizer reports the unsupported layout
    // instead of mirroring it.
    let drawing = text_drawing(text_draw("\u{05D0}", 10.0, 100.0, 100.0), 120.0, 150.0);
    let report = rasterize(&drawing, &with_font()).expect_err("RTL layout is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["text-layout-unsupported"]);
}

#[cfg(feature = "layout")]
fn layout_draw(content: &str, face: &str, x: f64, y: f64, font_height: f64) -> TextDraw {
    let mut draw = text_draw(content, x, y, font_height);
    draw.face = Some(face.to_string());
    draw
}

#[cfg(feature = "layout")]
fn render_options(drawing: &Drawing, options: &RasterOptions) -> Surface {
    rasterize(drawing, options).expect("faithful text raster")
}

#[cfg(feature = "layout")]
#[test]
fn right_to_left_text_renders_and_anchors_by_paragraph_direction() {
    let options = RasterOptions::new(1.0).with_font(HEBREW_FONT);
    // Start anchor in a right-to-left paragraph is the right edge: the Hebrew
    // word ends at x = 100 and extends to the left.
    let start = text_drawing(
        layout_draw("שלום", "Noto Sans Hebrew", 100.0, 60.0, 40.0),
        250.0,
        100.0,
    );
    let start_surface = render_options(&start, &options);
    let start_bounds = ink_bounds(&start_surface).expect("RTL start ink");
    assert!(
        start_bounds.2 <= 101,
        "start anchor right edge: {start_bounds:?}"
    );
    assert!(
        start_bounds.0 < 80 && start_bounds.2 > 40,
        "RTL ink extent: {start_bounds:?}"
    );

    // End anchor in a right-to-left paragraph is the left edge: the word
    // starts at x = 100 and extends to the right.
    let mut end_draw = layout_draw("שלום", "Noto Sans Hebrew", 100.0, 60.0, 40.0);
    end_draw.anchor = TextAnchor::End;
    let end = text_drawing(end_draw, 250.0, 100.0);
    let end_surface = render_options(&end, &options);
    let end_bounds = ink_bounds(&end_surface).expect("RTL end ink");
    assert!(end_bounds.0 >= 99, "end anchor left edge: {end_bounds:?}");
    assert!(
        end_bounds.0 > start_bounds.0 + 20,
        "start and end anchors place the RTL word differently:          start {start_bounds:?}, end {end_bounds:?}"
    );
    // Only the placement differs: both have the same ink width.
    assert_near(
        f64::from(end_bounds.2 - end_bounds.0),
        f64::from(start_bounds.2 - start_bounds.0),
        2.0,
        "RTL ink width",
    );

    // Middle anchors the word on x in either paragraph direction.
    let mut middle_draw = layout_draw("שלום", "Noto Sans Hebrew", 125.0, 60.0, 40.0);
    middle_draw.anchor = TextAnchor::Middle;
    let middle = text_drawing(middle_draw, 250.0, 100.0);
    let middle_surface = render_options(&middle, &options);
    let middle_bounds = ink_bounds(&middle_surface).expect("RTL middle ink");
    assert_near(
        (f64::from(middle_bounds.0) + f64::from(middle_bounds.2)) / 2.0,
        125.0,
        2.0,
        "middle anchor centre",
    );
}

#[cfg(feature = "layout")]
#[test]
fn mixed_bidi_renders_digits_between_latin_and_the_right_to_left_word() {
    let options = RasterOptions::new(1.0).with_font(HEBREW_FONT);
    let full = render_options(
        &text_drawing(
            layout_draw("abc שלום 123", "Noto Sans Hebrew", 10.0, 60.0, 40.0),
            500.0,
            100.0,
        ),
        &options,
    );
    let bounds = ink_bounds(&full).expect("full ink");

    // The Latin "abc" stays at the left, at the anchor.
    let latin = render_options(
        &text_drawing(
            layout_draw("abc", "Noto Sans Hebrew", 10.0, 60.0, 40.0),
            500.0,
            100.0,
        ),
        &options,
    );
    let latin_bounds = ink_bounds(&latin).expect("latin ink");
    assert_near(
        f64::from(bounds.0),
        f64::from(latin_bounds.0),
        2.0,
        "left edge matches the Latin run",
    );

    // The standalone "abc 123" run ends at its digits; the mixed run places
    // the Hebrew word to the right of the digits (visual order: abc 123 םולש),
    // so its ink extends past them by about a Hebrew word.
    let latin_digits = render_options(
        &text_drawing(
            layout_draw("abc 123", "Noto Sans Hebrew", 10.0, 60.0, 40.0),
            500.0,
            100.0,
        ),
        &options,
    );
    let digits_bounds = ink_bounds(&latin_digits).expect("latin digits ink");
    let hebrew = render_options(
        &text_drawing(
            layout_draw("שלום", "Noto Sans Hebrew", 10.0, 60.0, 40.0),
            500.0,
            100.0,
        ),
        &options,
    );
    let hebrew_bounds = ink_bounds(&hebrew).expect("hebrew ink");
    let hebrew_width = f64::from(hebrew_bounds.2 - hebrew_bounds.0);
    assert!(
        f64::from(bounds.2) > f64::from(digits_bounds.2) + hebrew_width * 0.8,
        "the RTL word follows the digits: full {bounds:?}, digits {digits_bounds:?},          Hebrew width {hebrew_width}"
    );
}

#[cfg(feature = "layout")]
#[test]
fn arabic_paragraph_renders_with_mirrored_brackets() {
    let options = RasterOptions::new(1.0).with_font(ARABIC_FONT);
    // The upstream bidi vector: Arabic words around European digits and a
    // Latin word in brackets. Renders right to left without a loss; Start in
    // a right-to-left paragraph anchors the right edge at x = 480.
    let drawing = text_drawing(
        layout_draw(
            "سنة 2024 (Retrait) فقط",
            "Noto Sans Arabic",
            480.0,
            60.0,
            28.0,
        ),
        500.0,
        100.0,
    );
    let surface = render_options(&drawing, &options);
    let bounds = ink_bounds(&surface).expect("Arabic ink");
    assert!(
        bounds.0 > 10 && bounds.0 < 250,
        "the line extends left from its right anchor: {bounds:?}"
    );
    assert!(
        bounds.2 <= 481 && bounds.2 > 450,
        "start anchor right edge: {bounds:?}"
    );
    assert!(
        bounds.1 < 50 && bounds.3 > 60 && bounds.3 < 80,
        "baseline at y = 60 (with Arabic descenders): {bounds:?}"
    );
}

#[cfg(feature = "layout")]
#[test]
fn mandatory_breaks_render_on_successive_lines() {
    // With the layout feature a newline starts a new line 1.2 font heights
    // below the previous baseline; the newline itself is not drawn.
    let drawing = text_drawing(text_draw("H\nH", 10.0, 100.0, 100.0), 120.0, 360.0);
    let surface = render(&drawing);
    assert_solid(&surface, 24, 45, [255, 0, 0, 255]);
    assert_blank(&surface, 24, 130);
    assert_solid(&surface, 24, 165, [255, 0, 0, 255]);
    assert_blank(&surface, 24, 100);
    let (_, top, _, bottom) = ink_bounds(&surface).expect("two lines ink");
    assert_near(f64::from(top), 30.0, 2.0, "first line top");
    assert_near(f64::from(bottom), 220.0, 2.0, "second line bottom");

    // An empty line between two newlines still advances: the second H's
    // baseline is 100 + 2 * 120 = 340.
    let drawing = text_drawing(text_draw("H\n\nH", 10.0, 100.0, 100.0), 120.0, 380.0);
    let surface = render(&drawing);
    assert_solid(&surface, 24, 45, [255, 0, 0, 255]);
    assert_blank(&surface, 24, 165);
    assert_solid(&surface, 24, 285, [255, 0, 0, 255]);
    let (_, top, _, bottom) = ink_bounds(&surface).expect("blank-line ink");
    assert_near(f64::from(top), 30.0, 2.0, "first line top");
    assert_near(f64::from(bottom), 340.0, 2.0, "third line bottom");
}

#[cfg(feature = "layout")]
#[test]
fn text_wrap_wraps_lines_to_the_measure() {
    // "H H" at font_height 100: the H advance is 71.5; wrapping at 100 puts
    // one H per line, 120 apart, aligned to the anchor (Start: left at x=10).
    let options = with_font().with_text_wrap(100.0);
    let drawing = text_drawing(text_draw("H H", 10.0, 100.0, 100.0), 300.0, 320.0);
    let wrapped = render_options(&drawing, &options);
    assert_solid(&wrapped, 24, 45, [255, 0, 0, 255]);
    assert_blank(&wrapped, 24, 130);
    assert_solid(&wrapped, 24, 165, [255, 0, 0, 255]);
    let (_, top, _, bottom) = ink_bounds(&wrapped).expect("wrapped ink");
    assert_near(f64::from(top), 30.0, 2.0, "wrapped line 1 top");
    assert_near(f64::from(bottom), 220.0, 2.0, "wrapped line 2 bottom");

    // Without text_wrap the same run stays on one line.
    let unwrapped = render(&drawing);
    let (_, top, _, bottom) = ink_bounds(&unwrapped).expect("single line ink");
    assert_near(f64::from(top), 30.0, 2.0, "unwrapped top");
    assert_near(f64::from(bottom), 100.0, 2.0, "unwrapped bottom");

    // Middle alignment centres each wrapped line on the anchor x.
    let mut centered = text_draw("H H", 60.0, 100.0, 100.0);
    centered.anchor = TextAnchor::Middle;
    let centered = render_options(&text_drawing(centered, 300.0, 320.0), &options);
    let (left, _, right, _) = ink_bounds(&centered).expect("centred ink");
    assert_near(
        (f64::from(left) + f64::from(right)) / 2.0,
        60.0,
        2.0,
        "centred wrapped lines",
    );
}

#[cfg(feature = "layout")]
#[test]
fn text_wrap_kinsoku_decides_cjk_line_starts() {
    // Full-width CJK glyphs: 100 units per character at font_height 100. In a
    // 200 measure, "アイァ": Hard kinsoku keeps the small kana ァ off the line
    // start ("ア" / "イァ"); Soft and None let it start a line ("アイ" / "ァ").
    let drawing = text_drawing(
        layout_draw("アイァ", "Noto Sans CJK SC", 10.0, 100.0, 100.0),
        350.0,
        240.0,
    );
    let hard = RasterOptions::new(1.0)
        .with_font(CJK_FONT)
        .with_text_wrap(200.0);
    let soft = RasterOptions::new(1.0)
        .with_font(CJK_FONT)
        .with_text_wrap(200.0)
        .with_text_breaks(SegmentOptions {
            kinsoku: Kinsoku::Soft,
            ..SegmentOptions::default()
        });
    let none = RasterOptions::new(1.0)
        .with_font(CJK_FONT)
        .with_text_wrap(200.0)
        .with_text_breaks(SegmentOptions {
            kinsoku: Kinsoku::None,
            ..SegmentOptions::default()
        });
    let first_line_right = |surface: &Surface| -> u32 {
        let pixels = surface.rgba8_pixels().expect("pixels");
        let mut right = 0;
        for y in 0..120u32 {
            for x in 0..surface.width {
                let index = y as usize * surface.stride + x as usize * 4;
                if pixels[index + 3] > 0 {
                    right = right.max(x);
                }
            }
        }
        right
    };
    let hard_right = first_line_right(&render_options(&drawing, &hard));
    let soft_right = first_line_right(&render_options(&drawing, &soft));
    let none_right = first_line_right(&render_options(&drawing, &none));
    assert!(
        hard_right < 115,
        "Hard kinsoku's first line holds only ア: {hard_right}"
    );
    assert!(
        soft_right > 190 && none_right > 190,
        "Soft and None fit アイ on the first line: soft {soft_right}, none {none_right}"
    );
}

#[cfg(feature = "layout")]
#[test]
fn invalid_text_wrap_width_is_a_text_loss() {
    let drawing = text_drawing(text_draw("H", 10.0, 100.0, 100.0), 100.0, 150.0);
    for width in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        let options = RasterOptions::new(1.0)
            .with_font(FONT)
            .with_text_wrap(width);
        let report = rasterize(&drawing, &options).expect_err("invalid wrap width is loud");
        let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
        assert_eq!(codes, vec!["text"], "width {width}");
    }
}

#[test]
fn malformed_font_is_reported() {
    let drawing = text_drawing(text_draw("H", 10.0, 100.0, 100.0), 100.0, 150.0);

    // Garbage bytes: the font is invalid and no usable font remains.
    let report = rasterize(
        &drawing,
        &RasterOptions::new(1.0).with_font(b"this is not a font".as_slice()),
    )
    .expect_err("malformed font is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["text-font-invalid", "text"]);
    assert!(report
        .entries()
        .iter()
        .all(|entry| !entry.detail.is_empty()));

    // A truncated font is rejected without panicking.
    let report =
        rasterize(&drawing, &multiple_fonts(&[&FONT[..16]])).expect_err("truncated font is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["text-font-invalid", "text"]);

    // Any truncation of a real font is handled without panicking.
    for cut in [0usize, 1, 4, 12, 16, 64, 128, 512, 4096] {
        let _ = rasterize(&drawing, &multiple_fonts(&[&FONT[..cut]]));
    }

    // A malformed font is loud even when another supplied font is usable.
    let report = rasterize(&drawing, &multiple_fonts(&[b"junk".as_slice(), FONT]))
        .expect_err("invalid font beside a good one is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["text-font-invalid"]);
}

fn multiple_fonts(fonts: &[&[u8]]) -> RasterOptions {
    RasterOptions::new(1.0).with_fonts(fonts.iter().copied())
}

#[test]
fn text_rendering_is_deterministic() {
    let mut text = text_draw("H o", 10.0, 100.0, 80.0);
    text.underline = true;
    let drawing = text_drawing(text, 160.0, 160.0);
    let first = rasterize(&drawing, &with_font()).expect("first raster");
    let second = rasterize(&drawing, &with_font()).expect("second raster");
    assert_eq!(
        (first.width, first.height, first.stride),
        (second.width, second.height, second.stride)
    );
    assert_eq!(
        first.rgba8_pixels().expect("first pixels"),
        second.rgba8_pixels().expect("second pixels")
    );
}
