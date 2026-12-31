//! Gradient fill shaders: the eikogram [`Gradient`] paint vocabulary lowered
//! to tiny-skia shaders (`gradients` feature).
//!
//! # Coordinate semantics
//!
//! A gradient's geometry (the linear axis, or the radial outer and focal
//! circles) is expressed in the coordinate space named by
//! [`GradientUnits`]. The optional [`Gradient::transform`] is applied to the
//! geometry in that gradient coordinate space first, and the units mapping
//! follows it:
//!
//! * `UserSpaceOnUse` — geometry is in the drawing user-space coordinate
//!   system of the painted run: the same coordinate space as the run's
//!   geometry, so group transforms, the run transform, the canvas preamble,
//!   and clips apply to the gradient exactly as they apply to the path. The
//!   gradient transform maps gradient coordinates into that space.
//! * `ObjectBoundingBox` — geometry is a fraction of the painted path's
//!   bounding box (`0.0..=1.0` spans the box on each axis). The gradient
//!   transform is applied in bounding-box units and the box mapping (scale by
//!   the box extent, translate to the box origin) follows it. A non-square
//!   bounding box therefore renders radial rings as ellipses, per the
//!   `ObjectBoundingBox` semantics.
//!
//! Radial gradients are two-circle conical gradients: the 0% stop lies on the
//! focal circle (`focal` point and `focal_radius`, defaulting to the centre
//! point and zero radius) and the 100% stop on the outer circle (`center`
//! and `radius`). tiny-skia's two-circle shader implements the mapping
//! directly, so off-centre focal points and non-zero focal radii are rendered
//! exactly.
//!
//! Stop offsets are clamped to `0.0..=1.0` and coerced to be non-decreasing
//! (each stop clamps up to the previous position), matching SVG. Stop alpha
//! clamps to `0.0..=1.0`. The caller applies the combined fill opacity and
//! run opacity to the shader.
//!
//! # Degenerate and invalid gradients
//!
//! The lowering is deterministic and never panics:
//!
//! * **No stops** — a `gradient-fill` loss (`gradient has no colour stops`).
//! * **One stop** — the path is painted with that stop's solid colour (the
//!   stop alpha times the paint opacity), independent of the geometry.
//! * **Non-finite geometry, transform, radius, stop offset, or stop alpha**
//!   — a `gradient-fill` loss.
//! * **Radial outer radius `<= 0` or focal radius `< 0`** — a
//!   `gradient-fill` loss.
//! * **A focal circle coincident with the outer circle** (same centre and
//!   radius) — a `gradient-fill` loss: the interpolation span has zero area.
//! * **Geometry that cannot form a shader** (a linear axis of non-finite
//!   length, or a non-invertible transform) — a `gradient-fill` loss.
//! * **A zero-length linear axis** (multiple stops) uses tiny-skia's
//!   documented fallback: the last stop's colour under `Pad`, the average
//!   stop colour under `Reflect` and `Repeat`.
//! * **An `ObjectBoundingBox` gradient on a zero-extent bounding box** paints
//!   nothing (the path has no fillable area) and is not a loss.

use tiny_skia::{
    Color as SkColor, GradientStop as SkStop, LinearGradient, Path, Point, RadialGradient, Shader,
    SpreadMode, Transform,
};

use super::walk::{alpha_byte, matrix_transform};
use crate::{Gradient, GradientKind, GradientPoint, GradientSpread, GradientUnits};

