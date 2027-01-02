//! Model-level rasterization tests: fills, strokes, transforms, clips,
//! scale, alpha/background, and the loss report.
#![cfg(feature = "raster")]

use eikogram::raster::{rasterize, RasterOptions};
use eikogram::{
    ArcForm, ArcKind, BareRect, Canvas, ClipDef, ClipShape, Color, CoordJoin, DevicePoint,
    DeviceRect, Draw, DrawBody, Drawing, Fill, FillStyle, HatchPatternDef, HatchStyle,
    ImageArrangement, ImageDraw, Item, LineCap, LineJoin, Matrix, PathDraw, PathGeometry,
    PathPaint, PathProgram, Preamble, Raster, RasterFormat, RasterPatternDef, Segment, ShapeDraw,
    ShapeKind, Stroke, Width,
};
use eikopixel::Surface;

const RED: Color = Color::new(255, 0, 0);
const GREEN: Color = Color::new(0, 255, 0);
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

fn paint(fill: Option<Fill>, stroke: Option<Stroke>) -> PathPaint {
    PathPaint {
        fill,
        stroke,
        clip: None,
        stroke_from_fill: false,
        #[cfg(feature = "gradients")]
        opacity: 1.0,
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

#[test]
fn rect_fill_lands_on_the_expected_pixels() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(rect_draw(
        2.0,
        3.0,
        4.0,
        2.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!((surface.width, surface.height), (10, 10));
    assert_eq!(surface.stride, 40);
    assert_eq!(pixel(&surface, 2, 3), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 5, 4), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 1, 3), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 6, 4), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 2, 2), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 2, 5), [0, 0, 0, 0]);
}

#[test]
fn path_fill_closes_open_contours() {
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    geometry.push(Segment::MoveTo { x: 2.0, y: 2.0 });
    geometry.push(Segment::LineTo { x: 8.0, y: 2.0 });
    geometry.push(Segment::LineTo { x: 5.0, y: 8.0 });
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(Some(Fill::solid(BLUE)), None),
        body: DrawBody::Path(PathDraw {
            geometry,
            program: None,
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 5, 3), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 5, 5), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 2, 7), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 8, 7), [0, 0, 0, 0]);
}

#[test]
fn ellipse_renders_a_disc() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(Some(Fill::solid(GREEN)), None),
        body: DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::Ellipse {
                cx: 5.0,
                cy: 5.0,
                rx: 4.0,
                ry: 4.0,
            },
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 5, 5), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 9, 9), [0, 0, 0, 0]);
}

#[test]
fn stroke_width_cap_and_join_render() {
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    geometry.push(Segment::MoveTo { x: 2.0, y: 5.0 });
    geometry.push(Segment::LineTo { x: 8.0, y: 5.0 });
    let stroke = |cap: LineCap| Stroke::Solid {
        color: GREEN,
        width: Width::Scaled(2.0),
        dash: None,
        cap: Some(cap),
        join: Some(LineJoin::Miter { limit: 4.0 }),
        #[cfg(feature = "gradients")]
        opacity: 1.0,
    };

    let mut butt = Drawing::new(canvas(10.0, 10.0));
    butt.items.push(Item::Draw(Draw {
        paint: paint(None, Some(stroke(LineCap::Butt))),
        body: DrawBody::Path(PathDraw {
            geometry: geometry.clone(),
            program: None,
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&butt, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 5, 4), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 5, 5), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 5, 3), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 5, 6), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 1, 5), [0, 0, 0, 0]);

    let mut round = Drawing::new(canvas(10.0, 10.0));
    round.items.push(Item::Draw(Draw {
        paint: paint(None, Some(stroke(LineCap::Round))),
        body: DrawBody::Path(PathDraw {
            geometry,
            program: None,
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&round, &RasterOptions::new(1.0)).expect("faithful raster");
    // The round cap extends one unit past the endpoint (2, 5): (1, 5) is covered.
    let cap = pixel(&surface, 1, 5);
    assert_eq!(cap[1], 255);
    assert!(cap[3] > 200, "round cap coverage: {cap:?}");
    // ... and not further left than the cap radius.
    assert_eq!(pixel(&surface, 0, 5), [0, 0, 0, 0]);
}

#[test]
fn transform_groups_and_state_pops_restore_the_ctm() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::GroupOpen {
        transform: Matrix {
            m11: 1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            dx: 3.0,
            dy: 1.0,
        },
    });
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        2.0,
        2.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    drawing.items.push(Item::GroupClose);
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        1.0,
        1.0,
        paint(Some(Fill::solid(BLUE)), None),
    )));

    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 3, 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 4, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 0, 1), [0, 0, 0, 0]);
    // The second rect is drawn after GroupClose, back at the origin.
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 3, 0), [0, 0, 0, 0]);
}

