//! eikogram-level tests for the `pathops` module: `PathData` <-> `PathGeometry`
//! adapters, SVG/PDF/EMF-shaped segment lists, outline stroke and offset
//! through the adapters, and property checks over the adapted operations.
#![cfg(feature = "pathops")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pathops/common/mod.rs"]
mod common;

use eikogram::pathops::geom::corners::cut_corners;
use eikogram::pathops::geom::hit::{distance_to_outline, fill_contains, stroke_contains};
use eikogram::pathops::geom::kurbo::ParamCurve;
use eikogram::pathops::geom::{
    flatten, shapes, Anchor, FillRule, PathData, Point, Rect, SubPath, Vec2,
};
use eikogram::pathops::*;
use eikogram::{CoordJoin, PathGeometry, Segment};
use proptest::prelude::*;

const NZ: FillRule = FillRule::NonZero;

/// An SVG-style path: `M 10 10 L 90 10 C 90 40 70 60 40 60 A 20 20 0 0 1 10 40 Z`.
fn svg_geometry() -> PathGeometry {
    PathGeometry {
        segments: vec![
            Segment::MoveTo { x: 10.0, y: 10.0 },
            Segment::LineTo { x: 90.0, y: 10.0 },
            Segment::CubicTo {
                x1: 90.0,
                y1: 40.0,
                x2: 70.0,
                y2: 60.0,
                x: 40.0,
                y: 60.0,
            },
            Segment::ArcTo {
                rx: 20.0,
                ry: 20.0,
                rotation: 0.0,
                large: false,
                sweep: true,
                x: 10.0,
                y: 40.0,
            },
            Segment::Close,
        ],
        join: CoordJoin::Sequence,
    }
}

/// A PDF-style path (m/l/c/h) over the same segment vocabulary.
fn pdf_geometry() -> PathGeometry {
    PathGeometry {
        segments: vec![
            Segment::MoveTo { x: 20.0, y: 20.0 },
            Segment::LineTo { x: 80.0, y: 20.0 },
            Segment::CubicTo {
                x1: 80.0,
                y1: 50.0,
                x2: 60.0,
                y2: 70.0,
                x: 40.0,
                y: 70.0,
            },
            Segment::LineTo { x: 20.0, y: 70.0 },
            Segment::Close,
        ],
        join: CoordJoin::Sequence,
    }
}

/// An EMF-style path: MoveToEx, LineTo, PolyBezierTo, CloseFigure.
fn emf_geometry() -> PathGeometry {
    PathGeometry {
        segments: vec![
            Segment::MoveTo { x: 0.0, y: 0.0 },
            Segment::LineTo { x: 100.0, y: 0.0 },
            Segment::CubicTo {
                x1: 100.0,
                y1: 30.0,
                x2: 130.0,
                y2: 50.0,
                x: 150.0,
                y: 50.0,
            },
            Segment::LineTo { x: 150.0, y: 100.0 },
            Segment::LineTo { x: 0.0, y: 100.0 },
            Segment::Close,
        ],
        join: CoordJoin::Tuple,
    }
}

fn rect_path(x: f64, y: f64, w: f64, h: f64) -> PathData {
    let mut g = PathGeometry::new(CoordJoin::Tuple);
    g.push(Segment::MoveTo { x, y });
    g.push(Segment::LineTo { x: x + w, y });
    g.push(Segment::LineTo { x: x + w, y: y + h });
    g.push(Segment::LineTo { x, y: y + h });
    g.push(Segment::Close);
    PathData::from_path_geometry(&g)
}

fn close(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * a.abs().max(b.abs()).max(1.0)
}

