//! Gradient fill rasterization tests: linear and radial gradients, units,
//! transforms, spread modes, stop/fill opacity, clipping, and loss behaviour.
#![cfg(all(feature = "raster", feature = "gradients"))]

use eikogram::raster::{rasterize, RasterOptions};
use eikogram::{
    Canvas, Color, CoordJoin, DeviceRect, Draw, DrawBody, Drawing, Fill, Gradient, GradientKind,
    GradientPoint, GradientSpread, GradientStop, GradientUnits, Item, Matrix, PathDraw,
    PathGeometry, PathPaint, Preamble, Segment, ShapeDraw, ShapeKind,
};
use eikopixel::Surface;

const RED: Color = Color::new(255, 0, 0);
const BLUE: Color = Color::new(0, 0, 255);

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

fn rect_draw(x: f64, y: f64, width: f64, height: f64, paint: PathPaint) -> Draw {
    Draw {
        paint,
        body: DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::Rect {
                x,
                y,
                width,
                height,
            },
        }),
        ..Draw::default()
    }
}

fn gradient_fill(gradient: Gradient) -> PathPaint {
    PathPaint {
        fill: Some(Fill::gradient(gradient)),
        ..PathPaint::default()
    }
}

fn red_blue_stops() -> Vec<GradientStop> {
    vec![
        GradientStop::opaque(0.0, RED),
        GradientStop::opaque(1.0, BLUE),
    ]
}

fn linear(
    units: GradientUnits,
    spread: GradientSpread,
    start: GradientPoint,
    end: GradientPoint,
) -> Gradient {
    Gradient {
        kind: GradientKind::Linear { start, end },
        units,
        spread,
        transform: None,
        stops: red_blue_stops(),
    }
}

fn at(x: f64, y: f64) -> GradientPoint {
    GradientPoint::new(x, y)
}

fn render(drawing: &Drawing) -> Surface {
    rasterize(drawing, &RasterOptions::new(1.0)).expect("faithful gradient raster")
}

fn render_rect(
    canvas_width: f64,
    canvas_height: f64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    gradient: Gradient,
) -> Surface {
    let mut drawing = Drawing::new(canvas(canvas_width, canvas_height));
    drawing.items.push(Item::Draw(rect_draw(
        x,
        y,
        width,
        height,
        gradient_fill(gradient),
    )));
    render(&drawing)
}

fn near(actual: u8, expected: i32, tolerance: i32) -> bool {
    (i32::from(actual) - expected).abs() <= tolerance
}

fn assert_color(actual: [u8; 4], expected: [i32; 4], tolerance: i32, what: &str) {
    for (channel, expected) in actual.iter().zip(expected) {
        assert!(
            near(*channel, expected, tolerance),
            "{what}: got {actual:?}, expected ~{expected:?} (tolerance {tolerance})"
        );
    }
}

/// A loss for a single gradient-filled rectangle, asserting the loss code.
fn gradient_loss(gradient: Gradient) -> String {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        10.0,
        gradient_fill(gradient.clone()),
    )));
    let report = match rasterize(&drawing, &RasterOptions::new(1.0)) {
        Ok(_) => panic!("gradient {gradient:?} unexpectedly rendered"),
        Err(report) => report,
    };
    assert_eq!(report.entries().len(), 1, "one loss per gradient: {report}");
    assert_eq!(report.entries()[0].code, "gradient-fill");
    assert!(!report.entries()[0].detail.is_empty());
    report.entries()[0].detail.clone()
}

#[test]
fn linear_horizontal_gradient_interpolates_and_pads() {
    let surface = render_rect(
        12.0,
        6.0,
        0.0,
        0.0,
        10.0,
        6.0,
        linear(
            GradientUnits::UserSpaceOnUse,
            GradientSpread::Pad,
            at(0.0, 0.0),
            at(5.0, 0.0),
        ),
    );
    // Pixel (2, 3) has centre (2.5, 3.5): t = 2.5 / 5 = 0.5.
    assert_color(pixel(&surface, 2, 3), [128, 0, 128, 255], 2, "midpoint");
    // Pixel (0, 3) has centre (0.5, 3.5): t = 0.1.
    let near_start = pixel(&surface, 0, 3);
    assert_color(near_start, [230, 0, 26, 255], 3, "near start");
    // Pixel (4, 3) has centre (4.5, 3.5): t = 0.9.
    let near_end = pixel(&surface, 4, 3);
    assert_color(near_end, [26, 0, 230, 255], 3, "near end");
    // Beyond the axis (t = 1.5), Pad holds the last stop colour.
    assert_color(pixel(&surface, 7, 3), [0, 0, 255, 255], 0, "padded end");
    // The vertical axis does not vary: every row has the same midpoint.
    assert_color(pixel(&surface, 2, 0), [128, 0, 128, 255], 2, "top row");
    assert_color(pixel(&surface, 2, 5), [128, 0, 128, 255], 2, "bottom row");
    // Outside the filled rectangle.
    assert_color(pixel(&surface, 10, 3), [0, 0, 0, 0], 0, "outside rect");
}