/// Builds the tiny-skia shader for `gradient` painted over `path`, in the
/// path's own coordinate space (tiny-skia post-concatenates the run transform
/// onto the shader transform).
///
/// Returns `Ok(None)` when the gradient has nothing to paint (an
/// `ObjectBoundingBox` gradient on a zero-extent bounding box), `Err(detail)`
/// when the gradient is invalid or cannot be lowered (reported as a
/// `gradient-fill` loss by the caller), and `Ok(Some(shader))` otherwise.
pub(crate) fn shader(gradient: &Gradient, path: &Path) -> Result<Option<Shader<'static>>, String> {
    // Empty gradients have no paint; a single stop is a solid colour.
    if gradient.stops.is_empty() {
        return Err("gradient has no colour stops".to_string());
    }
    for (index, stop) in gradient.stops.iter().enumerate() {
        if !stop.offset.is_finite() {
            return Err(format!(
                "gradient stop {index} has a non-finite offset ({})",
                stop.offset
            ));
        }
        if !stop.alpha.is_finite() {
            return Err(format!(
                "gradient stop {index} has a non-finite alpha ({})",
                stop.alpha
            ));
        }
    }
    if let [stop] = gradient.stops.as_slice() {
        return Ok(Some(Shader::SolidColor(stop_color(stop))));
    }

    let mut stops = Vec::with_capacity(gradient.stops.len());
    for stop in &gradient.stops {
        stops.push(SkStop::new(
            stop.offset.clamp(0.0, 1.0) as f32,
            stop_color(stop),
        ));
    }

    let gradient_transform = match &gradient.transform {
        None => Transform::identity(),
        Some(matrix) => {
            if ![
                matrix.m11, matrix.m12, matrix.m21, matrix.m22, matrix.dx, matrix.dy,
            ]
            .iter()
            .all(|value| value.is_finite())
            {
                return Err("gradient transform has a non-finite entry".to_string());
            }
            matrix_transform(matrix)
        }
    };

    let units_transform = match gradient.units {
        GradientUnits::UserSpaceOnUse => Transform::identity(),
        GradientUnits::ObjectBoundingBox => {
            let Some(bounds) = path.compute_tight_bounds() else {
                // The path has no finite bounding box: nothing to fill.
                return Ok(None);
            };
            if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
                // A zero-extent bounding box has no fillable area.
                return Ok(None);
            }
            Transform::from_row(
                bounds.width(),
                0.0,
                0.0,
                bounds.height(),
                bounds.left(),
                bounds.top(),
            )
        }
    };

    // Gradient coordinates -> gradient units -> path coordinates: the
    // gradient transform applies in the gradient's own units and the units
    // mapping (the bounding box, for objectBoundingBox) follows it.
    let transform = units_transform.pre_concat(gradient_transform);
    // tiny-skia's shader constructors accept a singular transform when its
    // private invert() path returns non-finite entries; reject it here so a
    // singular gradient transform is a loud loss rather than invisible paint.
    if !transform.is_finite() || !matches!(transform.invert(), Some(inverse) if inverse.is_finite())
    {
        return Err("gradient transform is not invertible".to_string());
    }

    let spread = match gradient.spread {
        GradientSpread::Pad => SpreadMode::Pad,
        GradientSpread::Reflect => SpreadMode::Reflect,
        GradientSpread::Repeat => SpreadMode::Repeat,
    };

    let shader = match &gradient.kind {
        GradientKind::Linear { start, end } => {
            let start = point(start, "linear gradient start")?;
            let end = point(end, "linear gradient end")?;
            LinearGradient::new(start, end, stops, spread, transform).ok_or_else(|| {
                "linear gradient has a degenerate axis or a non-invertible transform".to_string()
            })?
        }
        GradientKind::Radial {
            center,
            radius,
            focal,
            focal_radius,
        } => {
            let center = point(center, "radial gradient centre")?;
            let radius = positive_length(*radius, "radial gradient radius")?;
            let focal_center = match focal {
                Some(focal) => point(focal, "radial gradient focal point")?,
                None => center,
            };
            let focal_radius = match focal_radius {
                Some(value) => non_negative_length(*value, "radial gradient focal radius")?,
                None => 0.0,
            };
            if focal_center == center && focal_radius == radius {
                return Err(
                    "radial gradient focal circle coincides with the outer circle".to_string(),
                );
            }
            RadialGradient::new(
                focal_center,
                focal_radius,
                center,
                radius,
                stops,
                spread,
                transform,
            )
            .ok_or_else(|| {
                "radial gradient has degenerate circles or a non-invertible transform".to_string()
            })?
        }
    };
    Ok(Some(shader))
}

/// The tiny-skia stop colour: straight-alpha sRGB with the stop's alpha
/// quantized like the fill and stroke opacities.
fn stop_color(stop: &crate::GradientStop) -> SkColor {
    SkColor::from_rgba8(
        stop.color.red,
        stop.color.green,
        stop.color.blue,
        alpha_byte(stop.alpha),
    )
}

/// A gradient point as a tiny-skia point, rejecting non-finite values.
fn point(point: &GradientPoint, what: &str) -> Result<Point, String> {
    Ok(Point::from_xy(
        finite_f32(point.x, what)?,
        finite_f32(point.y, what)?,
    ))
}

/// Converts a model `f64` to the engine's `f32`, rejecting values that are
/// non-finite or do not fit a finite `f32`.
fn finite_f32(value: f64, what: &str) -> Result<f32, String> {
    if !value.is_finite() {
        return Err(format!("{what} is not finite ({value})"));
    }
    let cast = value as f32;
    if !cast.is_finite() {
        return Err(format!("{what} {value} does not fit a 32-bit float"));
    }
    Ok(cast)
}

/// A strictly positive finite length.
fn positive_length(value: f64, what: &str) -> Result<f32, String> {
    if value <= 0.0 {
        return Err(format!("{what} must be positive (got {value})"));
    }
    finite_f32(value, what)
}

/// A non-negative finite length.
fn non_negative_length(value: f64, what: &str) -> Result<f32, String> {
    if value < 0.0 {
        return Err(format!("{what} must not be negative (got {value})"));
    }
    finite_f32(value, what)
}