#[test]
fn segments_round_trip_exactly_through_path_data() {
    for geometry in [svg_geometry(), pdf_geometry(), emf_geometry()] {
        let data = PathData::from_path_geometry(&geometry);
        let back = data.to_path_geometry_with_join(geometry.join);
        assert_eq!(back.join, geometry.join);
        // Without ArcTo, the round trip is exact in both directions.
        if !geometry
            .segments
            .iter()
            .any(|s| matches!(s, Segment::ArcTo { .. }))
        {
            assert_eq!(back.segments, geometry.segments);
        }
        // PathData -> PathGeometry -> PathData is the identity on anchors.
        let again = PathData::from_path_geometry(&back);
        assert_eq!(again, data);
        // The `From` impls and inherent methods agree.
        assert_eq!(PathData::from(&geometry), data);
        assert_eq!(PathGeometry::from(&data), data.to_path_geometry());
        assert_eq!(geometry.to_path_data(), data);
        assert_eq!(
            PathGeometry::from_path_data(&data, geometry.join).segments,
            back.segments
        );
    }
}

#[test]
fn svg_geometry_anchor_and_bounds_round_trip() {
    let geometry = svg_geometry();
    let data = geometry.to_path_data();
    assert_eq!(data.subpaths.len(), 1);
    assert!(data.subpaths[0].closed);
    // Start, line end, cubic end, the arc's quarter-turn split and arc end.
    assert_eq!(data.anchor_count(), 5);
    let b = data.bounds().unwrap();
    // The arc bulges past the endpoint box on the left and below the cubic's end.
    assert!(b.x0 <= 10.0 + 1e-9 && b.x0 > 0.0, "{b:?}");
    assert!(close(b.x1, 90.0, 1e-9), "{b:?}");
    assert!(close(b.y0, 10.0, 1e-9), "{b:?}");
    assert!(b.y1 >= 60.0 - 1e-9 && b.y1 < 70.0, "{b:?}");
    // Area is positive (clockwise on the y-down page) and the cubic/arc
    // curves keep the shape far from the straight-sided hull.
    let area = data.subpaths[0].signed_area();
    assert!(area > 0.0, "{area}");
    assert!(area < 80.0 * 50.0);
}

#[test]
fn emf_and_pdf_geometries_round_trip_with_expected_bounds() {
    let pdf = pdf_geometry().to_path_data();
    let b = pdf.bounds().unwrap();
    assert!(close(b.x0, 20.0, 1e-9) && close(b.x1, 80.0, 1e-9));
    assert!(close(b.y0, 20.0, 1e-9) && close(b.y1, 70.0, 1e-9));
    let emf = emf_geometry().to_path_data();
    let b = emf.bounds().unwrap();
    assert!(close(b.x0, 0.0, 1e-9) && close(b.x1, 150.0, 1e-9));
    assert!(close(b.y0, 0.0, 1e-9) && close(b.y1, 100.0, 1e-9));
    let emf_area = emf.subpaths[0].signed_area();
    // The cubic bulges outside the straight chord, so the area passes the
    // 12,500 of the chord-sided polygon.
    assert!(emf_area > 12_500.0 && emf_area < 13_500.0, "{emf_area}");
}

#[test]
fn arc_to_segments_stay_on_the_ellipse() {
    let mut g = PathGeometry::new(CoordJoin::Tuple);
    g.push(Segment::MoveTo { x: 100.0, y: 50.0 });
    g.push(Segment::ArcTo {
        rx: 60.0,
        ry: 30.0,
        rotation: 0.0,
        large: false,
        sweep: true,
        x: 40.0,
        y: 80.0,
    });
    let data = g.to_path_data();
    assert!(data.anchor_count() >= 2);
    let bp = data.to_bezpath();
    let mut n = 0usize;
    flatten(bp.iter(), 1e-2, |el| {
        let p = match el {
            eikogram::pathops::geom::PathEl::MoveTo(p)
            | eikogram::pathops::geom::PathEl::LineTo(p) => p,
            _ => return,
        };
        // Centered at (40, 50): the end of the arc's centre from the
        // SVG parameterisation ((x0+x1)/2, (y0+y1)/2) plus the offset.
        let cx = 40.0;
        let cy = 50.0;
        let d = ((p.x - cx) / 60.0).powi(2) + ((p.y - cy) / 30.0).powi(2);
        assert!((d - 1.0).abs() < 0.01, "{p:?} d={d}");
        n += 1;
    });
    assert!(n > 2);
}