#[test]
fn scale_matrix_and_preamble_apply() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.canvas.preamble = Preamble { tx: 1.0, ty: 1.0 };
    drawing.items.push(Item::GroupOpen {
        transform: Matrix {
            m11: 2.0,
            m12: 0.0,
            m21: 0.0,
            m22: 2.0,
            dx: 0.0,
            dy: 0.0,
        },
    });
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        1.0,
        1.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    drawing.items.push(Item::GroupClose);
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    // preamble (1, 1) then scale 2 => [1, 3) x [1, 3).
    assert_eq!(pixel(&surface, 1, 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 3), [0, 0, 0, 0]);
}

#[test]
fn raster_scale_sizes_the_surface() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(rect_draw(
        1.0,
        1.0,
        2.0,
        2.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(2.0)).expect("faithful raster");
    assert_eq!((surface.width, surface.height), (20, 20));
    assert_eq!(pixel(&surface, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 1, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 6, 6), [0, 0, 0, 0]);
}

#[test]
fn background_and_alpha() {
    let drawing = Drawing::new(canvas(4.0, 4.0));

    let transparent = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&transparent, 0, 0), [0, 0, 0, 0]);

    let opaque = rasterize(
        &drawing,
        &RasterOptions::new(1.0).with_background([10, 20, 30, 255]),
    )
    .expect("faithful raster");
    assert_eq!(pixel(&opaque, 3, 3), [10, 20, 30, 255]);

    // A straight-alpha background keeps its alpha on untouched pixels.
    let translucent = rasterize(
        &drawing,
        &RasterOptions::new(1.0).with_background([0, 0, 255, 128]),
    )
    .expect("faithful raster");
    assert_eq!(pixel(&translucent, 0, 0), [0, 0, 255, 128]);

    // A painted shape over a translucent background stays opaque.
    let mut overlay = Drawing::new(canvas(4.0, 4.0));
    overlay.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        2.0,
        2.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    let composite = rasterize(
        &overlay,
        &RasterOptions::new(1.0).with_background([0, 0, 255, 128]),
    )
    .expect("faithful raster");
    assert_eq!(pixel(&composite, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&composite, 3, 3), [0, 0, 255, 128]);
}

#[test]
fn clip_bracket_clips_the_run() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        clip_bracket: Some(DeviceRect {
            left: 2,
            top: 2,
            right: 6,
            bottom: 6,
        }),
        ..rect_draw(0.0, 0.0, 10.0, 10.0, paint(Some(Fill::solid(RED)), None))
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 3, 3), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 1, 3), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 6, 3), [0, 0, 0, 0]);
}

#[test]
fn clip_rectangle_is_restored_by_state_pop() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::StatePush);
    drawing.items.push(Item::ClipRectangle(DeviceRect {
        left: 2,
        top: 2,
        right: 6,
        bottom: 6,
    }));
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        10.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    drawing.items.push(Item::StatePop);
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        1.0,
        1.0,
        paint(Some(Fill::solid(BLUE)), None),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 3, 3), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 8, 8), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 255, 255]);
}

#[test]
fn defined_clip_reference_clips_the_paint() {
    let mut clip_geometry = PathGeometry::new(CoordJoin::Tuple);
    clip_geometry.push(Segment::MoveTo { x: 2.0, y: 2.0 });
    clip_geometry.push(Segment::LineTo { x: 6.0, y: 2.0 });
    clip_geometry.push(Segment::LineTo { x: 6.0, y: 6.0 });
    clip_geometry.push(Segment::LineTo { x: 2.0, y: 6.0 });
    clip_geometry.push(Segment::Close);
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::DefineClip(ClipDef {
        id: 7,
        shape: ClipShape::Bounds(clip_geometry),
    }));
    drawing.items.push(Item::Draw(Draw {
        paint: PathPaint {
            fill: Some(Fill::solid(RED)),
            stroke: None,
            clip: Some(7),
            stroke_from_fill: false,
            #[cfg(feature = "gradients")]
            opacity: 1.0,
        },
        ..rect_draw(0.0, 0.0, 10.0, 10.0, PathPaint::default())
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 3, 3), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 1, 3), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 6, 3), [0, 0, 0, 0]);
}

