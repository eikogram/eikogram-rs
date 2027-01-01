//! Raster -> vector tracing tests: shapes, holes, colours, transparency,
//! quantisation, determinism, losses, and rasterize-back parity.
#![cfg(all(feature = "tracing", feature = "raster"))]

use eikogram::raster::{rasterize, RasterOptions};
use eikogram::tracing::{
    trace, FromSurface, TracingMethod, TracingMode, TracingOptions, TracingPalette, TracingPreset,
};
use eikogram::{
    Canvas, Color, CoordJoin, Draw, DrawBody, Drawing, Fill, FillStyle, Item, PathDraw,
    PathGeometry, PathPaint, Preamble, Segment, ShapeDraw, ShapeKind, Stroke, Width,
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

// ---------------------------------------------------------------------------
// Enhanced tracing pipeline (craft-trace adoption, eikogram/eikogram-rs#10)
// ---------------------------------------------------------------------------

fn surface_from_drawing(drawing: &Drawing, background: Option<[u8; 4]>) -> Surface {
    let options = RasterOptions {
        scale: 1.0,
        background,
        fonts: Vec::new(),
    };
    rasterize(drawing, &options).expect("faithful raster")
}

fn all_items(drawing: &Drawing) -> impl Iterator<Item = &Draw> {
    drawing.items.iter().filter_map(|item| match item {
        Item::Draw(draw) => Some(draw),
        _ => None,
    })
}

fn segment_kinds(drawing: &Drawing) -> Vec<&'static str> {
    all_items(drawing)
        .flat_map(|draw| match &draw.body {
            DrawBody::Path(path) => path
                .geometry
                .segments
                .iter()
                .map(|segment| match segment {
                    Segment::MoveTo { .. } => "M",
                    Segment::LineTo { .. } => "L",
                    Segment::CubicTo { .. } => "C",
                    Segment::ArcTo { .. } => "A",
                    Segment::Close => "Z",
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect()
}

fn stroke_widths(drawing: &Drawing) -> Vec<f64> {
    all_items(drawing)
        .filter_map(|draw| match &draw.paint.stroke {
            Some(Stroke::Solid {
                width: Width::Scaled(value),
                ..
            }) => Some(*value),
            _ => None,
        })
        .collect()
}

fn fill_colours_owned(drawing: &Drawing) -> Vec<[u8; 3]> {
    all_items(drawing)
        .filter_map(|draw| match draw.paint.fill.as_ref()?.style {
            FillStyle::Solid { color } => Some([color.red, color.green, color.blue]),
            _ => None,
        })
        .collect()
}

/// The default tracing options and behaviour are those of eikogram 0.1.x: the exact
/// pixel-region pipeline that claricle's PNG/DIB -> vector lane relies on.
#[test]
fn claricle_default_tracing_compatibility() {
    // The 8x6 rectangle from claricle's tracing lane: red at x 1..5, y 1..4 on transparent.
    let mut pixels = vec![[0u8, 0, 0, 0]; 8 * 6];
    for y in 1..4 {
        for x in 1..5 {
            pixels[y * 8 + x] = [255, 0, 0, 255];
        }
    }
    let surface = rgba_surface(8, 6, &pixels);

    let options = TracingOptions::new();
    assert_eq!(options.mode, TracingMode::Exact);
    assert_eq!(options.palette, TracingPalette::Exact);
    assert_eq!(options.method, TracingMethod::Abutting);
    assert_eq!(options.noise, 0);
    assert_eq!(options.threshold, 128);
    assert_eq!(options.max_colors, None);
    assert_eq!(options.simplify_tolerance, 0.0);
    assert_eq!(options.alpha_threshold, 0);
    assert_eq!(options, TracingOptions::default());
    assert_eq!(TracingOptions::preset(TracingPreset::Exact), options);

    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(report.is_faithful(), "unexpected losses: {report}");
    assert_eq!(traced.canvas.width, 8.0);
    assert_eq!(traced.canvas.height, 6.0);
    assert_eq!(traced.canvas.scale, 1);
    assert_eq!(fill_colours(&traced), vec![FillStyle::Solid { color: RED }]);
    // One region, one contour, one filled path draw on the pixel grid.
    assert_eq!(traced.items.len(), 1);
    assert_eq!(segment_kinds(&traced), vec!["M", "L", "L", "L", "Z"]);
    let DrawBody::Path(path) = &all_items(&traced).next().unwrap().body else {
        panic!("expected a path");
    };
    // Every vertex is on the pixel grid (exact boundary, no curve fitting).
    for segment in &path.geometry.segments {
        match segment {
            Segment::MoveTo { x, y } | Segment::LineTo { x, y } => {
                assert!(x.fract() == 0.0 && y.fract() == 0.0);
            }
            Segment::Close => {}
            other => panic!("unexpected segment {other:?}"),
        }
    }
    // It covers exactly the rectangle's 12 pixels.
    let rerasterized = rasterize_ok(&traced);
    assert_surfaces_equal(&rerasterized, &surface);

    // The default 8x6 rectangle is traced the same through the FromSurface trait.
    let (via_trait, trait_report) = Drawing::from_surface(&surface, &options).expect("trait trace");
    assert_eq!(via_trait, traced);
    assert_eq!(trait_report, report);
}

#[test]
fn enhanced_colour_mode_preserves_exact_flat_colours() {
    // Two opaque colours split down the middle: exact palette, no quantisation loss.
    let (w, h) = (12u32, 8u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for _y in 0..h {
        for x in 0..w {
            pixels.push(if x < 6 {
                [255u8, 0, 0, 255]
            } else {
                [0u8, 0, 255, 255]
            });
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    let options = TracingOptions::new()
        .with_mode(TracingMode::Color)
        .with_palette(TracingPalette::Exact);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(
        !loss_codes(&report).contains(&"color-quantization"),
        "{report}"
    );
    let fills = fill_colours_owned(&traced);
    assert!(
        fills.contains(&[255, 0, 0]) && fills.contains(&[0, 0, 255]),
        "{fills:?}"
    );
    // Both shapes are fitted with the internal curve fitter: the seam is shared, so every
    // pixel is covered (its alpha is positive; a sub-pixel seam is anti-aliased by the renderer).
    let rerasterized = rasterize_ok(&traced);
    let out = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] > 0));
    assert_eq!(pixel(&rerasterized, 2, 4), [255, 0, 0, 255]);
    assert_eq!(pixel(&rerasterized, 9, 4), [0, 0, 255, 255]);
    // Deterministic.
    let (again, again_report) = trace(&surface, &options).expect("trace succeeds");
    assert_eq!(traced, again);
    assert_eq!(report, again_report);
}

#[test]
fn enhanced_subpixel_antialiased_ellipse_keeps_coverage() {
    let mut drawing = Drawing::new(canvas(20.0, 20.0));
    drawing
        .items
        .push(Item::Draw(ellipse_draw(10.0, 10.0, 7.0, 5.0, GREEN)));
    let surface = rasterize_ok(&drawing);

    let options = TracingOptions::new()
        .with_mode(TracingMode::Color)
        .with_palette(TracingPalette::Exact);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"partial-alpha"), "{report}");
    // The fitted boundary is curved (cubic Béziers), not a pixel staircase.
    let kinds = segment_kinds(&traced);
    assert!(kinds.contains(&"C"), "{kinds:?}");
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
    // Every foreground pixel is still green.
    let traced_pixels = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(traced_pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 0)
        .all(|p| p[1] == 255 && p[0] == 0 && p[2] == 0));
}

#[test]
fn enhanced_black_and_white_thresholds_and_ignores_white() {
    // A black disc on an opaque white background.
    let mut drawing = Drawing::new(canvas(32.0, 32.0));
    drawing.items.push(Item::Draw(ellipse_draw(
        16.0,
        16.0,
        9.0,
        9.0,
        Color::new(0, 0, 0),
    )));
    let surface = surface_from_drawing(&drawing, Some([255, 255, 255, 255]));

    let options = TracingOptions::preset(TracingPreset::BlackAndWhiteLogo);
    assert_eq!(options.mode, TracingMode::BlackAndWhite);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"thresholded"), "{report}");
    let fills = fill_colours_owned(&traced);
    assert_eq!(fills, vec![[0, 0, 0]], "only the black shape is traced");
    assert!(segment_kinds(&traced).contains(&"C"), "curved fit");
    // The traced disc covers roughly the original ink disc.
    let rerasterized = rasterize_ok(&traced);
    let (left, top, right, bottom) = bbox(&rerasterized);
    assert!(
        left >= 6 && right <= 25 && top >= 6 && bottom <= 25,
        "{left} {top} {right} {bottom}"
    );
    assert_eq!(pixel(&rerasterized, 16, 16), [0, 0, 0, 255]);
    assert_eq!(pixel(&rerasterized, 1, 1), [0, 0, 0, 0]);
}