#[test]
fn open_paths_stay_open_and_filled_paths_close() {
    let open = PathGeometry {
        segments: vec![
            Segment::MoveTo { x: 0.0, y: 0.0 },
            Segment::LineTo { x: 30.0, y: 0.0 },
            Segment::LineTo { x: 30.0, y: 10.0 },
        ],
        join: CoordJoin::Tuple,
    };
    let data = open.to_path_data();
    assert!(!data.subpaths[0].closed);
    assert_eq!(data.to_path_geometry().segments, open.segments);
    // Fill containment closes an open subpath implicitly, as the fill does.
    let bp = data.to_bezpath();
    assert!(fill_contains(&bp, NZ, Point::new(25.0, 5.0)));
    assert!(!fill_contains(&bp, NZ, Point::new(5.0, 5.0)));
}

#[test]
fn outline_stroke_of_format_geometries_extends_the_bounds() {
    for geometry in [svg_geometry(), pdf_geometry(), emf_geometry()] {
        let data = geometry.to_path_data();
        let original = data.bounds().unwrap();
        let width = 4.0;
        let outlined = outline_stroke(&data, width, Cap::Round, Join::Round, 4.0);
        assert!(!outlined.is_empty());
        let grow = outlined.bounds().unwrap();
        // Round joins/caps extend no further than half the stroke width.
        assert!(grow.x0 >= original.x0 - width / 2.0 - 1e-3, "{grow:?}");
        assert!(grow.y0 >= original.y0 - width / 2.0 - 1e-3, "{grow:?}");
        assert!(grow.x1 <= original.x1 + width / 2.0 + 1e-3, "{grow:?}");
        assert!(grow.y1 <= original.y1 + width / 2.0 + 1e-3, "{grow:?}");
        // And by close to that, since the outline is a stroke of the whole path.
        assert!(
            close(grow.x1 - grow.x0, original.width() + width, 2e-2),
            "{grow:?}"
        );
        // It converts back to a closed PathGeometry with curves around the joins.
        let back = outlined.to_path_geometry();
        assert!(back.segments.contains(&Segment::Close));
        assert!(back
            .segments
            .iter()
            .any(|s| matches!(s, Segment::CubicTo { .. })));
        let filled = area(&outlined, NZ);
        // The outline is the stroke band around the centreline: its area is
        // about perimeter * width (Steiner), and every boundary point lies
        // within half the stroke width of the source outline.
        let perimeter = ArcPath::new(&data).len();
        assert!(
            close(filled, perimeter * width, 0.15),
            "{filled} vs {} for perimeter {perimeter}",
            perimeter * width
        );
        let source_bp = data.to_bezpath();
        let mut samples = 0usize;
        flatten(outlined.to_bezpath().iter(), 0.05, |el| match el {
            eikogram::pathops::geom::PathEl::MoveTo(p)
            | eikogram::pathops::geom::PathEl::LineTo(p) => {
                samples += 1;
                assert!(
                    distance_to_outline(&source_bp, p) <= width / 2.0 + 1e-2,
                    "{p:?} is not within half the stroke width of the source"
                );
            }
            _ => {}
        });
        assert!(samples > 4);
    }
}

#[test]
fn outline_stroke_of_a_line_has_caps_and_expected_area() {
    let line = PathGeometry {
        segments: vec![
            Segment::MoveTo { x: 0.0, y: 0.0 },
            Segment::LineTo { x: 100.0, y: 0.0 },
        ],
        join: CoordJoin::Tuple,
    };
    let data = line.to_path_data();
    let outlined = outline_stroke(&data, 4.0, Cap::Round, Join::Round, 4.0);
    let b = outlined.bounds().unwrap();
    assert!(close(b.x0, -2.0, 1e-2) && close(b.x1, 102.0, 1e-2), "{b:?}");
    assert!(close(b.y0, -2.0, 1e-2) && close(b.y1, 2.0, 1e-2), "{b:?}");
    let expected = 100.0 * 4.0 + std::f64::consts::PI * 2.0 * 2.0;
    assert!(
        close(area(&outlined, NZ), expected, 2e-2),
        "{}",
        area(&outlined, NZ)
    );

    // Butt caps stop at the endpoints.
    let butt = outline_stroke(&data, 4.0, Cap::Butt, Join::Round, 4.0);
    let b = butt.bounds().unwrap();
    assert!(close(b.x0, 0.0, 1e-2) && close(b.x1, 100.0, 1e-2), "{b:?}");
    assert!(close(area(&butt, NZ), 400.0, 1e-2));
}

