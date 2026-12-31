//! Raster -> vector tracing tests: shapes, holes, colours, transparency,
//! quantisation, determinism, losses, and rasterize-back parity.
#![cfg(all(feature = "tracing", feature = "raster"))]

use eikogram::raster::{rasterize, RasterOptions};
use eikogram::tracing::{trace, FromSurface, TracingOptions};
use eikogram::{
    Canvas, Color, CoordJoin, Draw, DrawBody, Drawing, Fill, FillStyle, Item, PathDraw,
    PathGeometry, PathPaint, Preamble, Segment, ShapeDraw, ShapeKind,
};
use eikopixel::{ColorType, PaletteEntry, Surface};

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

fn paint(fill: Color) -> PathPaint {
    PathPaint {
        fill: Some(Fill::solid(fill)),
        stroke: None,
        clip: None,
        stroke_from_fill: false,
        #[cfg(feature = "gradients")]
        opacity: 1.0,
    }
}

fn rect_draw(x: f64, y: f64, width: f64, height: f64, fill: Color) -> Draw {
    Draw {
        paint: paint(fill),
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

fn ellipse_draw(cx: f64, cy: f64, rx: f64, ry: f64, fill: Color) -> Draw {
    Draw {
        paint: paint(fill),
        body: DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::Ellipse { cx, cy, rx, ry },
        }),
        ..Draw::default()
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

fn rasterize_ok(drawing: &Drawing) -> Surface {
    rasterize(drawing, &RasterOptions::new(1.0)).expect("faithful raster")
}

fn assert_surfaces_equal(actual: &Surface, expected: &Surface) {
    assert_eq!(
        (actual.width, actual.height),
        (expected.width, expected.height),
        "surface dimensions differ"
    );
    let actual_pixels = actual.rgba8_pixels().expect("actual RGBA-8");
    let expected_pixels = expected.rgba8_pixels().expect("expected RGBA-8");
    assert_eq!(actual_pixels, expected_pixels, "surface pixels differ");
}

fn coverage(surface: &Surface) -> f64 {
    let pixels = surface.rgba8_pixels().expect("RGBA-8 surface");
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| f64::from(p[3]) / 255.0)
        .sum()
}

fn bbox(surface: &Surface) -> (u32, u32, u32, u32) {
    let pixels = surface.rgba8_pixels().expect("RGBA-8 surface");
    let mut left = u32::MAX;
    let mut top = u32::MAX;
    let mut right = 0;
    let mut bottom = 0;
    for y in 0..surface.height {
        for x in 0..surface.width {
            let index = y as usize * surface.stride + x as usize * 4;
            if pixels[index + 3] > 0 {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x);
                bottom = bottom.max(y);
            }
        }
    }
    assert!(left != u32::MAX, "surface has no foreground pixels");
    (left, top, right, bottom)
}

fn rgba_surface(width: u32, height: u32, pixels: &[[u8; 4]]) -> Surface {
    let mut bytes = Vec::with_capacity(pixels.len() * 4);
    for p in pixels {
        bytes.extend_from_slice(p);
    }
    Surface::from_rgba8(width, height, bytes).expect("valid RGBA-8 surface")
}

fn loss_codes(report: &eikogram::LossReport) -> Vec<&str> {
    report.entries().iter().map(|e| e.code.as_str()).collect()
}

fn vertex_count(drawing: &Drawing) -> usize {
    drawing
        .items
        .iter()
        .map(|item| match item {
            Item::Draw(draw) => match &draw.body {
                DrawBody::Path(path) => path
                    .geometry
                    .segments
                    .iter()
                    .filter(|segment| matches!(segment, Segment::LineTo { .. }))
                    .count(),
                _ => 0,
            },
            _ => 0,
        })
        .sum()
}

fn subpath_count(drawing: &Drawing) -> usize {
    drawing
        .items
        .iter()
        .map(|item| match item {
            Item::Draw(draw) => match &draw.body {
                DrawBody::Path(path) => path
                    .geometry
                    .segments
                    .iter()
                    .filter(|segment| matches!(segment, Segment::MoveTo { .. }))
                    .count(),
                _ => 0,
            },
            _ => 0,
        })
        .sum()
}

