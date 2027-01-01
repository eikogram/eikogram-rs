//! SVG/PDF/PS→PNG text fixtures: text runs carried the way the SVG, PDF and
//! PostScript producers emit them, rasterized through the layout-aware text
//! lane and encoded to PNG (libpng-compatible RGBA-8 streams).
#![cfg(all(feature = "raster", feature = "layout"))]

use eikogram::raster::{rasterize, RasterOptions};
use eikogram::{
    BaselineMode, Canvas, Color, Draw, DrawBody, Drawing, Item, PathPaint, Preamble, TextAnchor,
    TextDraw,
};
use eikopixel::Surface;

/// ABeeZee Regular (OFL 1.1; see `tests/fixtures/abeezee-OFL.txt`): "H"
/// advance 715 units, ink x 90..625, y 0..700 at unitsPerEm 1000.
const ABEEZEE: &[u8] = include_bytes!("fixtures/abeezee-reg.ttf");
/// Noto Sans Hebrew subset (OFL 1.1; see `fixtures/noto-sans-hebrew-OFL.txt`).
const HEBREW: &[u8] = include_bytes!("fixtures/noto-sans-hebrew-test.ttf");
/// Noto Sans CJK SC subset (OFL 1.1; see `fixtures/noto-sans-cjk-OFL.txt`).
const CJK: &[u8] = include_bytes!("fixtures/noto-sans-cjk-test.otf");

const RED: Color = Color::new(255, 0, 0);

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

/// A resolved text run as the SVG, PDF and PS producers carry it.
fn text_run(
    content: &str,
    face: &str,
    x: f64,
    y: f64,
    font_height: f64,
    anchor: TextAnchor,
) -> TextDraw {
    TextDraw {
        x,
        y,
        font_height,
        face: Some(face.to_string()),
        color: RED,
        rotation: None,
        italic: false,
        underline: false,
        strikeout: false,
        weight: 0,
        anchor,
        baseline: BaselineMode::AtY,
        content: content.to_string(),
        native: None,
        font_continuation: false,
        device_run: None,
    }
}

fn text_drawing(text: TextDraw, width: f64, height: f64) -> Drawing {
    let mut drawing = Drawing::new(canvas(width, height));
    drawing.items.push(Item::Draw(Draw {
        paint: PathPaint::default(),
        body: DrawBody::Text(text),
        ..Draw::default()
    }));
    drawing
}

fn render(drawing: &Drawing, options: &RasterOptions) -> Surface {
    rasterize(drawing, options).expect("faithful raster")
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

/// Encodes the surface to a PNG stream and checks the encoded chunk tree
/// decodes with the surface's dimensions.
fn assert_png(surface: &Surface) -> Vec<u8> {
    let pixels = surface.rgba8_pixels().expect("RGBA-8 surface");
    let bytes =
        eikopixel_png::encode_rgba8(surface.width, surface.height, pixels).expect("PNG encode");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
    let parsed = eikopixel_png::Png::decode(&bytes).expect("valid PNG stream");
    assert_eq!(
        (parsed.ihdr.width, parsed.ihdr.height),
        (surface.width, surface.height),
        "PNG dimensions"
    );
    bytes
}

fn assert_near(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: got {actual}, expected {expected} +/- {tolerance}"
    );
}

#[test]
fn svg_text_anchor_middle_fixture_encodes_to_png() {
    // SVG: <text x="120" y="60" font-size="40" text-anchor="middle">שלום</text>
    let drawing = text_drawing(
        text_run(
            "שלום",
            "Noto Sans Hebrew",
            120.0,
            60.0,
            40.0,
            TextAnchor::Middle,
        ),
        240.0,
        100.0,
    );
    let options = RasterOptions::new(1.0).with_font(HEBREW);
    let surface = render(&drawing, &options);
    let bytes = assert_png(&surface);
    assert!(bytes.len() > 8);
    assert_eq!((surface.width, surface.height), (240, 100));

    let (left, top, right, bottom) = ink_bounds(&surface).expect("SVG text ink");
    // Middle anchoring centres the shaped advance on x = 120; baseline at
    // y = 60 leaves the ink above it.
    assert_near(
        (f64::from(left) + f64::from(right)) / 2.0,
        120.0,
        5.0,
        "SVG middle anchor centre",
    );
    assert!(bottom <= 61, "baseline at y = 60: {bottom}");
    assert!(top < 50, "ink rises above the baseline: {top}");
}