#[test]
fn canvas_device_scale_is_honoured() {
    // A drawing whose coordinates are in fixed-point device units
    // (canvas.scale = 10000), as the SVG ingest produces for decimals.
    let mut drawing = Drawing::new(Canvas {
        width: 10.0,
        height: 10.0,
        preamble: Preamble { tx: 0.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 10_000,
    });
    drawing.items.push(Item::Draw(rect_draw(
        20_000.0,
        10_000.0,
        40_000.0,
        20_000.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 2, 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 5, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 6, 2), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 1, 1), [0, 0, 0, 0]);
}

#[test]
fn rounded_rect_rounds_the_corners() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(Some(Fill::solid(RED)), None),
        body: DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::RoundedRect {
                x: 1.0,
                y: 1.0,
                width: 8.0,
                height: 8.0,
                rx: 4.0,
                ry: 4.0,
            },
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    // Radius 4 on an 8x8 square is a disc centred at (5, 5).
    assert_eq!(pixel(&surface, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 4, 2), [255, 0, 0, 255]);
    // The square corner outside the rounded arc stays untouched.
    assert_eq!(pixel(&surface, 1, 1), [0, 0, 0, 0]);
}

#[test]
fn arc_segment_fills_a_quarter_disc() {
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    geometry.push(Segment::MoveTo { x: 5.0, y: 5.0 });
    geometry.push(Segment::LineTo { x: 5.0, y: 2.0 });
    geometry.push(Segment::ArcTo {
        rx: 3.0,
        ry: 3.0,
        rotation: 0.0,
        large: false,
        sweep: true,
        x: 8.0,
        y: 5.0,
    });
    geometry.push(Segment::Close);
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(Some(Fill::solid(BLUE)), None),
        body: DrawBody::Path(PathDraw {
            geometry,
            program: None,
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 6, 3), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 6, 4), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 7, 2), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 4, 4), [0, 0, 0, 0]);
}

#[test]
fn native_circular_pie_form_renders() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(Some(Fill::solid(GREEN)), None),
        body: DrawBody::Path(PathDraw {
            geometry: PathGeometry::new(CoordJoin::Tuple),
            program: Some(PathProgram::Circular(ArcForm {
                kind: ArcKind::Pie,
                clockwise: true,
                prefix: DevicePoint { x: 0, y: 0 },
                finish: DevicePoint { x: 8, y: 5 },
                arc_box: DeviceRect {
                    left: 2,
                    top: 2,
                    right: 8,
                    bottom: 8,
                },
                start: DevicePoint { x: 8, y: 5 },
                end: DevicePoint { x: 5, y: 8 },
            })),
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    // The quarter sector spans the bottom-right quadrant from the centre.
    assert_eq!(pixel(&surface, 6, 6), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 4, 4), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 6, 4), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 4, 6), [0, 0, 0, 0]);
}

#[test]
fn bare_rect_provenance_parses_and_fills() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        body: DrawBody::BareRect(BareRect {
            x: "1".to_string(),
            y: "1".to_string(),
            width: "2".to_string(),
            height: "2".to_string(),
            fill: "#00ff00".to_string(),
        }),
        ..Draw::default()
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 1, 1), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 2, 2), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 3, 3), [0, 0, 0, 0]);
}

#[test]
fn losses_are_recorded_not_silently_dropped() {
    // A pattern fill and an embedded image, plus a text run, in one drawing.
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(
            Some(Fill {
                style: FillStyle::PatternRef {
                    id: "img-1-ref".to_string(),
                },
                #[cfg(feature = "gradients")]
                opacity: 1.0,
            }),
            None,
        ),
        ..rect_draw(0.0, 0.0, 2.0, 2.0, PathPaint::default())
    }));
    drawing.items.push(Item::Draw(Draw {
        body: DrawBody::Image(ImageDraw {
            raster: Raster {
                format: RasterFormat::Png,
                payload: vec![1, 2, 3],
            },
            arrangement: ImageArrangement::Calibrated {
                width: 2.0,
                height: 2.0,
                x: 0.0,
                y: 0.0,
            },
        }),
        ..Draw::default()
    }));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(
            Some(Fill {
                style: FillStyle::HatchRef {
                    id: "hatch-1".to_string(),
                },
                #[cfg(feature = "gradients")]
                opacity: 1.0,
            }),
            Some(Stroke::NoneWithZeroWidth),
        ),
        ..rect_draw(3.0, 3.0, 2.0, 2.0, PathPaint::default())
    }));
    let report = rasterize(&drawing, &RasterOptions::new(1.0)).expect_err("lossy drawing is loud");
    let codes: Vec<&str> = report.entries().iter().map(|e| e.code.as_str()).collect();
    assert_eq!(codes, vec!["pattern-fill", "image", "hatch-fill"]);
    assert!(report
        .entries()
        .iter()
        .all(|entry| !entry.detail.is_empty()));
}

#[test]
fn invalid_inputs_are_reported() {
    let drawing = Drawing::new(canvas(10.0, 10.0));
    let report = rasterize(&drawing, &RasterOptions::new(0.0)).expect_err("zero scale");
    assert_eq!(report.entries()[0].code, "invalid-options");
    let report = rasterize(&drawing, &RasterOptions::new(f64::NAN)).expect_err("NaN scale");
    assert_eq!(report.entries()[0].code, "invalid-options");

    let empty = Drawing::new(canvas(0.0, 0.0));
    let report = rasterize(&empty, &RasterOptions::new(1.0)).expect_err("empty canvas");
    assert_eq!(report.entries()[0].code, "invalid-canvas");
}