fn fill_colours(drawing: &Drawing) -> Vec<FillStyle> {
    drawing
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Draw(draw) => draw.paint.fill.as_ref().map(|fill| fill.style.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn solid_rectangle_round_trips_exactly() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing
        .items
        .push(Item::Draw(rect_draw(2.0, 3.0, 4.0, 2.0, RED)));
    let surface = rasterize_ok(&drawing);

    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful(), "unexpected losses: {report}");
    assert_eq!(traced.canvas.width, 10.0);
    assert_eq!(traced.canvas.height, 10.0);
    assert_eq!(traced.canvas.scale, 1);
    assert_eq!(traced.canvas.preamble, Preamble { tx: 0.0, ty: 0.0 });
    assert_eq!(traced.items.len(), 1);
    match &traced.items[0] {
        Item::Draw(draw) => {
            assert_eq!(
                draw.paint.fill.as_ref().map(|fill| fill.style.clone()),
                Some(FillStyle::Solid { color: RED })
            );
            assert!(draw.paint.stroke.is_none());
            let DrawBody::Path(path) = &draw.body else {
                panic!("expected a path draw, got {:?}", draw.body);
            };
            // Four corners: MoveTo + 3 LineTo + Close.
            assert_eq!(path.geometry.segments.len(), 5);
        }
        other => panic!("unexpected item {other:?}"),
    }

    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);
}

#[test]
fn multiple_colours_and_disjoint_components_preserve_order() {
    let mut drawing = Drawing::new(canvas(12.0, 8.0));
    drawing
        .items
        .push(Item::Draw(rect_draw(1.0, 1.0, 4.0, 3.0, RED)));
    drawing
        .items
        .push(Item::Draw(rect_draw(6.0, 2.0, 4.0, 4.0, BLUE)));
    drawing
        .items
        .push(Item::Draw(rect_draw(2.0, 5.0, 3.0, 2.0, GREEN)));
    // A second, disjoint red rectangle is its own component.
    drawing
        .items
        .push(Item::Draw(rect_draw(9.0, 0.0, 2.0, 1.0, RED)));
    let surface = rasterize_ok(&drawing);

    let options = TracingOptions::new();
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(report.is_faithful(), "unexpected losses: {report}");
    // Two red components plus one blue and one green.
    assert_eq!(traced.items.len(), 4);

    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);

    // Determinism: a second run over the same surface is identical.
    let (again, again_report) = trace(&surface, &options).expect("trace succeeds");
    assert_eq!(traced, again);
    assert_eq!(report, again_report);
}

#[test]
fn ellipse_area_and_bbox_survive_the_round_trip() {
    let mut drawing = Drawing::new(canvas(20.0, 20.0));
    drawing
        .items
        .push(Item::Draw(ellipse_draw(10.0, 10.0, 7.0, 5.0, GREEN)));
    let surface = rasterize_ok(&drawing);
    let options = TracingOptions::new().with_alpha_threshold(128);

    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(
        codes.contains(&"partial-alpha"),
        "antialiased edges must be loud: {report}"
    );

    let rerasterized = rasterize_ok(&traced);
    let original_coverage = coverage(&surface);
    let traced_coverage = coverage(&rerasterized);
    let relative = (traced_coverage - original_coverage).abs() / original_coverage;
    assert!(
        relative < 0.10,
        "coverage drifted: {original_coverage} vs {traced_coverage}"
    );

    let (left, top, right, bottom) = bbox(&surface);
    let (tl, tt, tr, tb) = bbox(&rerasterized);
    assert!(tl.abs_diff(left) <= 1 && tt.abs_diff(top) <= 1);
    assert!(tr.abs_diff(right) <= 1 && tb.abs_diff(bottom) <= 1);

    // Every foreground pixel is the traced green fill.
    assert_eq!(pixel(&rerasterized, 10, 10), [0, 255, 0, 255]);
    let traced_pixels = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(traced_pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 0)
        .all(|p| p[1] == 255 && p[0] == 0 && p[2] == 0));
}