#[test]
fn linear_vertical_gradient_interpolates_and_pads() {
    let surface = render_rect(
        6.0,
        10.0,
        0.0,
        0.0,
        6.0,
        10.0,
        linear(
            GradientUnits::UserSpaceOnUse,
            GradientSpread::Pad,
            at(0.0, 0.0),
            at(0.0, 5.0),
        ),
    );
    // Pixel (3, 2) has centre (3.5, 2.5): t = 0.5.
    assert_color(pixel(&surface, 3, 2), [128, 0, 128, 255], 2, "midpoint");
    // The horizontal axis does not vary.
    assert_color(pixel(&surface, 0, 2), [128, 0, 128, 255], 2, "left column");
    assert_color(pixel(&surface, 5, 2), [128, 0, 128, 255], 2, "right column");
    // Pixel (3, 0) has centre (3.5, 0.5): t = 0.1 (red-dominant).
    let near_start = pixel(&surface, 3, 0);
    assert_color(near_start, [230, 0, 26, 255], 3, "near start");
    // Beyond y = 5, Pad holds the last stop colour.
    assert_color(pixel(&surface, 3, 7), [0, 0, 255, 255], 0, "padded end");
}

#[test]
fn object_bounding_box_maps_fractions_over_the_shape_bounds() {
    // A 5x5 rect at (4, 4) with a unit-box horizontal axis maps the gradient
    // from x = 4 to x = 9.
    let surface = render_rect(
        12.0,
        12.0,
        4.0,
        4.0,
        5.0,
        5.0,
        linear(
            GradientUnits::ObjectBoundingBox,
            GradientSpread::Pad,
            at(0.0, 0.0),
            at(1.0, 0.0),
        ),
    );
    // Pixel (6, 6) has centre (6.5, 6.5): box fraction (6.5 - 4) / 5 = 0.5.
    assert_color(
        pixel(&surface, 6, 6),
        [128, 0, 128, 255],
        2,
        "bbox midpoint",
    );
    // Pixel (4, 4) has centre (4.5, 4.5): fraction 0.1 (red-dominant).
    assert_color(pixel(&surface, 4, 4), [230, 0, 26, 255], 3, "bbox start");
    // Pixel (8, 8) has centre (8.5, 8.5): fraction 0.9 (blue-dominant).
    assert_color(pixel(&surface, 8, 8), [26, 0, 230, 255], 3, "bbox end");
    // Outside the shape.
    assert_color(pixel(&surface, 3, 4), [0, 0, 0, 0], 0, "outside rect");

    // UserSpaceOnUse coordinates are not remapped to the box: the axis
    // (0, 0) -> (5, 0) lies entirely left of the rect at x = 4..9, so Pad
    // holds the last stop colour across the shape.
    let user_space = render_rect(
        12.0,
        12.0,
        4.0,
        4.0,
        5.0,
        5.0,
        linear(
            GradientUnits::UserSpaceOnUse,
            GradientSpread::Pad,
            at(0.0, 0.0),
            at(5.0, 0.0),
        ),
    );
    // Pixel (4, 4) centre x = 4.5: t = 0.9 (still blue-dominant, unlike the
    // bounding-box case where the same pixel is near the start of the axis).
    let start = pixel(&user_space, 4, 4);
    assert!(
        start[2] > 180 && start[0] < 80,
        "user-space start: {start:?}"
    );
    assert_color(
        pixel(&user_space, 6, 6),
        [0, 0, 255, 255],
        0,
        "user-space padded",
    );

    // The equivalent UserSpaceOnUse axis (4, 0) -> (9, 0) reproduces the
    // bounding-box gradient at the same pixels.
    let equivalent = render_rect(
        12.0,
        12.0,
        4.0,
        4.0,
        5.0,
        5.0,
        linear(
            GradientUnits::UserSpaceOnUse,
            GradientSpread::Pad,
            at(4.0, 0.0),
            at(9.0, 0.0),
        ),
    );
    assert_color(
        pixel(&equivalent, 6, 6),
        [128, 0, 128, 255],
        2,
        "equivalent user-space midpoint",
    );
}