#[test]
fn offset_path_outset_and_inset_a_rectangle_through_the_adapter() {
    let geometry = PathGeometry {
        segments: vec![
            Segment::MoveTo { x: 0.0, y: 0.0 },
            Segment::LineTo { x: 100.0, y: 0.0 },
            Segment::LineTo { x: 100.0, y: 50.0 },
            Segment::LineTo { x: 0.0, y: 50.0 },
            Segment::Close,
        ],
        join: CoordJoin::Tuple,
    };
    let data = geometry.to_path_data();
    let out = offset_path(&data, 5.0, Join::Miter, 4.0);
    let b = out.bounds().unwrap();
    assert!(close(b.x0, -5.0, 1e-6) && close(b.x1, 105.0, 1e-6), "{b:?}");
    assert!(close(b.y0, -5.0, 1e-6) && close(b.y1, 55.0, 1e-6), "{b:?}");
    assert!(close(area(&out, NZ), 110.0 * 60.0, 1e-6));
    let inset = offset_path(&data, -5.0, Join::Miter, 4.0);
    let b = inset.bounds().unwrap();
    assert!(close(b.x0, 5.0, 1e-6) && close(b.x1, 95.0, 1e-6), "{b:?}");
    assert!(close(area(&inset, NZ), 90.0 * 40.0, 1e-6));
    // `try_offset_path` rejects non-finite input.
    let mut bad = data.clone();
    bad.subpaths[0].anchors[0].p = Point::new(f64::NAN, 0.0);
    assert_eq!(
        try_offset_path(&bad, 5.0, Join::Miter, 4.0),
        Err(PathOpsError::NonFinite)
    );
}

#[test]
fn simplify_collapses_collinear_points_and_keeps_the_shape() {
    let mut g = PathGeometry::new(CoordJoin::Tuple);
    g.push(Segment::MoveTo { x: 0.0, y: 0.0 });
    for i in 1..=20 {
        g.push(Segment::LineTo {
            x: i as f64 * 5.0,
            y: 0.0,
        });
    }
    g.push(Segment::LineTo { x: 100.0, y: 0.0 });
    g.push(Segment::LineTo { x: 100.0, y: 60.0 });
    for i in 1..=20 {
        g.push(Segment::LineTo {
            x: 100.0 - i as f64 * 5.0,
            y: 60.0,
        });
    }
    g.push(Segment::Close);
    let data = g.to_path_data();
    assert!(data.anchor_count() > 40);
    let simple = simplify(&data, 0.01);
    assert!(simple.anchor_count() <= 6, "{}", simple.anchor_count());
    assert!(close(area(&simple, NZ), 6000.0, 1e-6));
    // The simpler path converts back to a PathGeometry that can be serialized
    // as a compact path.
    let back = simple.to_path_geometry();
    assert!(back.segments.len() <= 9);
    // simplify_with honours its options and keeps the corner.
    let opts = SimplifyOptions {
        tolerance: 0.01,
        ..Default::default()
    };
    assert_eq!(
        simplify_with(&data, &opts).anchor_count(),
        simple.anchor_count()
    );
}