#[test]
fn ring_with_hole_keeps_the_hole() {
    // A red square with a square hole, expressed as two opposite-winding
    // subpaths filled with the non-zero winding rule.
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    geometry.push(Segment::MoveTo { x: 2.0, y: 2.0 });
    geometry.push(Segment::LineTo { x: 8.0, y: 2.0 });
    geometry.push(Segment::LineTo { x: 8.0, y: 8.0 });
    geometry.push(Segment::LineTo { x: 2.0, y: 8.0 });
    geometry.push(Segment::Close);
    geometry.push(Segment::MoveTo { x: 4.0, y: 4.0 });
    geometry.push(Segment::LineTo { x: 4.0, y: 6.0 });
    geometry.push(Segment::LineTo { x: 6.0, y: 6.0 });
    geometry.push(Segment::LineTo { x: 6.0, y: 4.0 });
    geometry.push(Segment::Close);
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing.items.push(Item::Draw(Draw {
        paint: paint(RED),
        body: DrawBody::Path(PathDraw {
            geometry,
            program: None,
        }),
        ..Draw::default()
    }));
    let surface = rasterize_ok(&drawing);
    assert_eq!(pixel(&surface, 5, 5), [0, 0, 0, 0], "source has a hole");
    assert_eq!(pixel(&surface, 3, 3), [255, 0, 0, 255]);

    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful(), "unexpected losses: {report}");
    // One region: outer contour plus hole contour in one path.
    assert_eq!(traced.items.len(), 1);
    assert_eq!(subpath_count(&traced), 2);

    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);
    assert_eq!(pixel(&rerasterized, 5, 5), [0, 0, 0, 0]);
    assert_eq!(pixel(&rerasterized, 3, 3), [255, 0, 0, 255]);
}

#[test]
fn overlapping_shapes_split_into_regions() {
    // Blue square with a red rectangle drawn over it: the blue region is an
    // L-shape, the red region is its own rectangle.
    let mut drawing = Drawing::new(canvas(12.0, 12.0));
    drawing
        .items
        .push(Item::Draw(rect_draw(2.0, 2.0, 6.0, 6.0, BLUE)));
    drawing
        .items
        .push(Item::Draw(rect_draw(4.0, 5.0, 6.0, 4.0, RED)));
    let surface = rasterize_ok(&drawing);

    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful(), "unexpected losses: {report}");
    assert_eq!(traced.items.len(), 2);
    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);
    assert_eq!(pixel(&rerasterized, 3, 3), [0, 0, 255, 255]);
    assert_eq!(pixel(&rerasterized, 5, 6), [255, 0, 0, 255]);

    // A shape enclosed entirely in another leaves a hole in the outer
    // region plus a separate fill for the inner shape.
    let mut nested = Drawing::new(canvas(12.0, 12.0));
    nested
        .items
        .push(Item::Draw(rect_draw(2.0, 2.0, 8.0, 8.0, BLUE)));
    nested
        .items
        .push(Item::Draw(rect_draw(4.0, 4.0, 3.0, 3.0, RED)));
    let surface = rasterize_ok(&nested);
    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful(), "unexpected losses: {report}");
    assert_eq!(traced.items.len(), 2);
    assert_eq!(subpath_count(&traced), 3); // outer hole path (2) + inner (1)
    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);
    assert_eq!(pixel(&rerasterized, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&rerasterized, 3, 3), [0, 0, 255, 255]);
    assert_eq!(pixel(&rerasterized, 1, 1), [0, 0, 0, 0]);
}

#[test]
fn transparent_surface_traces_to_an_empty_faithful_drawing() {
    let pixels = vec![[0u8, 0, 0, 0]; 6 * 5];
    let surface = rgba_surface(6, 5, &pixels);
    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful());
    assert!(traced.items.is_empty());
    assert_eq!(traced.canvas.width, 6.0);
    assert_eq!(traced.canvas.height, 5.0);
}