#[cfg(feature = "gradients")]
#[test]
fn fill_opacity_and_run_opacity_are_applied() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(Some(Fill::solid(RED).with_opacity(0.5)), None),
        ..rect_draw(0.0, 0.0, 10.0, 10.0, PathPaint::default())
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    let [r, g, b, a] = pixel(&surface, 5, 5);
    assert_eq!((r, g, b), (255, 0, 0));
    assert!((a as i32 - 128).abs() <= 2, "half-opaque fill: {a}");

    // The run opacity multiplies the fill opacity.
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: PathPaint {
            fill: Some(Fill::solid(RED)),
            opacity: 0.5,
            ..PathPaint::default()
        },
        ..rect_draw(0.0, 0.0, 10.0, 10.0, PathPaint::default())
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    let a = pixel(&surface, 5, 5)[3];
    assert!((a as i32 - 128).abs() <= 2, "half-opaque run: {a}");
}

#[cfg(feature = "gradients")]
#[test]
fn zero_run_opacity_skips_paint_without_a_loss() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: PathPaint {
            fill: Some(Fill::solid(RED)),
            stroke: Some(Stroke::Solid {
                color: BLUE,
                width: Width::Scaled(1.0),
                dash: None,
                cap: Some(LineCap::Butt),
                join: Some(LineJoin::Miter { limit: 4.0 }),
                opacity: 1.0,
            }),
            opacity: 0.0,
            ..PathPaint::default()
        },
        ..rect_draw(0.0, 0.0, 10.0, 10.0, PathPaint::default())
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0))
        .expect("opacity-zero paint is invisible, not a loss");
    assert_eq!(pixel(&surface, 5, 5), [0, 0, 0, 0]);
}

#[cfg(feature = "gradients")]
#[test]
fn gradient_fill_renders_instead_of_a_loss() {
    let gradient = eikogram::Gradient::linear(
        eikogram::GradientPoint::new(0.0, 0.0),
        eikogram::GradientPoint::new(1.0, 0.0),
        vec![
            eikogram::GradientStop::opaque(0.0, RED),
            eikogram::GradientStop::opaque(1.0, BLUE),
        ],
    );
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(Some(Fill::gradient(gradient)), None),
        ..rect_draw(0.0, 0.0, 10.0, 10.0, PathPaint::default())
    }));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful gradient raster");
    // The unit-box axis spans the 10-wide rect: the left edge is red, the
    // right edge blue.
    let left = pixel(&surface, 0, 5);
    let right = pixel(&surface, 9, 5);
    assert!(left[0] > 200 && left[2] < 60, "gradient start: {left:?}");
    assert!(right[2] > 200 && right[0] < 60, "gradient end: {right:?}");
}

fn fill_style(style: FillStyle) -> Fill {
    Fill {
        style,
        #[cfg(feature = "gradients")]
        opacity: 1.0,
    }
}

fn png_raster(width: u32, height: u32, rgba: &[u8]) -> Raster {
    let payload = eikopixel_png::encode_rgba8(width, height, rgba).expect("PNG encodes");
    Raster {
        format: RasterFormat::Png,
        payload,
    }
}

/// A 2x2 checker tile: red, green / blue, white.
fn checker_raster() -> Raster {
    png_raster(
        2,
        2,
        &[
            255, 0, 0, 255, // (0, 0) red
            0, 255, 0, 255, // (1, 0) green
            0, 0, 255, 255, // (0, 1) blue
            255, 255, 255, 255, // (1, 1) white
        ],
    )
}

fn unfilled_rect_path(x: f64, y: f64, width: f64, height: f64) -> Draw {
    Draw {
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

#[test]
fn clip_from_path_clips_subsequent_painting_and_is_restored() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::StatePush);
    // The current drawing path is the most recent drawn path; an unpainted
    // path establishes it without painting.
    drawing
        .items
        .push(Item::Draw(unfilled_rect_path(2.0, 2.0, 4.0, 4.0)));
    drawing.items.push(Item::ClipFromPath);
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        10.0,
        paint(Some(Fill::solid(BLUE)), None),
    )));
    drawing.items.push(Item::StatePop);
    drawing.items.push(Item::Draw(rect_draw(
        8.0,
        8.0,
        2.0,
        2.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    // The blue run is clipped to [2, 6) x [2, 6).
    assert_eq!(pixel(&surface, 2, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 5, 5), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 1, 3), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 6, 3), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 6), [0, 0, 0, 0]);
    // StatePop restored the unclipped canvas: the red run paints past it.
    assert_eq!(pixel(&surface, 8, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 9, 9), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
}