#[test]
fn gradient_transform_moves_the_gradient_geometry() {
    // In UserSpaceOnUse units the transform applies directly to the axis:
    // translating (0, 0) -> (5, 0) by +1 in x gives (1, 0) -> (6, 0), so
    // pixel (3, 2) (centre x = 3.5) is the midpoint.
    let mut gradient = linear(
        GradientUnits::UserSpaceOnUse,
        GradientSpread::Pad,
        at(0.0, 0.0),
        at(5.0, 0.0),
    );
    gradient.transform = Some(Matrix {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        dx: 1.0,
        dy: 0.0,
    });
    let surface = render_rect(12.0, 4.0, 0.0, 0.0, 10.0, 4.0, gradient);
    assert_color(
        pixel(&surface, 3, 2),
        [128, 0, 128, 255],
        2,
        "translated midpoint",
    );
    // Pixel (0, 2) centre x = 0.5 is before the translated axis: red.
    let before = pixel(&surface, 0, 2);
    assert!(
        before[0] > 235 && before[2] < 20,
        "before translated axis: {before:?}"
    );
    // Pixel (8, 2) centre x = 8.5 is past the translated axis: blue.
    assert_color(
        pixel(&surface, 8, 2),
        [0, 0, 255, 255],
        0,
        "after translated axis",
    );

    // In ObjectBoundingBox units the transform applies before the box
    // mapping: axis (0, 0) -> (0.5, 0) translated by +0.5 in bounding-box
    // units becomes (0.5, 0) -> (1, 0), i.e. x = 5..10 on a 10-wide rect.
    let mut boxed = linear(
        GradientUnits::ObjectBoundingBox,
        GradientSpread::Pad,
        at(0.0, 0.0),
        at(0.5, 0.0),
    );
    boxed.transform = Some(Matrix {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        dx: 0.5,
        dy: 0.0,
    });
    let surface = render_rect(10.0, 4.0, 0.0, 0.0, 10.0, 4.0, boxed);
    // Pixel (7, 2) centre x = 7.5: fraction (7.5 - 5) / 5 = 0.5.
    assert_color(
        pixel(&surface, 7, 2),
        [128, 0, 128, 255],
        2,
        "bbox-transformed midpoint",
    );
    // Pixel (2, 2) centre x = 2.5 is before the transformed axis: red.
    let before = pixel(&surface, 2, 2);
    assert!(
        before[0] > 235 && before[2] < 20,
        "before bbox-transformed axis: {before:?}"
    );
}

#[test]
fn spread_modes_pad_reflect_repeat() {
    let draw = |spread: GradientSpread| {
        render_rect(
            10.0,
            4.0,
            0.0,
            0.0,
            10.0,
            4.0,
            linear(
                GradientUnits::UserSpaceOnUse,
                spread,
                at(0.0, 0.0),
                at(2.0, 0.0),
            ),
        )
    };

    // Pixel (1, 1) centre x = 1.5: t = 0.75 inside the axis for every spread.
    let pad = draw(GradientSpread::Pad);
    assert_color(pixel(&pad, 1, 1), [64, 0, 191, 255], 2, "pad in-range");
    // Pixel (2, 1) centre x = 2.5: t = 1.25 past the axis; Pad holds blue.
    assert_color(pixel(&pad, 2, 1), [0, 0, 255, 255], 0, "pad past axis");
    assert_color(pixel(&pad, 5, 1), [0, 0, 255, 255], 0, "pad far past axis");

    // Reflect mirrors the ramp: t = 1.25 reflects to 0.75 (blue-dominant).
    let reflect = draw(GradientSpread::Reflect);
    assert_color(
        pixel(&reflect, 1, 1),
        [64, 0, 191, 255],
        2,
        "reflect in-range",
    );
    assert_color(
        pixel(&reflect, 2, 1),
        [64, 0, 191, 255],
        2,
        "reflect at t=1.25",
    );
    // t = 1.75 reflects to 0.25 (red-dominant).
    assert_color(
        pixel(&reflect, 3, 1),
        [191, 0, 64, 255],
        2,
        "reflect at t=1.75",
    );

    // Repeat tiles the ramp: t = 1.25 repeats as 0.25 (red-dominant).
    let repeat = draw(GradientSpread::Repeat);
    assert_color(
        pixel(&repeat, 1, 1),
        [64, 0, 191, 255],
        2,
        "repeat in-range",
    );
    assert_color(
        pixel(&repeat, 2, 1),
        [191, 0, 64, 255],
        2,
        "repeat at t=1.25",
    );
    // t = 1.75 repeats as 0.75 (blue-dominant).
    assert_color(
        pixel(&repeat, 3, 1),
        [64, 0, 191, 255],
        2,
        "repeat at t=1.75",
    );
}