#[test]
fn single_pixel_noise_is_preserved_and_can_be_filtered_loudly() {
    let mut pixels = vec![[0u8, 0, 0, 0]; 8 * 8];
    pixels[4 * 8 + 3] = [255, 0, 0, 255];
    let surface = rgba_surface(8, 8, &pixels);

    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful(), "unexpected losses: {report}");
    assert_eq!(traced.items.len(), 1);
    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);
    assert_eq!(pixel(&rerasterized, 3, 4), [255, 0, 0, 255]);

    // Dropping regions below the area floor is recorded, not silent.
    let options = TracingOptions::new().with_min_region_area(2);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(traced.items.is_empty());
    let codes = loss_codes(&report);
    assert!(codes.contains(&"small-region"), "{report}");

    // A 2x2 block survives the same floor while the single pixel is dropped.
    let mut mixed = vec![[0u8, 0, 0, 0]; 8 * 8];
    mixed[4 * 8 + 3] = [255, 0, 0, 255];
    for y in 1..3 {
        for x in 5..7 {
            mixed[y * 8 + x] = [0, 0, 255, 255];
        }
    }
    let surface = rgba_surface(8, 8, &mixed);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert_eq!(traced.items.len(), 1);
    assert_eq!(
        fill_colours(&traced),
        vec![FillStyle::Solid { color: BLUE }]
    );
    assert!(loss_codes(&report).contains(&"small-region"), "{report}");
    let rerasterized = rasterize_ok(&traced);
    assert_eq!(pixel(&rerasterized, 5, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(&rerasterized, 6, 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&rerasterized, 3, 4), [0, 0, 0, 0]);
}

#[test]
fn colour_quantisation_limits_the_palette_loudly() {
    let pixels = [
        [255u8, 0, 0, 255],
        [254, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [250, 0, 0, 255],
        [0, 0, 250, 255],
    ];
    let surface = rgba_surface(6, 1, &pixels);
    let options = TracingOptions::new().with_max_colors(2);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"color-quantization"), "{report}");
    let fills = fill_colours(&traced);
    let mut distinct: Vec<&FillStyle> = fills.iter().collect();
    distinct.sort_by_key(|style| format!("{style:?}"));
    distinct.dedup();
    assert!(
        distinct.len() <= 2,
        "quantised palette exceeded max_colors: {distinct:?}"
    );
    let rerasterized = rasterize_ok(&traced);
    let out = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // Deterministic quantisation.
    let (again, again_report) = trace(&surface, &options).expect("trace succeeds");
    assert_eq!(traced, again);
    assert_eq!(report, again_report);
}

#[test]
fn empty_and_malformed_surfaces_and_options_error() {
    let empty = Surface::from_rgba8(0, 0, vec![]).expect("empty surface");
    let error = trace(&empty, &TracingOptions::new()).expect_err("empty surface refused");
    assert_eq!(error.code, "empty-surface");

    let flat = rgba_surface(2, 1, &[[255, 0, 0, 255], [0, 255, 0, 255]]);
    let error = trace(
        &flat,
        &TracingOptions::new().with_simplify_tolerance(f64::NAN),
    )
    .expect_err("NaN tolerance refused");
    assert_eq!(error.code, "invalid-options");
    let error = trace(&flat, &TracingOptions::new().with_simplify_tolerance(-1.0))
        .expect_err("negative tolerance refused");
    assert_eq!(error.code, "invalid-options");
    let error = trace(&flat, &TracingOptions::new().with_max_colors(0))
        .expect_err("zero max_colors refused");
    assert_eq!(error.code, "invalid-options");
    let error = trace(
        &flat,
        &TracingOptions {
            max_pixels: 1,
            ..TracingOptions::new()
        },
    )
    .expect_err("oversized surface refused");
    assert_eq!(error.code, "surface-too-large");

    let short = Surface {
        width: 2,
        height: 2,
        stride: 2,
        pixels: vec![0; 8],
        palette: Vec::new(),
        color_type: ColorType::Rgba8,
        color_space: eikopixel::ColorSpace::Srgb,
    };
    let error = trace(&short, &TracingOptions::new()).expect_err("bad stride refused");
    assert_eq!(error.code, "invalid-surface");

    let no_palette = Surface {
        width: 1,
        height: 1,
        stride: 1,
        pixels: vec![0],
        palette: Vec::new(),
        color_type: ColorType::Indexed8,
        color_space: eikopixel::ColorSpace::Srgb,
    };
    let error = trace(&no_palette, &TracingOptions::new()).expect_err("empty palette refused");
    assert_eq!(error.code, "invalid-surface");
}