#[test]
fn simplify_fits_a_sampled_cubic() {
    let mut g = PathGeometry::new(CoordJoin::Tuple);
    g.push(Segment::MoveTo { x: 0.0, y: 0.0 });
    g.push(Segment::CubicTo {
        x1: 0.0,
        y1: 50.0,
        x2: 100.0,
        y2: 50.0,
        x: 100.0,
        y: 0.0,
    });
    let data = g.to_path_data();
    let mut line = g.clone();
    line.segments = vec![
        Segment::MoveTo { x: 0.0, y: 0.0 },
        Segment::CubicTo {
            x1: 0.0,
            y1: 50.0,
            x2: 100.0,
            y2: 50.0,
            x: 100.0,
            y: 0.0,
        },
    ];
    // A cubic sampled into many line segments simplifies back to one or two
    // curves within a tight tolerance.
    let mut dense = PathData::default();
    let bp = line.to_path_data().to_bezpath();
    let seg = bp.segments().next().unwrap();
    let mut sp = SubPath::new(vec![Anchor::corner(seg.eval(0.0))], false);
    for i in 1..=100 {
        sp.anchors.push(Anchor::corner(seg.eval(i as f64 / 100.0)));
    }
    dense.subpaths.push(sp);
    assert!(dense.anchor_count() == 101);
    // The dense polyline turns into a few cubic curves; the tolerance has to
    // absorb the chord sampling of the source curve.
    let fitted = simplify(&dense, 0.05);
    assert!(
        fitted.anchor_count() <= 8,
        "{} anchors from {}",
        fitted.anchor_count(),
        dense.anchor_count()
    );
    // Every original sample is within tolerance of the fitted outline.
    let bp = fitted.to_bezpath();
    for i in 0..=100 {
        let p = seg.eval(i as f64 / 100.0);
        assert!(distance_to_outline(&bp, p) <= 0.05 + 1e-3, "{p:?}");
    }
    assert!(data.anchor_count() == 2);
}

#[test]
fn cut_corners_rounds_a_rectangle() {
    let data = rect_path(0.0, 0.0, 100.0, 60.0);
    let (rounded, _) = cut_corners(&data, &[10.0; 4], &[]);
    assert!(rounded.anchor_count() > 4);
    let b = rounded.bounds().unwrap();
    assert!(close(b.x0, 0.0, 1e-6) && close(b.x1, 100.0, 1e-6), "{b:?}");
    assert!(close(b.y0, 0.0, 1e-6) && close(b.y1, 60.0, 1e-6), "{b:?}");
    let a = area(&rounded, NZ);
    // Four quarter-circle corners cut ~4 * (100 - 25π) from the 100x60 rectangle.
    let expected = 6000.0 - 4.0 * 100.0 + std::f64::consts::PI * 100.0;
    assert!(close(a, expected, 1e-3), "{a} vs {expected}");
    // A chamfer cuts straight corners.
    let (chamfered, _) = cut_corners(
        &data,
        &[10.0; 4],
        &[eikogram::pathops::geom::shapes::CornerKind::Chamfer; 4],
    );
    assert!(close(area(&chamfered, NZ), 6000.0 - 4.0 * 50.0, 1e-3));
}

#[test]
fn recognize_identifies_shapes_from_sampled_outlines() {
    use eikogram::pathops::geom::recognize::{recognize, Recognized};
    // Sample a rectangle's outline.
    let rect = rect_path(20.0, 30.0, 100.0, 60.0);
    let bp = rect.to_bezpath();
    let mut pts = Vec::new();
    flatten(bp.iter(), 0.1, |el| match el {
        eikogram::pathops::geom::PathEl::MoveTo(p) | eikogram::pathops::geom::PathEl::LineTo(p) => {
            pts.push(p)
        }
        _ => {}
    });
    // `recognize` expects a dense freehand stroke; densify each edge.
    let mut dense = vec![pts[0]];
    for w in pts.windows(2) {
        for k in 1..=12 {
            dense.push(w[0].lerp(w[1], k as f64 / 12.0));
        }
    }
    match recognize(&dense) {
        Some(Recognized::Rectangle { rect: r, .. }) => {
            assert!(close(r.width(), 100.0, 5e-2), "{r:?}");
            assert!(close(r.height(), 60.0, 5e-2), "{r:?}");
        }
        other => panic!("expected a rectangle, got {other:?}"),
    }
    // A line is recognised as a line.
    let line: Vec<Point> = (0..=60)
        .map(|i| Point::new(i as f64 * 2.0, i as f64 * 0.5))
        .collect();
    assert!(matches!(recognize(&line), Some(Recognized::Line { .. })));
    // A circle is recognised as an ellipse.
    let circle: Vec<Point> = (0..=200)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / 200.0;
            Point::new(100.0 + 50.0 * a.cos(), 100.0 + 50.0 * a.sin())
        })
        .collect();
    assert!(matches!(
        recognize(&circle),
        Some(Recognized::Ellipse { .. })
    ));
}