#[test]
fn enhanced_grayscale_kmeans_and_overlapping_request_are_loud() {
    // Three gray bands.
    let (w, h) = (18u32, 6u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for _y in 0..h {
        for x in 0..w {
            let v = match x {
                0..6 => 40u8,
                6..12 => 128,
                _ => 230,
            };
            pixels.push([v, v, v, 255]);
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    let options = TracingOptions::preset(TracingPreset::ShadesOfGray)
        .with_colors(2)
        .with_noise(0);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"grayscale"), "{report}");
    assert!(codes.contains(&"overlap-flattened"), "{report}");
    let fills = fill_colours_owned(&traced);
    assert!(
        fills.iter().all(|c| c[0] == c[1] && c[1] == c[2]),
        "{fills:?}"
    );
    assert!(fills.len() <= 2, "{fills:?}");
    let rerasterized = rasterize_ok(&traced);
    let out = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] > 0));
}

#[test]
fn enhanced_limited_palette_is_loud_and_bounded() {
    // 20 colour stripes: more colours than the 6 the palette allows.
    let (w, h) = (40u32, 8u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for _y in 0..h {
        for x in 0..w {
            let band = x / 2;
            pixels.push([
                (band * 12) as u8,
                (255 - band * 12) as u8,
                ((band * 37) % 256) as u8,
                255,
            ]);
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    let options = TracingOptions::preset(TracingPreset::SixColors).with_noise(0);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"color-quantization"), "{report}");
    let fills = fill_colours_owned(&traced);
    let mut distinct = fills.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert!(distinct.len() <= 6, "{} distinct fills", distinct.len());
    let rerasterized = rasterize_ok(&traced);
    let out = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] > 0));
}