#[test]
fn antialiased_edges_report_partial_alpha_and_thresholds_drop_them() {
    let mut drawing = Drawing::new(canvas(20.0, 20.0));
    drawing
        .items
        .push(Item::Draw(ellipse_draw(10.0, 10.0, 7.0, 5.0, GREEN)));
    let surface = rasterize_ok(&drawing);

    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(loss_codes(&report).contains(&"partial-alpha"), "{report}");
    assert!(!traced.items.is_empty());
    let entry = report
        .entries()
        .iter()
        .find(|entry| entry.code == "partial-alpha")
        .expect("partial-alpha entry");
    assert!(
        entry.detail.contains("flattened to opaque RGB"),
        "{}",
        entry.detail
    );

    // A threshold of 254 keeps only fully opaque pixels and records the
    // dropped partial-alpha pixels.
    let (thresholded, report) =
        trace(&surface, &TracingOptions::new().with_alpha_threshold(254)).expect("trace succeeds");
    let entry = report
        .entries()
        .iter()
        .find(|entry| entry.code == "partial-alpha")
        .expect("partial-alpha entry");
    assert!(
        entry.detail.contains("treated as background"),
        "{}",
        entry.detail
    );
    let rerasterized = rasterize_ok(&thresholded);
    let pixels = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(pixels
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| p[3] == 0 || p[3] == 255));
    assert_eq!(pixel(&rerasterized, 10, 10), [0, 255, 0, 255]);
}

#[test]
fn contour_and_vertex_budgets_are_loud() {
    // Six isolated single-pixel regions.
    let mut pixels = vec![[0u8, 0, 0, 0]; 12];
    for x in [0u32, 2, 4, 6, 8, 10] {
        pixels[x as usize] = [255, 0, 0, 255];
    }
    let surface = rgba_surface(12, 1, &pixels);

    let options = TracingOptions {
        max_contours: 3,
        ..TracingOptions::new()
    };
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert_eq!(traced.items.len(), 3);
    let entry = report
        .entries()
        .iter()
        .find(|entry| entry.code == "polygon-limit")
        .expect("polygon-limit entry");
    assert!(
        entry.detail.contains("3 component(s) skipped"),
        "{}",
        entry.detail
    );

    let options = TracingOptions {
        max_vertices: 10,
        ..TracingOptions::new()
    };
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    // Each single-pixel contour has 4 vertices: two fit (8), the rest skip.
    assert_eq!(traced.items.len(), 2);
    let entry = report
        .entries()
        .iter()
        .find(|entry| entry.code == "vertex-limit")
        .expect("vertex-limit entry");
    assert!(
        entry.detail.contains("4 component(s) skipped"),
        "{}",
        entry.detail
    );
}

#[test]
fn simplification_thins_circles_and_is_loud() {
    let mut drawing = Drawing::new(canvas(24.0, 24.0));
    drawing
        .items
        .push(Item::Draw(ellipse_draw(12.0, 12.0, 9.0, 9.0, GREEN)));
    let surface = rasterize_ok(&drawing);

    let base_options = TracingOptions::new().with_alpha_threshold(128);
    let (exact, exact_report) = trace(&surface, &base_options).expect("trace succeeds");
    assert!(!loss_codes(&exact_report).contains(&"subpixel-boundary"));
    let exact_vertices = vertex_count(&exact);

    let simplified_options = base_options.with_simplify_tolerance(1.0);
    let (simplified, report) = trace(&surface, &simplified_options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"subpixel-boundary"), "{report}");
    let simplified_vertices = vertex_count(&simplified);
    assert!(
        simplified_vertices < exact_vertices,
        "simplification did not reduce vertices: {simplified_vertices} vs {exact_vertices}"
    );

    let original_coverage = coverage(&surface);
    let simplified_coverage = coverage(&rasterize_ok(&simplified));
    let relative = (simplified_coverage - original_coverage).abs() / original_coverage;
    assert!(
        relative < 0.10,
        "simplified coverage drifted: {original_coverage} vs {simplified_coverage}"
    );

    // Determinism of the simplified trace.
    let (again, again_report) = trace(&surface, &simplified_options).expect("trace succeeds");
    assert_eq!(simplified, again);
    assert_eq!(report, again_report);
}