#[test]
fn svg_mixed_bidi_fixture_encodes_to_png() {
    // SVG: <text x="12" y="50" font-size="32" text-anchor="start">
    //        abc שלום 123</text>
    let drawing = text_drawing(
        text_run(
            "abc שלום 123",
            "Noto Sans Hebrew",
            12.0,
            50.0,
            32.0,
            TextAnchor::Start,
        ),
        320.0,
        80.0,
    );
    let options = RasterOptions::new(1.0).with_font(HEBREW);
    let surface = render(&drawing, &options);
    let _ = assert_png(&surface);
    let (left, top, right, bottom) = ink_bounds(&surface).expect("mixed bidi ink");
    // The Latin "abc" starts at the anchor; the mixed line spans beyond the
    // Latin + digit runs, because the Hebrew word follows them visually.
    assert_near(f64::from(left), 12.0, 3.0, "SVG start anchor left edge");
    assert!(right > 150, "mixed line ink extent: {right}");
    assert!(
        bottom <= 51 && top < 40,
        "baseline at y = 50: {top}..{bottom}"
    );
}

#[test]
fn svg_wrapped_cjk_fixture_encodes_to_png() {
    // An SVG-derived run with a soft wrap measure: full-width glyphs in a
    // two-character measure; hard kinsoku keeps the small kana ァ off the
    // line start ("ア" / "イァ").
    let drawing = text_drawing(
        text_run(
            "アイァ",
            "Noto Sans CJK SC",
            10.0,
            80.0,
            80.0,
            TextAnchor::Start,
        ),
        300.0,
        200.0,
    );
    let options = RasterOptions::new(1.0).with_font(CJK).with_text_wrap(160.0);
    let surface = render(&drawing, &options);
    let _ = assert_png(&surface);
    assert_eq!((surface.width, surface.height), (300, 200));
    // Line 1 (baseline 80) holds only ア; line 2 (baseline 80 + 96) holds イァ.
    let mut first_right = 0u32;
    for y in 0..92u32 {
        for x in 0..surface.width {
            if pixel(&surface, x, y)[3] > 0 {
                first_right = first_right.max(x);
            }
        }
    }
    assert!(
        first_right < 10 + 80,
        "first line holds one character: {first_right}"
    );
    let has_second_line =
        (93..200u32).any(|y| (0..surface.width).any(|x| pixel(&surface, x, y)[3] > 0));
    assert!(has_second_line, "a second line is painted below the first");
}

#[test]
fn pdf_text_matrix_fixture_encodes_to_png() {
    // PDF: BT /F1 40 Tf 1 0 0 1 20 70 Tm (H) Tj ET
    // x = 20, baseline y = 70, font height 40: H ink x 23.6..45, y 42..70.
    let drawing = text_drawing(
        text_run("H", "ABeeZee", 20.0, 70.0, 40.0, TextAnchor::Start),
        120.0,
        100.0,
    );
    let options = RasterOptions::new(1.0).with_font(ABEEZEE);
    let surface = render(&drawing, &options);
    let _ = assert_png(&surface);
    // Inside the left stem (full cap height), above the ink, and between the
    // stems above the crossbar.
    assert_eq!(pixel(&surface, 25, 55), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 25, 45), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 25, 35), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 34, 45), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 60, 55), [0, 0, 0, 0]);
    let (left, top, right, bottom) = ink_bounds(&surface).expect("PDF H ink");
    assert_near(f64::from(left), 23.0, 1.0, "PDF H left");
    assert_near(f64::from(top), 42.0, 1.0, "PDF H top");
    assert_near(f64::from(right), 45.0, 1.0, "PDF H right");
    assert_near(f64::from(bottom), 70.0, 1.0, "PDF H bottom");
}