#[test]
fn enhanced_auto_colour_keeps_flat_art_colours() {
    // Four flat quadrants: red, green, blue, yellow.
    let (w, h) = (40u32, 40u32);
    let colours = [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for _y in 0..h {
        for x in 0..w {
            let i = (x >= 20) as usize + (2 * (0..h).len() / 40);
            let _ = i;
            let c = colours[((_y >= 20) as usize) * 2 + (x >= 20) as usize];
            pixels.push([c[0], c[1], c[2], 255]);
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    let options = TracingOptions::preset(TracingPreset::AutoColor).with_noise(0);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(
        !loss_codes(&report).contains(&"color-quantization"),
        "{report}"
    );
    let fills = fill_colours_owned(&traced);
    for c in colours {
        assert!(fills.contains(&c), "missing {c:?} in {fills:?}");
    }
    let rerasterized = rasterize_ok(&traced);
    let out = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] > 0));
    assert_eq!(pixel(&rerasterized, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&rerasterized, 35, 5), [0, 255, 0, 255]);
    assert_eq!(pixel(&rerasterized, 5, 35), [0, 0, 255, 255]);
    assert_eq!(pixel(&rerasterized, 35, 35), [255, 255, 0, 255]);
}

#[test]
fn enhanced_document_library_swatches_are_used_exactly() {
    let (w, h) = (12u32, 4u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for _y in 0..h {
        for x in 0..w {
            if x < 4 {
                pixels.push([250u8, 12, 8, 255]);
            } else if x < 8 {
                pixels.push([10u8, 8, 240, 255]);
            } else {
                pixels.push([200u8, 20, 180, 255]);
            }
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    let swatches = vec![[255u8, 0, 0], [0, 0, 255]];
    let options = TracingOptions::new()
        .with_mode(TracingMode::Color)
        .with_palette(TracingPalette::DocumentLibrary)
        .with_swatches(swatches.clone());
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(
        loss_codes(&report).contains(&"color-quantization"),
        "{report}"
    );
    let fills = fill_colours_owned(&traced);
    let mut distinct = fills.clone();
    distinct.sort_unstable();
    distinct.dedup();
    let mut expected = swatches.clone();
    expected.sort_unstable();
    assert_eq!(distinct, expected);
}

#[test]
fn enhanced_noise_removal_filters_a_speck_loudly() {
    // A one-pixel black speck on opaque white.
    let (w, h) = (8u32, 8u32);
    let mut pixels = vec![[255u8, 255, 255, 255]; (w * h) as usize];
    pixels[4 * 8 + 3] = [0, 0, 0, 255];
    let surface = rgba_surface(w, h, &pixels);
    let base = TracingOptions::new()
        .with_mode(TracingMode::BlackAndWhite)
        .with_ignore_white(true);

    let (kept, kept_report) = trace(&surface, &base).expect("trace succeeds");
    assert_eq!(kept.items.len(), 1, "{kept_report}");
    assert!(loss_codes(&kept_report).contains(&"thresholded"));

    let cleaned = base.clone().with_noise(2);
    let (traced, report) = trace(&surface, &cleaned).expect("trace succeeds");
    assert!(
        traced.items.is_empty(),
        "the speck is merged into the white ground"
    );
    assert!(loss_codes(&report).contains(&"noise-removal"), "{report}");
}

#[test]
fn enhanced_shape_recognition_emits_exact_rectangle_and_arc_ellipse() {
    // A square, rasterized anti-aliased on white.
    let mut square = Drawing::new(canvas(32.0, 32.0));
    square
        .items
        .push(Item::Draw(rect_draw(8.0, 8.0, 16.0, 16.0, RED)));
    let surface = surface_from_drawing(&square, Some([255, 255, 255, 255]));
    let options = TracingOptions::new()
        .with_mode(TracingMode::Color)
        .with_palette(TracingPalette::Automatic)
        .with_noise(0)
        .with_shapes(true);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(
        !loss_codes(&report).contains(&"color-quantization"),
        "{report}"
    );
    // The red rectangle becomes a rectangle: four straight sides, no curves.
    let red: Vec<&Draw> = all_items(&traced)
        .filter(|d| matches!(d.paint.fill.as_ref().map(|f| &f.style), Some(FillStyle::Solid { color }) if *color == RED))
        .collect();
    assert_eq!(red.len(), 1);
    let DrawBody::Path(path) = &red[0].body else {
        panic!("expected path")
    };
    assert_eq!(
        path.geometry
            .segments
            .iter()
            .filter(|s| matches!(s, Segment::CubicTo { .. } | Segment::ArcTo { .. }))
            .count(),
        0,
        "rectangle emitted with straight lines"
    );
    assert_eq!(
        path.geometry
            .segments
            .iter()
            .filter(|s| matches!(s, Segment::LineTo { .. }))
            .count(),
        3
    );

    // A disc: shape recognition emits ArcTo segments.
    let mut disc = Drawing::new(canvas(32.0, 32.0));
    disc.items
        .push(Item::Draw(ellipse_draw(16.0, 16.0, 10.0, 10.0, GREEN)));
    let surface = surface_from_drawing(&disc, Some([255, 255, 255, 255]));
    let green_options = options.with_palette(TracingPalette::Exact);
    let (traced, _report) = trace(&surface, &green_options).expect("trace succeeds");
    let green_draws: Vec<&Draw> = all_items(&traced)
        .filter(|d| matches!(d.paint.fill.as_ref().map(|f| &f.style), Some(FillStyle::Solid { color }) if *color == GREEN))
        .collect();
    assert_eq!(green_draws.len(), 1);
    let DrawBody::Path(path) = &green_draws[0].body else {
        panic!("expected path")
    };
    let arcs = path
        .geometry
        .segments
        .iter()
        .filter(|s| matches!(s, Segment::ArcTo { .. }))
        .count();
    assert_eq!(
        arcs, 4,
        "disc emitted as four quarter arcs: {:?}",
        path.geometry.segments
    );
    // The circle's geometry stays within a pixel of the raster's disc.
    let rerasterized = rasterize_ok(&traced);
    assert_eq!(pixel(&rerasterized, 16, 16), [0, 255, 0, 255]);
    assert_eq!(pixel(&rerasterized, 16, 1), [255, 255, 255, 255]);
    let original_coverage = coverage(&surface);
    let traced_coverage = coverage(&rerasterized);
    assert!((traced_coverage - original_coverage).abs() / original_coverage < 0.05);
}

#[test]
fn enhanced_centreline_outline_traces_a_line_as_a_stroke() {
    // A 3-pixel-thick black horizontal line on opaque white.
    let (w, h) = (40u32, 12u32);
    let mut pixels = vec![[255u8, 255, 255, 255]; (w * h) as usize];
    for y in 4..7 {
        for x in 4..36 {
            pixels[(y * w + x) as usize] = [0, 0, 0, 255];
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    let options = TracingOptions::preset(TracingPreset::Outline);
    assert!(options.strokes && !options.fills);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    assert!(loss_codes(&report).contains(&"thresholded"), "{report}");
    let widths = stroke_widths(&traced);
    assert!(!widths.is_empty(), "expected a stroked centre line");
    assert!(
        widths.iter().any(|w| (w - 3.0).abs() < 1.0),
        "stroke width near the line's 3 px: {widths:?}"
    );
    let stroked: Vec<&Draw> = all_items(&traced)
        .filter(|d| d.paint.stroke.is_some())
        .collect();
    assert!(
        stroked.iter().all(|d| d.paint.fill.is_none()),
        "outline only"
    );
    // The centre line runs horizontally near y = 5.5, across most of the ink.
    let mut xs: Vec<f64> = vec![];
    let mut ys: Vec<f64> = vec![];
    for draw in &stroked {
        let DrawBody::Path(path) = &draw.body else {
            continue;
        };
        for segment in &path.geometry.segments {
            match *segment {
                Segment::MoveTo { x, y } | Segment::LineTo { x, y } => {
                    xs.push(x);
                    ys.push(y);
                }
                Segment::CubicTo { x, y, .. } | Segment::ArcTo { x, y, .. } => {
                    xs.push(x);
                    ys.push(y);
                }
                Segment::Close => {}
            }
        }
    }
    assert!(ys.iter().all(|y| (y - 5.5).abs() < 1.0), "{ys:?}");
    let lo = xs.iter().cloned().fold(f64::MAX, f64::min);
    let hi = xs.iter().cloned().fold(f64::MIN, f64::max);
    assert!(hi - lo > 25.0, "line spans {lo}..{hi}");
}

#[test]
fn enhanced_noise_and_preset_determinism_and_bounds() {
    // A small multi-colour image with a speck; trace the same preset twice, expect identical output.
    let (w, h) = (24u32, 24u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let c = match (x < 12, y < 12) {
                (true, true) => [200u8, 40, 40, 255],
                (false, true) => [40u8, 170, 60, 255],
                (true, false) => [40u8, 60, 200, 255],
                (false, false) => [230u8, 210, 40, 255],
            };
            pixels.push(c);
        }
    }
    for y in 4..6 {
        for x in 4..6 {
            pixels[(y * w + x) as usize] = [10, 10, 10, 255];
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    for preset in TracingPreset::ALL {
        let options = TracingOptions::preset(preset);
        let (a, report_a) = trace(&surface, &options).expect("preset traces");
        let (b, report_b) = trace(&surface, &options).expect("preset traces");
        assert_eq!(a, b, "preset {} not deterministic", preset.name());
        assert_eq!(
            report_a,
            report_b,
            "preset {} report not deterministic",
            preset.name()
        );
        assert_eq!(a.canvas.width, 24.0);
        assert_eq!(a.canvas.height, 24.0);
        assert_eq!(TracingPreset::from_name(preset.name()), Some(preset));
    }
    // Every preset has a name that round-trips (case-insensitive, brackets ignored).
    assert_eq!(
        TracingPreset::from_name("[6 colors]"),
        Some(TracingPreset::SixColors)
    );
    assert_eq!(TracingPreset::from_name("nope"), None);

    // Budgets are loud in the enhanced pipeline too.
    let options = TracingOptions::new()
        .with_mode(TracingMode::Color)
        .with_palette(TracingPalette::Exact)
        .with_noise(0)
        .with_colors(2);
    let tiny = TracingOptions {
        max_contours: 1,
        ..options.clone()
    };
    let (traced, report) = trace(&surface, &tiny).expect("trace succeeds");
    assert!(traced.items.len() <= 1);
    assert!(loss_codes(&report).contains(&"polygon-limit"), "{report}");
    let tiny = TracingOptions {
        max_vertices: 2,
        ..options
    };
    let (traced, report) = trace(&surface, &tiny).expect("trace succeeds");
    assert!(traced.items.is_empty());
    assert!(loss_codes(&report).contains(&"vertex-limit"), "{report}");
}

#[test]
fn enhanced_options_are_validated() {
    let surface = rgba_surface(2, 1, &[[255, 0, 0, 255], [0, 255, 0, 255]]);
    let mode = |options: TracingOptions| trace(&surface, &options).expect_err("invalid options");
    assert_eq!(
        mode(
            TracingOptions::new()
                .with_mode(TracingMode::Color)
                .with_paths(f64::NAN)
        )
        .code,
        "invalid-options"
    );
    assert_eq!(
        mode(
            TracingOptions::new()
                .with_mode(TracingMode::Color)
                .with_corners(f64::INFINITY)
        )
        .code,
        "invalid-options"
    );
    assert_eq!(
        mode(
            TracingOptions::new()
                .with_mode(TracingMode::Color)
                .with_color_detail(f64::NAN)
        )
        .code,
        "invalid-options"
    );
    assert_eq!(
        mode(
            TracingOptions::new()
                .with_mode(TracingMode::Color)
                .with_colors(0)
        )
        .code,
        "invalid-options"
    );
    assert_eq!(
        mode(
            TracingOptions::new()
                .with_mode(TracingMode::BlackAndWhite)
                .with_strokes(true)
                .with_stroke_width(0.0)
        )
        .code,
        "invalid-options"
    );
    // The exact pipeline's own validation still fires for the default mode.
    assert_eq!(
        mode(TracingOptions::new().with_simplify_tolerance(-1.0)).code,
        "invalid-options"
    );
}

#[test]
fn enhanced_continuous_tone_smoothing_is_loud() {
    // A 40x40 two-axis colour ramp has 1600 distinct colours: continuous tone.
    let (w, h) = (40u32, 40u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.push([(x * 6) as u8, (y * 6) as u8, ((x + y) * 3) as u8, 255]);
        }
    }
    let surface = rgba_surface(w, h, &pixels);
    let options = TracingOptions::new()
        .with_mode(TracingMode::Color)
        .with_palette(TracingPalette::Limited)
        .with_colors(4)
        .with_noise(4);
    let (traced, report) = trace(&surface, &options).expect("trace succeeds");
    let codes = loss_codes(&report);
    assert!(codes.contains(&"smooth-filter"), "{report}");
    assert!(codes.contains(&"color-quantization"), "{report}");
    assert!(codes.contains(&"color-bands"), "{report}");
    assert!(!traced.items.is_empty());
    let rerasterized = rasterize_ok(&traced);
    let out = rerasterized.rgba8_pixels().expect("RGBA-8");
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] > 0));
}