#[test]
fn boolean_ops_work_on_path_geometries() {
    let mut a = PathGeometry::new(CoordJoin::Tuple);
    a.push(Segment::MoveTo { x: 0.0, y: 0.0 });
    a.push(Segment::LineTo { x: 10.0, y: 0.0 });
    a.push(Segment::LineTo { x: 10.0, y: 10.0 });
    a.push(Segment::LineTo { x: 0.0, y: 10.0 });
    a.push(Segment::Close);
    let mut b = PathGeometry::new(CoordJoin::Tuple);
    b.push(Segment::MoveTo { x: 5.0, y: 5.0 });
    b.push(Segment::LineTo { x: 15.0, y: 5.0 });
    b.push(Segment::LineTo { x: 15.0, y: 15.0 });
    b.push(Segment::LineTo { x: 5.0, y: 15.0 });
    b.push(Segment::Close);
    let pa = a.to_path_data();
    let pb = b.to_path_data();
    let cases = [
        (BoolOp::Union, 175.0),
        (BoolOp::Intersect, 25.0),
        (BoolOp::Difference, 75.0),
        (BoolOp::Xor, 150.0),
    ];
    for (op, expected) in cases {
        let out = boolean(&pa, NZ, &pb, NZ, op);
        assert!(
            close(area(&out, NZ), expected, 1e-9),
            "{op:?}: {}",
            area(&out, NZ)
        );
        // And through the segment adapters in both directions.
        let geom = out.to_path_geometry();
        assert!(geom.segments.contains(&Segment::Close));
        let again = PathData::from_path_geometry(&geom);
        assert!(close(area(&again, NZ), expected, 1e-9));
        assert_eq!(
            try_boolean(&pa, NZ, &pb, NZ, op, DEFAULT_PRECISION).unwrap(),
            out
        );
    }
    // Invalid coordinates are reported, not panicked on.
    let mut bad = pa.clone();
    bad.subpaths[0].anchors[0].p.x = f64::INFINITY;
    assert_eq!(
        try_boolean(&bad, NZ, &pb, NZ, BoolOp::Union, DEFAULT_PRECISION),
        Err(PathOpsError::NonFinite)
    );
    // Many-shape union.
    let mut u = vec![(&pa, NZ), (&pb, NZ)];
    let third = rect_path(20.0, 0.0, 10.0, 10.0);
    u.push((&third, NZ));
    let all = unite_all(&u);
    assert!(close(area(&all, NZ), 275.0, 1e-9), "{}", area(&all, NZ));
}

#[test]
fn pathfinder_regions_live_paint_and_adjacency_smoke() {
    let s1 = Shape::new(rect_path(0.0, 0.0, 20.0, 20.0), NZ, 1);
    let s2 = Shape::new(rect_path(10.0, 0.0, 20.0, 20.0), NZ, 2);
    let united = pathfinder(PathfinderOp::Unite, &[s1.clone(), s2.clone()]);
    assert_eq!(united.len(), 1);
    assert_eq!(united[0].key, 2);
    assert!(close(area(&united[0].path, NZ), 600.0, 1e-9));
    let faces = regions(&[s1.clone(), s2.clone()]);
    assert_eq!(faces.len(), 3);
    let merged = merge_regions(&faces.iter().collect::<Vec<_>>());
    assert!(close(area(&merged, NZ), 600.0, 1e-9));
    assert!(region_at(&[s1.clone(), s2.clone()], Point::new(5.0, 10.0)).is_some());

    // Live Paint: two crossing lines enclose no region, but a line across a
    // rectangle splits its face.
    let line = PathData::single(SubPath::new(
        vec![
            Anchor::corner(Point::new(10.0, -5.0)),
            Anchor::corner(Point::new(10.0, 25.0)),
        ],
        false,
    ));
    let rect_shape = Shape::new(rect_path(0.0, 0.0, 20.0, 20.0), NZ, 1);
    let (lp_faces, edges) = live_paint(&[rect_shape, Shape::new(line, NZ, 2)]);
    assert_eq!(lp_faces.len(), 2);
    assert!(!edges.is_empty());
    let adj = adjacency(
        &[
            Shape::new(rect_path(0.0, 0.0, 20.0, 20.0), NZ, 1),
            Shape::new(
                PathData::single(SubPath::new(
                    vec![
                        Anchor::corner(Point::new(10.0, -5.0)),
                        Anchor::corner(Point::new(10.0, 25.0)),
                    ],
                    false,
                )),
                NZ,
                2,
            ),
        ],
        DEFAULT_PRECISION,
    )
    .unwrap();
    assert!(adj.faces.len() >= 2);
}