#[test]
fn all_spread_modes_apply_to_radial_gradients() {
    let radial = |spread: GradientSpread| Gradient {
        kind: GradientKind::Radial {
            center: at(2.0, 2.0),
            radius: 1.0,
            focal: None,
            focal_radius: None,
        },
        units: GradientUnits::UserSpaceOnUse,
        spread,
        transform: None,
        stops: red_blue_stops(),
    };
    // A rect to the right of the circle: the pixel at (7, 2) has centre
    // (7.5, 2.5), distance ~5.5 from the centre (2, 2), t = 5.5 > 1.
    let pad = render_rect(10.0, 4.0, 0.0, 0.0, 10.0, 4.0, radial(GradientSpread::Pad));
    assert_color(pixel(&pad, 7, 2), [0, 0, 255, 255], 0, "radial pad");
    let reflect = render_rect(
        10.0,
        4.0,
        0.0,
        0.0,
        10.0,
        4.0,
        radial(GradientSpread::Reflect),
    );
    let repeated = render_rect(
        10.0,
        4.0,
        0.0,
        0.0,
        10.0,
        4.0,
        radial(GradientSpread::Repeat),
    );
    let reflect_pixel = pixel(&reflect, 7, 2);
    let repeat_pixel = pixel(&repeated, 7, 2);
    // Both vary beyond the circle (not padded blue), and they differ because
    // the reflected and repeated ramps sample different fractions.
    assert!(
        reflect_pixel[0] != 0 || reflect_pixel[2] != 255,
        "radial reflect past the circle: {reflect_pixel:?}"
    );
    assert!(
        repeat_pixel[0] != 0 || repeat_pixel[2] != 255,
        "radial repeat past the circle: {repeat_pixel:?}"
    );
    assert_ne!(
        (reflect_pixel[0], reflect_pixel[2]),
        (repeat_pixel[0], repeat_pixel[2]),
        "radial reflect and repeat sample different fractions"
    );
}

#[test]
fn stop_alpha_and_fill_opacity_multiply() {
    // Stop alpha interpolates between the stops: an opaque red stop and a
    // transparent red stop midpoint to half-opaque red.
    let mut fading = Gradient {
        kind: GradientKind::Linear {
            start: at(0.0, 0.0),
            end: at(5.0, 0.0),
        },
        units: GradientUnits::UserSpaceOnUse,
        spread: GradientSpread::Pad,
        transform: None,
        stops: vec![
            GradientStop::new(0.0, RED, 1.0),
            GradientStop::new(1.0, RED, 0.0),
        ],
    };
    let surface = render_rect(10.0, 4.0, 0.0, 0.0, 10.0, 4.0, fading.clone());
    assert_color(
        pixel(&surface, 2, 2),
        [255, 0, 0, 128],
        2,
        "stop alpha midpoint",
    );

    // Fill opacity multiplies the stop alpha.
    let mut drawing = Drawing::new(canvas(10.0, 4.0));
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        4.0,
        PathPaint {
            fill: Some(Fill::gradient(fading.clone()).with_opacity(0.5)),
            ..PathPaint::default()
        },
    )));
    let surface = render(&drawing);
    assert_color(pixel(&surface, 2, 2), [255, 0, 0, 64], 2, "fill opacity");

    // The run opacity multiplies the fill opacity too.
    let mut drawing = Drawing::new(canvas(10.0, 4.0));
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        4.0,
        PathPaint {
            fill: Some(Fill::gradient(fading.clone()).with_opacity(0.5)),
            opacity: 0.5,
            ..PathPaint::default()
        },
    )));
    let surface = render(&drawing);
    assert_color(pixel(&surface, 2, 2), [255, 0, 0, 32], 2, "run opacity");

    // A two-colour gradient with translucent stops and fill opacity.
    fading.stops = vec![
        GradientStop::new(0.0, RED, 1.0),
        GradientStop::new(1.0, BLUE, 0.5),
    ];
    let mut drawing = Drawing::new(canvas(10.0, 4.0));
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        4.0,
        PathPaint {
            fill: Some(Fill::gradient(fading).with_opacity(0.5)),
            ..PathPaint::default()
        },
    )));
    let surface = render(&drawing);
    // Midpoint straight colour (128, 0, 128); alpha = 0.5 * (1.0 + 0.5) / 2.
    assert_color(
        pixel(&surface, 2, 2),
        [128, 0, 128, 96],
        2,
        "stop alpha and fill opacity",
    );
}