#[test]
fn gradients_render_as_loud_colour_bands() {
    // A 32x32 two-axis ramp: 1024 distinct colours.
    let mut pixels = Vec::with_capacity(32 * 32);
    for y in 0..32u32 {
        for x in 0..32u32 {
            pixels.push([(x * 8) as u8, (y * 8) as u8, 0, 255]);
        }
    }
    let surface = rgba_surface(32, 32, &pixels);

    let (traced, report) = trace(&surface, &TracingOptions::new()).expect("trace succeeds");
    assert!(loss_codes(&report).contains(&"color-bands"), "{report}");
    assert_eq!(traced.items.len(), 1024);
    // Exact flat-colour regions still round-trip pixel for pixel.
    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);

    let (quantised, report) =
        trace(&surface, &TracingOptions::new().with_max_colors(16)).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"color-quantization"), "{report}");
    assert!(codes.contains(&"color-bands"), "{report}");
    let fills = fill_colours(&quantised);
    let mut distinct: Vec<String> = fills.iter().map(|style| format!("{style:?}")).collect();
    distinct.sort();
    distinct.dedup();
    assert!(distinct.len() <= 16, "{} distinct fills", distinct.len());
}

#[test]
fn non_rgba8_surfaces_decode() {
    // RGB-8.
    let rgb = Surface {
        width: 2,
        height: 1,
        stride: 6,
        pixels: vec![255, 0, 0, 0, 255, 0],
        palette: Vec::new(),
        color_type: ColorType::Rgb8,
        color_space: eikopixel::ColorSpace::Srgb,
    };
    let (traced, report) = trace(&rgb, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful(), "{report}");
    let rerasterized = rasterize_ok(&traced);
    assert_eq!(pixel(&rerasterized, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&rerasterized, 1, 0), [0, 255, 0, 255]);

    // Indexed-8 with palette entries.
    let indexed = Surface {
        width: 2,
        height: 1,
        stride: 2,
        pixels: vec![0, 1],
        palette: vec![
            PaletteEntry {
                red: 0,
                green: 0,
                blue: 255,
                alpha: 255,
            },
            PaletteEntry {
                red: 255,
                green: 0,
                blue: 0,
                alpha: 255,
            },
        ],
        color_type: ColorType::Indexed8,
        color_space: eikopixel::ColorSpace::Srgb,
    };
    let (traced, report) = trace(&indexed, &TracingOptions::new()).expect("trace succeeds");
    assert!(report.is_faithful(), "{report}");
    let rerasterized = rasterize_ok(&traced);
    assert_eq!(pixel(&rerasterized, 0, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&rerasterized, 1, 0), [255, 0, 0, 255]);

    // A non-sRGB colour space is loud.
    let mut unspecified = indexed;
    unspecified.color_space = eikopixel::ColorSpace::Unspecified;
    let (_, report) = trace(&unspecified, &TracingOptions::new()).expect("trace succeeds");
    assert!(loss_codes(&report).contains(&"color-space"), "{report}");
}

#[test]
fn from_surface_trait_matches_trace() {
    let mut drawing = Drawing::new(canvas(10.0, 10.0));
    drawing
        .items
        .push(Item::Draw(rect_draw(2.0, 3.0, 4.0, 2.0, RED)));
    let surface = rasterize_ok(&drawing);
    let options = TracingOptions::new();
    let via_trait = Drawing::from_surface(&surface, &options).expect("trait trace");
    let via_fn = trace(&surface, &options).expect("free trace");
    assert_eq!(via_trait, via_fn);
}
