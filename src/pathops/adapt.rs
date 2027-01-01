//! Adapters between eikogram's format-neutral [`PathGeometry`] segment list
//! and the anchor-based [`PathData`] model used by the path operations.
//!
//! [`PathGeometry`] carries authored segments in output space (document
//! pixels, y down) with `MoveTo`/`LineTo`/`CubicTo`/`ArcTo`/`Close`;
//! [`PathData`] stores subpaths as anchors with absolute in/out handle
//! positions. Straight segments become anchors without handles, cubic
//! segments become handles on the two end anchors, and elliptical arcs
//! (`ArcTo`) are decomposed into cubic segments with the SVG endpoint-to-centre
//! parameterisation. The reverse conversion emits `LineTo` for a segment
//! whose handles are retracted and `CubicTo` otherwise. As in eikogram's
//! tracing output, the final straight piece of a closed subpath back to its
//! first anchor is drawn by `Close` and not repeated as a `LineTo`.
//!
//! Both directions preserve the drawn geometry; the anchor form additionally
//! keeps the anchor kinds (corner/smooth) the classifiers in
//! [`geom::path`](crate::pathops::geom::path) compute.

use kurbo::{BezPath, Point};

use crate::geometry::{CoordJoin, PathGeometry, Segment};
use crate::pathops::geom::path::PathData;

/// Convert an eikogram [`PathGeometry`] into the anchor-based [`PathData`].
///
/// Elliptical arcs are decomposed into cubic segments (at most a quarter turn
/// each), following the SVG arc rules: non-finite inputs are ignored, a zero
/// radius is a straight line, and an arc whose endpoints coincide draws
/// nothing. Each resulting subpath is closed when the segment list contains a
/// `Close`; a closing anchor that duplicates the start anchor is merged into
/// it.
#[must_use]
pub fn path_geometry_to_path_data(geometry: &PathGeometry) -> PathData {
    let mut bp = BezPath::new();
    let mut current = Point::ZERO;
    let mut subpath_start = current;
    let mut started = false;
    let mut emitted = false;
    for segment in &geometry.segments {
        match *segment {
            Segment::MoveTo { x, y } => {
                let p = Point::new(x, y);
                bp.move_to(p);
                current = p;
                subpath_start = p;
                started = true;
                emitted = true;
            }
            Segment::LineTo { x, y } => {
                if !started {
                    bp.move_to(current);
                    started = true;
                }
                let p = Point::new(x, y);
                bp.line_to(p);
                current = p;
                emitted = true;
            }
            Segment::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                if !started {
                    bp.move_to(current);
                    started = true;
                }
                let c1 = Point::new(x1, y1);
                let c2 = Point::new(x2, y2);
                let p = Point::new(x, y);
                bp.curve_to(c1, c2, p);
                current = p;
                emitted = true;
            }
            Segment::ArcTo {
                rx,
                ry,
                rotation,
                large,
                sweep,
                x,
                y,
            } => {
                if !started {
                    bp.move_to(current);
                    started = true;
                }
                let to = Point::new(x, y);
                if rx.abs() == 0.0 || ry.abs() == 0.0 {
                    // Degenerate radii: the arc is a straight line.
                    bp.line_to(to);
                } else if let Some(cubics) =
                    arc_to_cubics(current, to, rx, ry, rotation, large, sweep)
                {
                    for (c1, c2, p) in cubics {
                        bp.curve_to(c1, c2, p);
                    }
                }
                current = to;
                emitted = true;
            }
            Segment::Close => {
                if started {
                    bp.close_path();
                }
                started = false;
                current = subpath_start;
            }
        }
    }
    if !emitted {
        return PathData::default();
    }
    PathData::from_bezpath(&bp)
}

/// Convert anchor-based [`PathData`] into an eikogram [`PathGeometry`].
///
/// The segment list carries [`CoordJoin::Tuple`] as its join style; use
/// [`path_data_to_path_geometry_with_join`] to choose the authoring join.
#[must_use]
pub fn path_data_to_path_geometry(path: &PathData) -> PathGeometry {
    path_data_to_path_geometry_with_join(path, CoordJoin::Tuple)
}