#[test]
fn arc_path_walks_an_adapted_geometry() {
    let data = emf_geometry().to_path_data();
    let arc = ArcPath::new(&data);
    assert!(arc.len() > 0.0);
    assert!(!arc.is_empty());
    assert!(arc.is_closed());
    let (p0, _) = arc.at(0.0);
    let (p1, _) = arc.at(arc.len());
    assert!(p0.distance(p1) < 1e-6, "{p0:?} {p1:?}");
    let mid = arc.at(arc.len() / 2.0).0;
    let b = data.bounds().unwrap();
    assert!(
        mid.x >= b.x0 - 1e-6
            && mid.x <= b.x1 + 1e-6
            && mid.y >= b.y0 - 1e-6
            && mid.y <= b.y1 + 1e-6,
        "{mid:?} in {b:?}"
    );
    let f = arc.fraction_at(Point::new(100.0, 0.0)).unwrap();
    assert!((0.0..1.0).contains(&f), "{f}");
}

#[test]
fn containment_and_flattening_on_adapted_geometry() {
    let data = rect_path(0.0, 0.0, 100.0, 50.0);
    let bp = data.to_bezpath();
    assert!(fill_contains(&bp, NZ, Point::new(50.0, 25.0)));
    assert!(!fill_contains(&bp, NZ, Point::new(150.0, 25.0)));
    assert!(stroke_contains(&bp, 4.0, 0.0, Point::new(50.0, 0.0)));
    assert!(!stroke_contains(&bp, 4.0, 0.0, Point::new(50.0, 10.0)));
    assert!(close(
        distance_to_outline(&bp, Point::new(50.0, 10.0)),
        10.0,
        1e-9
    ));
    assert!(close(area(&data, NZ), 5000.0, 1e-9));
    // Flattening a BezPath through the bounded helper produces line segments.
    let mut lines = 0usize;
    flatten(bp.iter(), 0.25, |el| {
        if matches!(el, eikogram::pathops::geom::PathEl::LineTo(_)) {
            lines += 1;
        }
    });
    assert!(lines >= 4);
}

#[test]
fn fit_cubics_fits_samples_within_tolerance() {
    // Quarter circle of radius 40 about the origin.
    let pts: Vec<Point> = (0..=40)
        .map(|i| {
            let a = std::f64::consts::FRAC_PI_2 * i as f64 / 40.0;
            Point::new(40.0 * a.cos(), 40.0 * a.sin())
        })
        .collect();
    let curves = fit_cubics(&pts, Vec2::new(0.0, 1.0), Vec2::new(-1.0, 0.0), 0.05);
    assert!(!curves.is_empty() && curves.len() <= 8, "{}", curves.len());
    assert!(curves[0].p0.distance(*pts.first().unwrap()) < 1e-9);
    assert!(curves.last().unwrap().p3.distance(*pts.last().unwrap()) < 1e-9);
    // Every sample lies close to the fitted chain.
    let mut bp = eikogram::pathops::geom::BezPath::new();
    bp.move_to(curves[0].p0);
    for c in &curves {
        bp.curve_to(c.p1, c.p2, c.p3);
    }
    for p in &pts {
        assert!(distance_to_outline(&bp, *p) <= 0.1, "{p:?}");
    }
    let through = fit_cubics_through(&pts, Vec2::new(0.0, 1.0), Vec2::new(-1.0, 0.0), 0.05);
    assert!(!through.is_empty());
}