#[test]
fn clip_reset_clears_a_clip_from_path() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing
        .items
        .push(Item::Draw(unfilled_rect_path(2.0, 2.0, 2.0, 2.0)));
    drawing.items.push(Item::ClipFromPath);
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        10.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    drawing.items.push(Item::ClipReset);
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        10.0,
        paint(Some(Fill::solid(GREEN)), None),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    // The green run after ClipReset painted the whole canvas, including the
    // region the red run could not reach.
    assert_eq!(pixel(&surface, 0, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 5, 5), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 2, 2), [0, 255, 0, 255]);
}

#[test]
fn clip_from_path_keeps_the_draws_transform_and_nests_with_other_clips() {
    // The path is drawn under a translate group; the clip keeps that
    // transform after the group closes.
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::GroupOpen {
        transform: Matrix {
            m11: 1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            dx: 3.0,
            dy: 1.0,
        },
    });
    drawing
        .items
        .push(Item::Draw(unfilled_rect_path(0.0, 0.0, 2.0, 2.0)));
    drawing.items.push(Item::GroupClose);
    drawing.items.push(Item::ClipFromPath);
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        10.0,
        paint(Some(Fill::solid(BLUE)), None),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 3, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 4, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 2, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 5, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 3), [0, 0, 0, 0]);

    // A ClipFromPath intersects the existing clip (here x in [0, 3)).
    let mut nested = Drawing::new(canvas(10.0, 10.0));
    nested.items.push(Item::ClipRectangle(DeviceRect {
        left: 0,
        top: 0,
        right: 3,
        bottom: 10,
    }));
    nested
        .items
        .push(Item::Draw(unfilled_rect_path(2.0, 2.0, 4.0, 4.0)));
    nested.items.push(Item::ClipFromPath);
    nested.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        10.0,
        10.0,
        paint(Some(Fill::solid(RED)), None),
    )));
    let surface = rasterize(&nested, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 2, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 3, 2), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 1, 2), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 2, 6), [0, 0, 0, 0]);
}

#[test]
fn clip_from_path_without_a_current_path_is_a_loud_loss() {
    let mut drawing = Drawing::new(canvas(4.0, 4.0));
    drawing.items.push(Item::ClipFromPath);
    let report = rasterize(&drawing, &RasterOptions::new(1.0)).expect_err("no current path");
    assert_eq!(report.entries()[0].code, "clip-from-path");
    assert!(!report.entries()[0].detail.is_empty());
}

#[test]
fn raster_pattern_fill_tiles_and_anchors_at_the_bounds_origin() {
    let mut drawing = Drawing::new(canvas(8.0, 8.0));
    drawing
        .items
        .push(Item::DefineRasterPattern(RasterPatternDef {
            id: 1,
            raster: checker_raster(),
            width: 2,
            height: 2,
        }));
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        4.0,
        4.0,
        paint(
            Some(fill_style(FillStyle::PatternRef {
                id: "img-1-ref".to_string(),
            })),
            None,
        ),
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 1, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 0, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 1, 1), [255, 255, 255, 255]);
    // The tile repeats across the fill.
    assert_eq!(pixel(&surface, 2, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 3, 1), [255, 255, 255, 255]);
    assert_eq!(pixel(&surface, 4, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 0, 4), [0, 0, 0, 0]);

    // The tile grid is anchored at the filled path's bounds, and the
    // `cgm-pattern-<id>` reference convention resolves too.
    let mut anchored = Drawing::new(canvas(8.0, 8.0));
    anchored
        .items
        .push(Item::DefineRasterPattern(RasterPatternDef {
            id: 1,
            raster: checker_raster(),
            width: 2,
            height: 2,
        }));
    anchored.items.push(Item::Draw(rect_draw(
        1.0,
        1.0,
        4.0,
        4.0,
        paint(
            Some(fill_style(FillStyle::PatternRef {
                id: "cgm-pattern-1".to_string(),
            })),
            None,
        ),
    )));
    let surface = rasterize(&anchored, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 1, 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 2, 1), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 1, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 2, 2), [255, 255, 255, 255]);
    assert_eq!(pixel(&surface, 3, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 4, 4), [255, 255, 255, 255]);
    assert_eq!(pixel(&surface, 5, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
}

#[test]
fn raster_pattern_fill_respects_clip_and_transform() {
    // Under a translate group the pattern tiles move with the path.
    let mut drawing = Drawing::new(canvas(8.0, 8.0));
    drawing
        .items
        .push(Item::DefineRasterPattern(RasterPatternDef {
            id: 1,
            raster: checker_raster(),
            width: 2,
            height: 2,
        }));
    drawing.items.push(Item::GroupOpen {
        transform: Matrix {
            m11: 1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            dx: 1.0,
            dy: 1.0,
        },
    });
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        2.0,
        2.0,
        paint(
            Some(fill_style(FillStyle::PatternRef {
                id: "1".to_string(),
            })),
            None,
        ),
    )));
    drawing.items.push(Item::GroupClose);
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 1, 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 2, 1), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 1, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 2, 2), [255, 255, 255, 255]);
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 1), [0, 0, 0, 0]);

    // A clip rectangle bounds the pattern fill.
    let mut clipped = Drawing::new(canvas(8.0, 8.0));
    clipped
        .items
        .push(Item::DefineRasterPattern(RasterPatternDef {
            id: 1,
            raster: checker_raster(),
            width: 2,
            height: 2,
        }));
    clipped.items.push(Item::StatePush);
    clipped.items.push(Item::ClipRectangle(DeviceRect {
        left: 0,
        top: 0,
        right: 2,
        bottom: 2,
    }));
    clipped.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        4.0,
        4.0,
        paint(
            Some(fill_style(FillStyle::PatternRef {
                id: "img-1-ref".to_string(),
            })),
            None,
        ),
    )));
    clipped.items.push(Item::StatePop);
    let surface = rasterize(&clipped, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 1, 1), [255, 255, 255, 255]);
    assert_eq!(pixel(&surface, 2, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 1, 2), [0, 0, 0, 0]);
}