#[test]
fn radial_centred_gradient_renders_rings() {
    let gradient = Gradient {
        kind: GradientKind::Radial {
            center: at(5.0, 5.0),
            radius: 5.0,
            focal: None,
            focal_radius: None,
        },
        units: GradientUnits::UserSpaceOnUse,
        spread: GradientSpread::Pad,
        transform: None,
        stops: red_blue_stops(),
    };
    let surface = render_rect(10.0, 10.0, 0.0, 0.0, 10.0, 10.0, gradient);

    // Pixel (5, 5) centre (5.5, 5.5) sits 0.71 from the centre: red-dominant.
    let centre = pixel(&surface, 5, 5);
    assert!(
        centre[0] > 200 && centre[2] < 60,
        "radial centre: {centre:?}"
    );
    // Pixel (2, 5) centre (2.5, 5.5) sits ~2.55 from the centre: t ~ 0.51.
    assert_color(
        pixel(&surface, 2, 5),
        [125, 0, 130, 255],
        6,
        "radial midpoint",
    );
    // The corner (0, 0) centre (0.5, 0.5) is outside the radius: Pad blue.
    assert_color(pixel(&surface, 0, 0), [0, 0, 255, 255], 0, "radial padded");
}

#[test]
fn object_bounding_box_radial_renders_ellipses_on_a_non_square_box() {
    let gradient = Gradient {
        kind: GradientKind::Radial {
            center: at(0.5, 0.5),
            radius: 0.5,
            focal: None,
            focal_radius: None,
        },
        units: GradientUnits::ObjectBoundingBox,
        spread: GradientSpread::Pad,
        transform: None,
        stops: red_blue_stops(),
    };
    // A 10x5 rect: the unit circle maps to an ellipse with rx = 5, ry = 2.5.
    let surface = render_rect(10.0, 6.0, 0.0, 0.0, 10.0, 5.0, gradient);

    // Pixel (5, 2) centre (5.5, 2.5) is ~0.05 in box units from the centre.
    let centre_row = pixel(&surface, 5, 2);
    assert!(
        centre_row[0] > 200 && centre_row[2] < 60,
        "ellipse centre: {centre_row:?}"
    );
    // Pixel (5, 0) centre (5.5, 0.5) is 0.4 box units vertically from the
    // centre (t ~ 0.8): blue-dominant. A circular pixel-space gradient of
    // radius 5 would put this pixel at t ~ 0.4 (purple), so the ellipse
    // mapping is observable here.
    let top = pixel(&surface, 5, 0);
    assert!(
        top[2] > 170 && top[0] < 100,
        "ellipse vertical extent: {top:?}"
    );
    // Along the horizontal axis the ellipse reaches the rect edge: pixel
    // (0, 2) centre (0.5, 2.5) is 0.45 box units from the centre (t ~ 0.9).
    let left = pixel(&surface, 0, 2);
    assert!(
        left[2] > 190 && left[0] < 70,
        "ellipse horizontal extent: {left:?}"
    );
}

#[test]
fn radial_offset_focal_point_shifts_the_rings() {
    let make = |focal: Option<GradientPoint>| Gradient {
        kind: GradientKind::Radial {
            center: at(5.0, 5.0),
            radius: 5.0,
            focal,
            focal_radius: None,
        },
        units: GradientUnits::UserSpaceOnUse,
        spread: GradientSpread::Pad,
        transform: None,
        stops: red_blue_stops(),
    };
    let centred = render_rect(10.0, 10.0, 0.0, 0.0, 10.0, 10.0, make(None));
    let focused = render_rect(10.0, 10.0, 0.0, 0.0, 10.0, 10.0, make(Some(at(2.5, 5.0))));

    // Near the focal point the focused gradient is closer to the 0% stop than
    // the centred gradient at the same pixel.
    let focused_near = pixel(&focused, 2, 5);
    let centred_near = pixel(&centred, 2, 5);
    assert!(
        focused_near[0] > 200 && focused_near[2] < 60,
        "offset focal near the focal point: {focused_near:?}"
    );
    assert!(
        focused_near[0] > centred_near[0] + 40,
        "focal point pulls the 0% stop towards it: {focused_near:?} vs {centred_near:?}"
    );
    // On the far side of the outer circle the focused gradient is further
    // along the ramp (more blue) than the centred one.
    let focused_far = pixel(&focused, 7, 5);
    let centred_far = pixel(&centred, 7, 5);
    assert!(
        focused_far[2] > centred_far[2] + 20,
        "offset focal pushes the far side towards blue: {focused_far:?} vs {centred_far:?}"
    );
    // The corner remains padded blue.
    assert_color(
        pixel(&focused, 0, 0),
        [0, 0, 255, 255],
        0,
        "offset focal padded",
    );
}