/// Convert anchor-based [`PathData`] into an eikogram [`PathGeometry`] with
/// the given coordinate join style.
///
/// Each subpath opens with `MoveTo` at its first anchor, then one `LineTo` or
/// `CubicTo` per segment (a segment whose handles are retracted is a line),
/// and ends with `Close` when the subpath is closed. A subpath with a single
/// anchor emits only its `MoveTo`.
#[must_use]
pub fn path_data_to_path_geometry_with_join(path: &PathData, join: CoordJoin) -> PathGeometry {
    let mut segments: Vec<Segment> = Vec::new();
    for sp in &path.subpaths {
        let Some(first) = sp.anchors.first() else {
            continue;
        };
        segments.push(Segment::MoveTo {
            x: first.p.x,
            y: first.p.y,
        });
        let count = sp.segment_count();
        for i in 0..count {
            let c = sp.segment(i);
            if sp.segment_is_line(i) {
                // A closed subpath's final straight piece back to the start is
                // drawn by `Close`, matching eikogram's own segment convention.
                if sp.closed && i + 1 == count {
                    continue;
                }
                segments.push(Segment::LineTo {
                    x: c.p3.x,
                    y: c.p3.y,
                });
            } else {
                segments.push(Segment::CubicTo {
                    x1: c.p1.x,
                    y1: c.p1.y,
                    x2: c.p2.x,
                    y2: c.p2.y,
                    x: c.p3.x,
                    y: c.p3.y,
                });
            }
        }
        if sp.closed {
            segments.push(Segment::Close);
        }
    }
    PathGeometry { segments, join }
}

impl PathData {
    /// Convert an eikogram [`PathGeometry`] into anchor-based path data.
    ///
    /// See [`path_geometry_to_path_data`].
    #[must_use]
    pub fn from_path_geometry(geometry: &PathGeometry) -> Self {
        path_geometry_to_path_data(geometry)
    }

    /// Convert this path to an eikogram [`PathGeometry`] with tuple join.
    ///
    /// See [`path_data_to_path_geometry`].
    #[must_use]
    pub fn to_path_geometry(&self) -> PathGeometry {
        path_data_to_path_geometry(self)
    }

    /// Convert this path to an eikogram [`PathGeometry`] with the given
    /// coordinate join style.
    #[must_use]
    pub fn to_path_geometry_with_join(&self, join: CoordJoin) -> PathGeometry {
        path_data_to_path_geometry_with_join(self, join)
    }
}

impl PathGeometry {
    /// Convert this segment list into anchor-based [`PathData`].
    ///
    /// See [`path_geometry_to_path_data`].
    #[must_use]
    pub fn to_path_data(&self) -> PathData {
        path_geometry_to_path_data(self)
    }

    /// Build a segment list for anchor-based [`PathData`].
    ///
    /// See [`path_data_to_path_geometry_with_join`].
    #[must_use]
    pub fn from_path_data(data: &PathData, join: CoordJoin) -> Self {
        path_data_to_path_geometry_with_join(data, join)
    }
}

impl From<&PathGeometry> for PathData {
    fn from(geometry: &PathGeometry) -> Self {
        path_geometry_to_path_data(geometry)
    }
}

impl From<PathGeometry> for PathData {
    fn from(geometry: PathGeometry) -> Self {
        path_geometry_to_path_data(&geometry)
    }
}

impl From<&PathData> for PathGeometry {
    fn from(path: &PathData) -> Self {
        path_data_to_path_geometry(path)
    }
}

impl From<PathData> for PathGeometry {
    fn from(path: PathData) -> Self {
        path_data_to_path_geometry(&path)
    }
}