#[test]
fn unrenderable_raster_pattern_is_a_loud_loss() {
    // An undecodable pattern payload is reported only when a fill uses it.
    let mut drawing = Drawing::new(canvas(4.0, 4.0));
    drawing
        .items
        .push(Item::DefineRasterPattern(RasterPatternDef {
            id: 9,
            raster: Raster {
                format: RasterFormat::Png,
                payload: vec![1, 2, 3],
            },
            width: 2,
            height: 2,
        }));
    drawing.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        2.0,
        2.0,
        paint(
            Some(fill_style(FillStyle::PatternRef {
                id: "img-9-ref".to_string(),
            })),
            None,
        ),
    )));
    let report = rasterize(&drawing, &RasterOptions::new(1.0)).expect_err("bad payload");
    assert_eq!(report.entries()[0].code, "pattern-fill");
    assert!(!report.entries()[0].detail.is_empty());

    // A pattern with non-positive tile dimensions is a loud loss too.
    let mut bad_dims = Drawing::new(canvas(4.0, 4.0));
    bad_dims
        .items
        .push(Item::DefineRasterPattern(RasterPatternDef {
            id: 10,
            raster: checker_raster(),
            width: 0,
            height: 2,
        }));
    bad_dims.items.push(Item::Draw(rect_draw(
        0.0,
        0.0,
        2.0,
        2.0,
        paint(
            Some(fill_style(FillStyle::PatternRef {
                id: "10".to_string(),
            })),
            None,
        ),
    )));
    let report = rasterize(&bad_dims, &RasterOptions::new(1.0)).expect_err("zero tile");
    assert_eq!(report.entries()[0].code, "pattern-fill");
}

fn hatch(id: &str, style: HatchStyle, foreground: Color, background: Option<Color>) -> Item {
    Item::DefineHatchPattern(HatchPatternDef {
        id: id.to_string(),
        style,
        foreground,
        background,
    })
}

fn hatch_fill(id: &str) -> PathPaint {
    paint(
        Some(fill_style(FillStyle::HatchRef { id: id.to_string() })),
        None,
    )
}

#[test]
fn hatch_horizontal_and_vertical_styles_draw_background_and_lines() {
    let mut drawing = Drawing::new(canvas(16.0, 16.0));
    drawing
        .items
        .push(hatch("h", HatchStyle::Horizontal, RED, Some(BLUE)));
    drawing
        .items
        .push(Item::Draw(rect_draw(0.0, 0.0, 16.0, 16.0, hatch_fill("h"))));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    // Lines sit at rows 0 and 8; the rest is the background colour.
    assert_eq!(pixel(&surface, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 15, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 5, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 5, 7), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 5, 9), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 5, 2), [0, 0, 255, 255]);

    let mut vertical = Drawing::new(canvas(16.0, 16.0));
    vertical
        .items
        .push(hatch("v", HatchStyle::Vertical, RED, Some(BLUE)));
    vertical
        .items
        .push(Item::Draw(rect_draw(0.0, 0.0, 16.0, 16.0, hatch_fill("v"))));
    let surface = rasterize(&vertical, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 8, 15), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 1, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 7, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 15, 0), [0, 0, 255, 255]);
}