#[test]
fn radial_focal_radius_renders_a_concentric_inner_circle() {
    let gradient = Gradient {
        kind: GradientKind::Radial {
            center: at(6.0, 6.0),
            radius: 5.0,
            focal: Some(at(6.0, 6.0)),
            focal_radius: Some(2.0),
        },
        units: GradientUnits::UserSpaceOnUse,
        spread: GradientSpread::Pad,
        transform: None,
        stops: red_blue_stops(),
    };
    let surface = render_rect(12.0, 12.0, 0.0, 0.0, 12.0, 12.0, gradient);

    // Inside the focal circle (distance 0.71 < 2) the 0% stop dominates.
    let inner = pixel(&surface, 6, 6);
    assert!(
        inner[0] > 220 && inner[2] < 40,
        "focal circle centre: {inner:?}"
    );
    // Halfway between the focal circle and the outer circle.
    // Pixel (6, 2) centre (6.5, 2.5): distance ~3.53, t = (3.53 - 2) / 3 ~ 0.51.
    let middle = pixel(&surface, 6, 2);
    assert!(
        (100..=160).contains(&middle[0]) && (100..=160).contains(&middle[2]),
        "focal-radius midpoint: {middle:?}"
    );
    // Outside the outer circle.
    assert_color(
        pixel(&surface, 0, 0),
        [0, 0, 255, 255],
        0,
        "focal-radius padded",
    );
}

#[test]
fn gradient_respects_clips_and_group_transforms() {
    // A clip rectangle bounds the gradient fill.
    let mut clipped = Drawing::new(canvas(12.0, 6.0));
    clipped.items.push(Item::StatePush);
    clipped.items.push(Item::ClipRectangle(DeviceRect {
        left: 0,
        top: 0,
        right: 3,
        bottom: 6,
    }));
    clipped.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        6.0,
        gradient_fill(linear(
            GradientUnits::UserSpaceOnUse,
            GradientSpread::Pad,
            at(0.0, 0.0),
            at(5.0, 0.0),
        )),
    )));
    clipped.items.push(Item::StatePop);
    let surface = render(&clipped);
    assert_color(
        pixel(&surface, 2, 2),
        [128, 0, 128, 255],
        2,
        "clipped midpoint",
    );
    assert_color(pixel(&surface, 0, 2), [230, 0, 26, 255], 3, "clipped start");
    // Narrower than the shape: everything at x >= 3 is clipped away.
    assert_color(
        pixel(&surface, 4, 2),
        [0, 0, 0, 0],
        0,
        "clipped past the clip",
    );
    assert_color(pixel(&surface, 8, 2), [0, 0, 0, 0], 0, "clipped far side");

    // A transform group moves the shape and the gradient together: the
    // bounding-box axis still spans the shape.
    let mut grouped = Drawing::new(canvas(12.0, 12.0));
    grouped.items.push(Item::GroupOpen {
        transform: Matrix {
            m11: 1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            dx: 2.0,
            dy: 1.0,
        },
    });
    grouped.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        5.0,
        5.0,
        gradient_fill(linear(
            GradientUnits::ObjectBoundingBox,
            GradientSpread::Pad,
            at(0.0, 0.0),
            at(1.0, 0.0),
        )),
    )));
    grouped.items.push(Item::GroupClose);
    let surface = render(&grouped);
    // Pixel (4, 3) centre (4.5, 3.5) maps to group space (2.5, 2.5): t = 0.5.
    assert_color(
        pixel(&surface, 4, 3),
        [128, 0, 128, 255],
        2,
        "grouped midpoint",
    );
    // Pixel (2, 1) centre (2.5, 1.5) maps to group space (0.5, 0.5): t = 0.1.
    assert_color(pixel(&surface, 2, 1), [230, 0, 26, 255], 3, "grouped start");
    // Outside the transformed shape.
    assert_color(
        pixel(&surface, 1, 1),
        [0, 0, 0, 0],
        0,
        "outside grouped rect",
    );
    assert_color(pixel(&surface, 4, 0), [0, 0, 0, 0], 0, "above grouped rect");
}