/// Decompose an SVG elliptical arc from `from` to `to` into cubic Béziers
/// (each at most a quarter turn), returning `(c1, c2, end)` triples.
///
/// Implements the SVG 1.1 implementation notes F.6.5/F.6.6: radii too small
/// to span the endpoints are scaled up; a zero radius or coincident
/// endpoints yields no cubics (the caller keeps the straight line semantics
/// for a zero radius by way of the unchanged endpoint). Non-finite inputs
/// return `None`.
fn arc_to_cubics(
    from: Point,
    to: Point,
    rx: f64,
    ry: f64,
    rotation_degrees: f64,
    large_arc: bool,
    sweep: bool,
) -> Option<Vec<(Point, Point, Point)>> {
    let (x0, y0) = (from.x, from.y);
    let (x1, y1) = (to.x, to.y);
    if ![x0, y0, x1, y1, rx, ry, rotation_degrees]
        .iter()
        .all(|value| value.is_finite())
    {
        return None;
    }
    let mut rx = rx.abs();
    let mut ry = ry.abs();
    if (x0 - x1).abs() < 1e-12 && (y0 - y1).abs() < 1e-12 {
        return Some(Vec::new());
    }
    if rx == 0.0 || ry == 0.0 {
        // Degenerate radii: the arc is a straight line.
        return None;
    }
    let phi = rotation_degrees.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx2 = (x0 - x1) / 2.0;
    let dy2 = (y0 - y1) / 2.0;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;
    // Scale the radii up when they are too small to span the endpoints.
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
    }
    let rx_sq = rx * rx;
    let ry_sq = ry * ry;
    let x1p_sq = x1p * x1p;
    let y1p_sq = y1p * y1p;
    let numerator = rx_sq * ry_sq - rx_sq * y1p_sq - ry_sq * x1p_sq;
    let denominator = rx_sq * y1p_sq + ry_sq * x1p_sq;
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coefficient = sign * (numerator.max(0.0) / denominator).sqrt();
    let cxp = coefficient * rx * y1p / ry;
    let cyp = -coefficient * ry * x1p / rx;
    let center_x = cos_phi * cxp - sin_phi * cyp + (x0 + x1) / 2.0;
    let center_y = sin_phi * cxp + cos_phi * cyp + (y0 + y1) / 2.0;

    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta = angle(1.0, 0.0, ux, uy);
    let mut delta = angle(ux, uy, vx, vy);
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    if !theta.is_finite() || !delta.is_finite() {
        return None;
    }

    let segments = (delta.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = delta / segments as f64;
    let alpha = (4.0 / 3.0) * (step / 4.0).tan();
    let point = |t: f64| {
        let (sin_t, cos_t) = t.sin_cos();
        (
            center_x + cos_phi * rx * cos_t - sin_phi * ry * sin_t,
            center_y + sin_phi * rx * cos_t + cos_phi * ry * sin_t,
        )
    };
    let tangent = |t: f64| {
        let (sin_t, cos_t) = t.sin_cos();
        (
            -cos_phi * rx * sin_t - sin_phi * ry * cos_t,
            -sin_phi * rx * sin_t + cos_phi * ry * cos_t,
        )
    };
    let mut cubics = Vec::with_capacity(segments);
    for index in 0..segments {
        let t1 = theta + step * index as f64;
        let t2 = if index + 1 == segments {
            theta + delta
        } else {
            t1 + step
        };
        let (p1x, p1y) = point(t1);
        let (p2x, p2y) = if index + 1 == segments {
            (x1, y1)
        } else {
            point(t2)
        };
        let (d1x, d1y) = tangent(t1);
        let (d2x, d2y) = tangent(t2);
        cubics.push((
            Point::new(p1x + alpha * d1x, p1y + alpha * d1y),
            Point::new(p2x - alpha * d2x, p2y - alpha * d2y),
            Point::new(p2x, p2y),
        ));
    }
    Some(cubics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pathops::geom::kurbo::ParamCurve;
    use crate::pathops::geom::{flatten, hit::fill_contains, shapes, FillRule};

    fn close(a: Point, b: Point, eps: f64) -> bool {
        a.distance(b) <= eps
    }

    #[test]
    fn lines_and_cubics_round_trip() {
        let mut geometry = PathGeometry::new(CoordJoin::Sequence);
        geometry.push(Segment::MoveTo { x: 0.0, y: 0.0 });
        geometry.push(Segment::LineTo { x: 10.0, y: 0.0 });
        geometry.push(Segment::CubicTo {
            x1: 15.0,
            y1: 5.0,
            x2: 15.0,
            y2: 10.0,
            x: 10.0,
            y: 10.0,
        });
        geometry.push(Segment::Close);
        let data = PathData::from_path_geometry(&geometry);
        assert_eq!(data.subpaths.len(), 1);
        assert!(data.subpaths[0].closed);
        assert_eq!(data.anchor_count(), 3);
        let back = data.to_path_geometry_with_join(CoordJoin::Sequence);
        assert_eq!(back.join, CoordJoin::Sequence);
        assert_eq!(back.segments, geometry.segments);
        // And via the free functions / From impls.
        assert_eq!(path_geometry_to_path_data(&geometry), data);
        assert_eq!(PathData::from(&geometry), data);
        assert_eq!(PathGeometry::from(&data), path_data_to_path_geometry(&data));
        assert_eq!(geometry.to_path_data(), data);
    }

    #[test]
    fn multiple_subpaths_and_open_paths() {
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo { x: 0.0, y: 0.0 });
        geometry.push(Segment::LineTo { x: 5.0, y: 0.0 });
        geometry.push(Segment::MoveTo { x: 10.0, y: 10.0 });
        geometry.push(Segment::LineTo { x: 20.0, y: 10.0 });
        geometry.push(Segment::LineTo { x: 20.0, y: 20.0 });
        geometry.push(Segment::Close);
        let data = PathGeometry::from_path_data(&geometry.to_path_data(), CoordJoin::Tuple);
        assert_eq!(data.segments, geometry.segments);
        assert_eq!(data.to_path_data().subpaths.len(), 2);
        assert!(!data.to_path_data().subpaths[0].closed);
        assert!(data.to_path_data().subpaths[1].closed);
    }

    #[test]
    fn quarter_circle_arc_becomes_cubics_and_keeps_geometry() {
        // A quarter circle of radius 10 from (10, 0) to (0, 10), clockwise on
        // the y-down page (sweep = true).
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo { x: 10.0, y: 0.0 });
        geometry.push(Segment::ArcTo {
            rx: 10.0,
            ry: 10.0,
            rotation: 0.0,
            large: false,
            sweep: true,
            x: 0.0,
            y: 10.0,
        });
        let data = geometry.to_path_data();
        assert_eq!(data.subpaths.len(), 1);
        assert_eq!(data.anchor_count(), 2);
        // The midpoint of the arc lies close to the circle of radius 10.
        let bp = data.to_bezpath();
        let mid = bp.segments().next().unwrap().eval(0.5);
        let r = (mid.x * mid.x + mid.y * mid.y).sqrt();
        assert!((r - 10.0).abs() < 0.01, "radius {r}");
        // The adapter back to segments yields a cubic, not an arc.
        let back = data.to_path_geometry();
        assert!(back
            .segments
            .iter()
            .any(|s| matches!(s, Segment::CubicTo { .. })));
    }

    #[test]
    fn full_circle_and_large_arcs_are_decomposed_at_quarter_turns() {
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo { x: 10.0, y: 0.0 });
        geometry.push(Segment::ArcTo {
            rx: 10.0,
            ry: 10.0,
            rotation: 0.0,
            large: true,
            sweep: true,
            x: 10.0,
            y: 0.0,
        });
        // Coincident endpoints: no cubics are emitted, the point stays.
        let data = geometry.to_path_data();
        assert_eq!(data.anchor_count(), 1);

        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo { x: -10.0, y: 0.0 });
        geometry.push(Segment::ArcTo {
            rx: 10.0,
            ry: 10.0,
            rotation: 0.0,
            large: false,
            sweep: true,
            x: 10.0,
            y: 0.0,
        });
        // Semicircle: two quarter arcs.
        let data = geometry.to_path_data();
        assert_eq!(data.anchor_count(), 3);
        let bp = data.to_bezpath();
        let mut pts: Vec<Point> = Vec::new();
        flatten(bp.iter(), 1e-3, |el| match el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => pts.push(p),
            _ => {}
        });
        assert!(!pts.is_empty());
        for p in pts {
            assert!(close(p, Point::ZERO, 10.51), "{p:?}");
        }
        // Every point on the semicircle above the x-axis sits at distance ~10.
        let mid = {
            let segs: Vec<_> = bp.segments().collect();
            segs[0].eval(0.5)
        };
        assert!((mid.to_vec2().hypot() - 10.0).abs() < 0.02, "{mid:?}");
    }

    #[test]
    fn zero_radius_arc_is_a_line() {
        let mut geometry = PathGeometry::new(CoordJoin::Tuple);
        geometry.push(Segment::MoveTo { x: 0.0, y: 0.0 });
        geometry.push(Segment::ArcTo {
            rx: 0.0,
            ry: 5.0,
            rotation: 0.0,
            large: false,
            sweep: false,
            x: 4.0,
            y: 3.0,
        });
        let data = geometry.to_path_data();
        assert_eq!(data.anchor_count(), 2);
        let back = data.to_path_geometry();
        assert!(back
            .segments
            .iter()
            .any(|s| matches!(s, Segment::LineTo { x, y } if *x == 4.0 && *y == 3.0)));
    }

    #[test]
    fn empty_geometry_and_empty_data_convert() {
        let g = PathGeometry::new(CoordJoin::Tuple);
        assert!(g.to_path_data().is_empty());
        assert!(PathData::default().to_path_geometry().segments.is_empty());
    }

    #[test]
    fn shape_generators_convert_to_segments_and_contain() {
        let rect = shapes::rectangle(kurbo::Rect::new(0.0, 0.0, 20.0, 10.0));
        let geometry = rect.to_path_geometry();
        assert!(geometry
            .segments
            .iter()
            .any(|s| matches!(s, Segment::MoveTo { .. })));
        assert!(geometry.segments.contains(&Segment::Close));
        let back = PathData::from_path_geometry(&geometry);
        let bp = back.to_bezpath();
        assert!(fill_contains(&bp, FillRule::NonZero, Point::new(10.0, 5.0)));
        assert!(!fill_contains(
            &bp,
            FillRule::NonZero,
            Point::new(30.0, 5.0)
        ));
    }
}