#[test]
fn flatten_bounds_curve_segments() {
    let mut count = 0usize;
    let wild = [
        eikogram::pathops::geom::PathEl::MoveTo(Point::ZERO),
        eikogram::pathops::geom::PathEl::CurveTo(
            Point::new(1e15, -1e15),
            Point::new(-1e15, 1e15),
            Point::new(1.0, 0.0),
        ),
    ];
    flatten(wild.iter().copied(), 0.25, |_| count += 1);
    assert!((2..3 * 4096).contains(&count), "{count}");
}

#[test]
fn shapes_generate_and_convert() {
    let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 60.0));
    let g = circle.to_path_geometry();
    assert!(g.segments.len() >= 4);
    assert!(g.segments.contains(&Segment::Close));
    let back = g.to_path_data();
    assert!(close(
        area(&back, NZ),
        std::f64::consts::PI * 50.0 * 30.0,
        1e-2
    ));
    let poly = shapes::polygon(Point::new(50.0, 50.0), 40.0, 6, 0.0);
    let g = poly.to_path_geometry();
    // The closing side is drawn by `Close`, so five `LineTo` segments.
    assert_eq!(
        g.segments
            .iter()
            .filter(|s| matches!(s, Segment::LineTo { .. }))
            .count(),
        5
    );
    assert_eq!(
        g.segments
            .iter()
            .filter(|s| matches!(s, Segment::Close))
            .count(),
        1
    );
}

proptest! {
    #![proptest_config(common::config(64))]

    #[test]
    fn rectangle_geometries_round_trip_and_boolean_areas_hold(
        a in (-100.0f64..100.0, -100.0f64..100.0, 1.0f64..120.0, 1.0f64..120.0),
        b in (-100.0f64..100.0, -100.0f64..100.0, 1.0f64..120.0, 1.0f64..120.0),
    ) {
        let pa = rect_path(a.0, a.1, a.2, a.3);
        let pb = rect_path(b.0, b.1, b.2, b.3);
        let u = boolean(&pa, NZ, &pb, NZ, BoolOp::Union);
        let i = boolean(&pa, NZ, &pb, NZ, BoolOp::Intersect);
        let au = area(&u, NZ);
        let ai = area(&i, NZ);
        let ea = a.2 * a.3;
        let eb = b.2 * b.3;
        prop_assert!((au + ai - (ea + eb)).abs() < 1e-6 * (ea + eb + 1.0), "{au} + {ai} != {ea} + {eb}");
        // Round trip through the eikogram segment adapters preserves the area.
        let gu = u.to_path_geometry();
        prop_assert!(gu.segments.contains(&Segment::Close));
        let back = PathData::from_path_geometry(&gu);
        prop_assert!((area(&back, NZ) - au).abs() < 1e-6 * (au + 1.0));
    }

    #[test]
    fn cubic_chains_round_trip_through_path_geometry(
        b in proptest::collection::vec((0.0f64..100.0, 0.0f64..100.0, 0.0f64..100.0, 0.0f64..100.0), 1..8),
    ) {
        let mut g = PathGeometry::new(CoordJoin::Tuple);
        g.push(Segment::MoveTo { x: 0.0, y: 0.0 });
        let mut p = Point::new(0.0, 0.0);
        for (x1, y1, x2, y2) in &b {
            // Endpoints in the same neighbourhood keep the handles bounded.
            let end = Point::new(x1.clamp(0.0, 100.0), y2.clamp(0.0, 100.0));
            g.push(Segment::CubicTo {
                x1: *x1,
                y1: *y1,
                x2: *x2,
                y2: *y2,
                x: end.x,
                y: end.y,
            });
            p = end;
        }
        g.push(Segment::Close);
        let data = g.to_path_data();
        let back = data.to_path_geometry();
        prop_assert_eq!(&back.segments, &g.segments);
        prop_assert_eq!(PathData::from_path_geometry(&back), data);
        let _ = p;
    }
}