#[test]
fn single_stop_gradient_is_a_solid_colour() {
    let solid = |alpha: f32| Gradient {
        kind: GradientKind::Linear {
            start: at(0.0, 0.0),
            end: at(1.0, 0.0),
        },
        units: GradientUnits::ObjectBoundingBox,
        spread: GradientSpread::Pad,
        transform: None,
        stops: vec![GradientStop::new(0.25, RED, alpha)],
    };
    let surface = render_rect(6.0, 4.0, 1.0, 1.0, 4.0, 2.0, solid(1.0));
    assert_color(pixel(&surface, 2, 2), [255, 0, 0, 255], 0, "single stop");
    assert_color(
        pixel(&surface, 4, 2),
        [255, 0, 0, 255],
        0,
        "single stop right",
    );
    assert_color(
        pixel(&surface, 0, 0),
        [0, 0, 0, 0],
        0,
        "outside single stop",
    );

    // The stop alpha scales the solid colour like any stop.
    let surface = render_rect(6.0, 4.0, 1.0, 1.0, 4.0, 2.0, solid(0.5));
    assert_color(
        pixel(&surface, 2, 2),
        [255, 0, 0, 128],
        2,
        "single stop alpha",
    );

    // A single stop is solid even when the geometry is degenerate.
    let degenerate = Gradient {
        kind: GradientKind::Radial {
            center: at(0.5, 0.5),
            radius: 0.0,
            focal: None,
            focal_radius: None,
        },
        units: GradientUnits::ObjectBoundingBox,
        spread: GradientSpread::Pad,
        transform: None,
        stops: vec![GradientStop::opaque(0.0, BLUE)],
    };
    let surface = render_rect(6.0, 4.0, 1.0, 1.0, 4.0, 2.0, degenerate);
    assert_color(
        pixel(&surface, 2, 2),
        [0, 0, 255, 255],
        0,
        "degenerate single stop",
    );
}

#[test]
fn degenerate_linear_axis_is_a_deterministic_solid_colour() {
    let collapsed = |spread: GradientSpread| Gradient {
        kind: GradientKind::Linear {
            start: at(1.0, 1.0),
            end: at(1.0, 1.0),
        },
        units: GradientUnits::UserSpaceOnUse,
        spread,
        transform: None,
        stops: red_blue_stops(),
    };
    // Pad uses the last stop colour.
    let surface = render_rect(4.0, 4.0, 0.0, 0.0, 4.0, 4.0, collapsed(GradientSpread::Pad));
    assert_color(pixel(&surface, 2, 2), [0, 0, 255, 255], 0, "collapsed pad");
    // Reflect/Repeat use the average stop colour.
    let surface = render_rect(
        4.0,
        4.0,
        0.0,
        0.0,
        4.0,
        4.0,
        collapsed(GradientSpread::Reflect),
    );
    assert_color(
        pixel(&surface, 2, 2),
        [128, 0, 128, 255],
        2,
        "collapsed reflect",
    );
}

#[test]
fn object_bounding_box_gradient_on_a_zero_extent_path_paints_nothing() {
    // A path whose geometry has no extent has no fillable area; the
    // bounding-box mapping paints nothing rather than dividing by zero.
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    geometry.push(Segment::MoveTo { x: 2.0, y: 2.0 });
    geometry.push(Segment::MoveTo { x: 2.0, y: 2.0 });
    let mut drawing = Drawing::new(canvas(4.0, 4.0));
    drawing.items.push(Item::Draw(Draw {
        paint: gradient_fill(linear(
            GradientUnits::ObjectBoundingBox,
            GradientSpread::Pad,
            at(0.0, 0.0),
            at(1.0, 0.0),
        )),
        body: DrawBody::Path(PathDraw {
            geometry,
            program: None,
        }),
        ..Draw::default()
    }));
    let surface = render(&drawing);
    for y in 0..4 {
        for x in 0..4 {
            assert_color(pixel(&surface, x, y), [0, 0, 0, 0], 0, "zero-extent path");
        }
    }
}