#[test]
fn pdf_rotated_text_matrix_fixture_encodes_to_png() {
    // PDF: BT /F1 100 Tf 0 1 -1 0 40 40 Tm (H) Tj ET
    // +90 degrees clockwise about the anchor (40, 40): the unrotated ink
    // x 49..72.5, y -30..40 swings to x 40..110, y 49..102.5.
    let mut text = text_run("H", "ABeeZee", 40.0, 40.0, 100.0, TextAnchor::Start);
    text.rotation = Some(90);
    let drawing = text_drawing(text, 140.0, 140.0);
    let options = RasterOptions::new(1.0).with_font(ABEEZEE);
    let surface = render(&drawing, &options);
    let _ = assert_png(&surface);
    let (left, top, right, bottom) = ink_bounds(&surface).expect("rotated PDF ink");
    assert_near(f64::from(left), 40.0, 2.0, "rotated left");
    assert_near(f64::from(top), 49.0, 2.0, "rotated top");
    assert_near(f64::from(right), 110.0, 2.0, "rotated right");
    assert_near(f64::from(bottom), 102.5, 2.0, "rotated bottom");
    assert_eq!(pixel(&surface, 95, 54), [255, 0, 0, 255]);
}

#[test]
fn ps_rotated_text_fixture_encodes_to_png() {
    // PostScript: gsave 100 100 translate -90 rotate (H) show grestore
    // The PS `Rotate(-rotation)` mapping carries -90 degrees: the H ink
    // x 109..132.5, y -30..40 swings to x 30..100, y 37.5..91.
    let mut text = text_run("H", "ABeeZee", 100.0, 100.0, 100.0, TextAnchor::Start);
    text.rotation = Some(-90);
    let drawing = text_drawing(text, 160.0, 160.0);
    let options = RasterOptions::new(1.0).with_font(ABEEZEE);
    let surface = render(&drawing, &options);
    let _ = assert_png(&surface);
    let (left, top, right, bottom) = ink_bounds(&surface).expect("rotated PS ink");
    assert_near(f64::from(left), 30.0, 2.0, "PS rotated left");
    assert_near(f64::from(top), 37.5, 2.0, "PS rotated top");
    assert_near(f64::from(right), 100.0, 2.0, "PS rotated right");
    assert_near(f64::from(bottom), 91.0, 2.0, "PS rotated bottom");
    assert_eq!(pixel(&surface, 45, 86), [255, 0, 0, 255]);
}

#[test]
fn ps_and_pdf_fixtures_agree_with_svg_anchor_placement() {
    // The same text run placed by all three producer conventions with no
    // rotation and a Start anchor renders identically.
    let svg = text_run("H", "ABeeZee", 30.0, 60.0, 50.0, TextAnchor::Start);
    let pdf = svg.clone();
    let mut ps = svg.clone();
    ps.rotation = Some(0);
    let options = RasterOptions::new(1.0).with_font(ABEEZEE);
    let svg_surface = render(&text_drawing(svg, 120.0, 100.0), &options);
    let pdf_surface = render(&text_drawing(pdf, 120.0, 100.0), &options);
    let ps_surface = render(&text_drawing(ps, 120.0, 100.0), &options);
    assert_eq!(
        svg_surface.rgba8_pixels().expect("svg pixels"),
        pdf_surface.rgba8_pixels().expect("pdf pixels")
    );
    assert_eq!(
        svg_surface.rgba8_pixels().expect("svg pixels"),
        ps_surface.rgba8_pixels().expect("ps pixels")
    );
    let a = assert_png(&svg_surface);
    let b = assert_png(&pdf_surface);
    assert_eq!(a, b, "identical surfaces encode to identical PNG bytes");
}