#[test]
fn hatch_cross_and_diagonal_styles_orient_the_lines() {
    let render = |style: HatchStyle| {
        let mut drawing = Drawing::new(canvas(16.0, 16.0));
        drawing.items.push(hatch("p", style, RED, Some(BLUE)));
        drawing
            .items
            .push(Item::Draw(rect_draw(0.0, 0.0, 16.0, 16.0, hatch_fill("p"))));
        rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster")
    };

    let cross = render(HatchStyle::Cross);
    assert_eq!(pixel(&cross, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&cross, 8, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&cross, 0, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&cross, 8, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&cross, 1, 1), [0, 0, 255, 255]);

    // ForwardDiagonal runs downward left-to-right: the band y = x covers
    // pixel (2, 2) (whose centre is on the line) but not (2, 5).
    let forward = render(HatchStyle::ForwardDiagonal);
    let on_forward = pixel(&forward, 2, 2);
    assert!(
        on_forward[0] > on_forward[2],
        "forward diagonal foreground at (2, 2): {on_forward:?}"
    );
    assert_eq!(pixel(&forward, 2, 5), [0, 0, 255, 255]);

    // BackDiagonal runs upward left-to-right: the band x + y = 8 covers
    // pixel (2, 5) (centre (2.5, 5.5)) but not (2, 2).
    let back = render(HatchStyle::BackDiagonal);
    let on_back = pixel(&back, 2, 5);
    assert!(
        on_back[0] > on_back[2],
        "back diagonal foreground at (2, 5): {on_back:?}"
    );
    assert_eq!(pixel(&back, 2, 2), [0, 0, 255, 255]);

    let diagonal_cross = render(HatchStyle::DiagonalCross);
    for (x, y) in [(2, 2), (2, 5)] {
        let sample = pixel(&diagonal_cross, x, y);
        assert!(
            sample[0] > sample[2],
            "diagonal cross foreground at ({x}, {y}): {sample:?}"
        );
    }
    let background = pixel(&diagonal_cross, 1, 5);
    assert!(
        background[2] > background[0],
        "diagonal cross background at (1, 5): {background:?}"
    );
}

#[test]
fn hatch_fill_respects_the_clip() {
    let mut drawing = Drawing::new(canvas(16.0, 16.0));
    drawing
        .items
        .push(hatch("h", HatchStyle::Cross, RED, Some(BLUE)));
    drawing.items.push(Item::StatePush);
    drawing.items.push(Item::ClipRectangle(DeviceRect {
        left: 2,
        top: 2,
        right: 10,
        bottom: 10,
    }));
    drawing
        .items
        .push(Item::Draw(rect_draw(0.0, 0.0, 16.0, 16.0, hatch_fill("h"))));
    drawing.items.push(Item::StatePop);
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 1, 8), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 10, 8), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 2, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 9, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 2, 2), [0, 0, 255, 255]);
}

fn image_draw(raster: Raster, arrangement: ImageArrangement) -> Draw {
    Draw {
        body: DrawBody::Image(ImageDraw {
            raster,
            arrangement,
        }),
        ..Draw::default()
    }
}

#[test]
fn embedded_png_image_renders_in_all_four_placements() {
    let arrangements = [
        ImageArrangement::Calibrated {
            width: 2.0,
            height: 2.0,
            x: 1.0,
            y: 1.0,
        },
        ImageArrangement::Placed {
            x: 1.0,
            y: 1.0,
            width: 2.0,
            height: 2.0,
        },
        ImageArrangement::BodyBounds {
            x: 1,
            y: 1.0,
            width: 2,
            height: 2,
        },
        ImageArrangement::Device {
            bounds: DeviceRect {
                left: 0,
                top: 0,
                right: 6,
                bottom: 6,
            },
            destination: DevicePoint { x: 1, y: 1 },
            extent: DevicePoint { x: 2, y: 2 },
        },
    ];
    for arrangement in arrangements {
        let mut drawing = Drawing::new(canvas(6.0, 6.0));
        drawing
            .items
            .push(Item::Draw(image_draw(checker_raster(), arrangement)));
        let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
        assert_eq!(pixel(&surface, 1, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&surface, 2, 1), [0, 255, 0, 255]);
        assert_eq!(pixel(&surface, 1, 2), [0, 0, 255, 255]);
        assert_eq!(pixel(&surface, 2, 2), [255, 255, 255, 255]);
        assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&surface, 3, 1), [0, 0, 0, 0]);
    }
}