#[test]
fn empty_stops_are_a_loud_loss() {
    let detail = gradient_loss(Gradient {
        kind: GradientKind::Linear {
            start: at(0.0, 0.0),
            end: at(1.0, 0.0),
        },
        units: GradientUnits::ObjectBoundingBox,
        spread: GradientSpread::Pad,
        transform: None,
        stops: Vec::new(),
    });
    assert!(detail.contains("stop"), "empty stops detail: {detail}");
}

#[test]
fn invalid_radial_geometry_is_a_loud_loss() {
    let radial = |center: GradientPoint,
                  radius: f64,
                  focal: Option<GradientPoint>,
                  focal_radius: Option<f64>| Gradient {
        kind: GradientKind::Radial {
            center,
            radius,
            focal,
            focal_radius,
        },
        units: GradientUnits::UserSpaceOnUse,
        spread: GradientSpread::Pad,
        transform: None,
        stops: red_blue_stops(),
    };
    let detail = gradient_loss(radial(at(5.0, 5.0), 0.0, None, None));
    assert!(detail.contains("radius"), "zero radius detail: {detail}");
    let detail = gradient_loss(radial(at(5.0, 5.0), -2.0, None, None));
    assert!(
        detail.contains("radius"),
        "negative radius detail: {detail}"
    );
    let detail = gradient_loss(radial(at(5.0, 5.0), 4.0, Some(at(5.0, 5.0)), Some(-1.0)));
    assert!(
        detail.contains("focal radius"),
        "negative focal radius detail: {detail}"
    );
    // Coincident circles with equal radii have no interpolation span.
    let detail = gradient_loss(radial(at(5.0, 5.0), 4.0, Some(at(5.0, 5.0)), Some(4.0)));
    assert!(
        detail.contains("coincides"),
        "coincident circles detail: {detail}"
    );
}

#[test]
fn non_finite_gradient_values_are_a_loud_loss() {
    // Non-finite geometry.
    let mut gradient = linear(
        GradientUnits::UserSpaceOnUse,
        GradientSpread::Pad,
        at(f64::NAN, 0.0),
        at(1.0, 0.0),
    );
    let detail = gradient_loss(gradient.clone());
    assert!(detail.contains("finite"), "NaN start detail: {detail}");

    gradient.kind = GradientKind::Linear {
        start: at(0.0, 0.0),
        end: at(f64::INFINITY, 0.0),
    };
    let detail = gradient_loss(gradient.clone());
    assert!(detail.contains("finite"), "infinite end detail: {detail}");

    gradient.kind = GradientKind::Linear {
        start: at(0.0, 0.0),
        end: at(1.0, 0.0),
    };
    gradient.kind = GradientKind::Radial {
        center: at(0.5, 0.5),
        radius: f64::NAN,
        focal: None,
        focal_radius: None,
    };
    let detail = gradient_loss(gradient.clone());
    assert!(detail.contains("finite"), "NaN radius detail: {detail}");

    // Non-finite stop offset.
    gradient.kind = GradientKind::Linear {
        start: at(0.0, 0.0),
        end: at(1.0, 0.0),
    };
    gradient.stops = vec![
        GradientStop::opaque(f64::NAN, RED),
        GradientStop::opaque(1.0, BLUE),
    ];
    let detail = gradient_loss(gradient.clone());
    assert!(detail.contains("offset"), "NaN offset detail: {detail}");

    // Non-finite stop alpha.
    gradient.stops = vec![
        GradientStop::new(0.0, RED, f32::NAN),
        GradientStop::opaque(1.0, BLUE),
    ];
    let detail = gradient_loss(gradient.clone());
    assert!(detail.contains("alpha"), "NaN alpha detail: {detail}");

    // Non-finite transform.
    gradient.stops = red_blue_stops();
    gradient.transform = Some(Matrix {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        dx: f64::INFINITY,
        dy: 0.0,
    });
    let detail = gradient_loss(gradient.clone());
    assert!(
        detail.contains("transform"),
        "infinite transform detail: {detail}"
    );

    // Non-invertible transform.
    gradient.transform = Some(Matrix {
        m11: 0.0,
        m12: 0.0,
        m21: 0.0,
        m22: 0.0,
        dx: 0.0,
        dy: 0.0,
    });
    let detail = gradient_loss(gradient);
    assert!(
        detail.contains("invertible"),
        "singular transform detail: {detail}"
    );
}