#[test]
fn embedded_image_respects_transform_and_clip() {
    let placement = ImageArrangement::Placed {
        x: 1.0,
        y: 1.0,
        width: 2.0,
        height: 2.0,
    };

    let mut transformed = Drawing::new(canvas(6.0, 6.0));
    transformed.items.push(Item::GroupOpen {
        transform: Matrix {
            m11: 1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            dx: 2.0,
            dy: 1.0,
        },
    });
    transformed
        .items
        .push(Item::Draw(image_draw(checker_raster(), placement.clone())));
    transformed.items.push(Item::GroupClose);
    let surface = rasterize(&transformed, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 3, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 4, 2), [0, 255, 0, 255]);
    assert_eq!(pixel(&surface, 3, 3), [0, 0, 255, 255]);
    assert_eq!(pixel(&surface, 4, 3), [255, 255, 255, 255]);
    assert_eq!(pixel(&surface, 1, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 1), [0, 0, 0, 0]);

    let mut clipped = Drawing::new(canvas(6.0, 6.0));
    clipped.items.push(Item::StatePush);
    clipped.items.push(Item::ClipRectangle(DeviceRect {
        left: 1,
        top: 1,
        right: 2,
        bottom: 2,
    }));
    clipped
        .items
        .push(Item::Draw(image_draw(checker_raster(), placement)));
    clipped.items.push(Item::StatePop);
    let surface = rasterize(&clipped, &RasterOptions::new(1.0)).expect("faithful raster");
    assert_eq!(pixel(&surface, 1, 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&surface, 2, 1), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 1, 2), [0, 0, 0, 0]);
}

#[test]
fn embedded_image_alpha_composites_over_background_and_transparent() {
    let translucent = png_raster(1, 1, &[255, 0, 0, 128]);
    let placement = ImageArrangement::Placed {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    let mut drawing = Drawing::new(canvas(2.0, 2.0));
    drawing.items.push(Item::Draw(image_draw(
        translucent.clone(),
        placement.clone(),
    )));

    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    let [r, g, b, a] = pixel(&surface, 0, 0);
    assert!((a as i32 - 128).abs() <= 1, "translucent alpha: {a}");
    assert_eq!((r, g, b), (255, 0, 0));
    assert_eq!(pixel(&surface, 1, 1), [0, 0, 0, 0]);

    let surface = rasterize(
        &drawing,
        &RasterOptions::new(1.0).with_background([0, 0, 255, 255]),
    )
    .expect("faithful raster");
    let [r, g, b, a] = pixel(&surface, 0, 0);
    assert_eq!(a, 255);
    assert_eq!(g, 0);
    assert!((r as i32 - 128).abs() <= 2, "half red over blue: {r}");
    assert!((b as i32 - 127).abs() <= 2, "half red over blue: {b}");
    assert_eq!(pixel(&surface, 1, 1), [0, 0, 255, 255]);
}

#[test]
fn embedded_jpeg_image_decodes_and_places() {
    let jpeg = Raster {
        format: RasterFormat::Jpeg { zero_padded: false },
        payload: include_bytes!("fixtures/red_2x2.jpg").to_vec(),
    };
    let mut drawing = Drawing::new(canvas(4.0, 4.0));
    drawing.items.push(Item::Draw(image_draw(
        jpeg,
        ImageArrangement::Calibrated {
            width: 2.0,
            height: 2.0,
            x: 1.0,
            y: 1.0,
        },
    )));
    let surface = rasterize(&drawing, &RasterOptions::new(1.0)).expect("faithful raster");
    let [r, g, b, a] = pixel(&surface, 1, 1);
    assert_eq!(a, 255);
    assert!(r > 200, "JPEG red pixel: {r}");
    assert!(g < 60 && b < 60, "JPEG red pixel: {g}, {b}");
    assert_eq!(pixel(&surface, 2, 2)[3], 255);
    assert_eq!(pixel(&surface, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&surface, 3, 1), [0, 0, 0, 0]);
}

#[test]
fn unreadable_image_payload_is_a_loud_loss() {
    let mut drawing = Drawing::new(canvas(4.0, 4.0));
    drawing.items.push(Item::Draw(image_draw(
        Raster {
            format: RasterFormat::Png,
            payload: vec![1, 2, 3],
        },
        ImageArrangement::Placed {
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        },
    )));
    let report = rasterize(&drawing, &RasterOptions::new(1.0)).expect_err("bad PNG");
    assert_eq!(report.entries()[0].code, "image");
    assert!(!report.entries()[0].detail.is_empty());

    let mut bad_jpeg = Drawing::new(canvas(4.0, 4.0));
    bad_jpeg.items.push(Item::Draw(image_draw(
        Raster {
            format: RasterFormat::Jpeg { zero_padded: true },
            payload: vec![0xFF, 0xD8, 0xFF],
        },
        ImageArrangement::Placed {
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        },
    )));
    let report = rasterize(&bad_jpeg, &RasterOptions::new(1.0)).expect_err("bad JPEG");
    assert_eq!(report.entries()[0].code, "image");
}
