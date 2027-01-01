//! Least-squares cubic Bézier fitting (Schneider's algorithm): fit one cubic to a run of points,
//! improve its parametrisation, and split where the error is largest until every piece is within
//! the tolerance. After P. J. Schneider, "An algorithm for automatically fitting digitized curves"
//! (Graphics Gems, 1990), written from the description there.
//!
//! Adapted from craft-trace (`craft-libs/crates/trace/src/logo/bezier.rs`), Copyright (c) 2026
//! ArtCraft Team and the craft-libs contributors, MIT OR Apache-2.0 (see the repository NOTICE).
//! `kurbo`'s curve queries are replaced by the internal geometry helpers.

use super::geom::{bez, cubic_max_distance, Cubic, Pt};

/// From this depth a run still over the tolerance is cut in the middle, which bounds the recursion
/// at this depth plus the logarithm of the run's length.
const MAX_DEPTH: usize = 14;

fn chord(p: &[Pt]) -> Vec<f64> {
    let mut d = Vec::with_capacity(p.len().max(1));
    d.push(0.0);
    for w in p.windows(2) {
        d.push(d.last().copied().unwrap_or(0.0) + w[0].distance(w[1]));
    }
    let total = d.last().copied().unwrap_or(0.0);
    if total > 0.0 {
        d.iter_mut().for_each(|v| *v /= total);
    }
    d
}

fn fit_one(p: &[Pt], u: &[f64], t1: Pt, t2: Pt) -> Option<Cubic> {
    let (p0, p3) = (*p.first()?, *p.last()?);
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (q, &t) in p.iter().zip(u) {
        let s = 1.0 - t;
        let (b0, b1, b2, b3) = (s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t);
        let (a1, a2) = (t1 * b1, t2 * b2);
        c00 += a1.dot(a1);
        c01 += a1.dot(a2);
        c11 += a2.dot(a2);
        let tmp = *q - (p0 * (b0 + b1) + p3 * (b2 + b3));
        x0 += a1.dot(tmp);
        x1 += a2.dot(tmp);
    }
    let det = c00 * c11 - c01 * c01;
    let seg = p0.distance(p3);
    let (mut al, mut ar) = if det.abs() > 1e-12 {
        ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det)
    } else {
        (0.0, 0.0)
    };
    if !al.is_finite() || !ar.is_finite() || al <= 1e-6 * seg || ar <= 1e-6 * seg {
        al = seg / 3.0;
        ar = seg / 3.0;
    }
    Some([p0, p0 + t1 * al, p3 + t2 * ar, p3])
}

fn reparam(c: &Cubic, p: &[Pt], u: &mut [f64]) {
    let (v0, v1, v2) = (c[1] - c[0], c[2] - c[1], c[3] - c[2]);
    for (q, parameter) in p.iter().zip(u) {
        let t = *parameter;
        let s = 1.0 - t;
        let d = bez(c, t) - *q;
        let d1 = (v0 * (s * s) + v1 * (2.0 * s * t) + v2 * (t * t)) * 3.0;
        let d2 = ((v1 - v0) * s + (v2 - v1) * t) * 6.0;
        let den = d1.dot(d1) + d.dot(d2);
        if den.abs() > 1e-12 {
            *parameter = (t - d.dot(d1) / den).clamp(0.0, 1.0);
        }
    }
}

fn max_err(c: &Cubic, p: &[Pt], u: &[f64]) -> (f64, usize) {
    let mut best = (0.0, p.len() / 2);
    for (i, (q, &t)) in p.iter().zip(u).enumerate() {
        let e = bez(c, t).distance(*q);
        if e > best.0 {
            best = (e, i);
        }
    }
    best
}

/// The largest distance from a point of `p` to the nearest point of `c`, which `max_err`'s
/// distance at a point's parameter can only overstate.
fn max_distance(c: &Cubic, p: &[Pt]) -> f64 {
    cubic_max_distance(c, p)
}

fn rec(p: &[Pt], t1: Pt, t2: Pt, tol: f64, depth: usize, out: &mut Vec<Cubic>) {
    let (Some(&a), Some(&b)) = (p.first(), p.last()) else {
        return;
    };
    if p.len() == 2 {
        let d = a.distance(b) / 3.0;
        out.push([a, a + t1 * d, b + t2 * d, b]);
        return;
    }
    let mut u = chord(p);
    let Some(mut c) = fit_one(p, &u, t1, t2) else {
        return;
    };
    for _ in 0..4 {
        let (e, _) = max_err(&c, p, &u);
        if e < tol {
            out.push(c);
            return;
        }
        if e > tol * 6.0 {
            break;
        }
        reparam(&c, p, &mut u);
        match fit_one(p, &u, t1, t2) {
            Some(n) => c = n,
            None => break,
        }
    }
    let (e, split) = max_err(&c, p, &u);
    let short = p.len() < 6;
    let capped = depth >= MAX_DEPTH;
    if e < tol || ((short || capped) && max_distance(&c, p) <= tol) {
        out.push(c);
        return;
    }
    drop(u);
    let s = if short {
        split.clamp(1, p.len() - 2)
    } else if capped {
        p.len() / 2
    } else {
        split.clamp(2, p.len() - 3)
    };
    let tc = match (p.get(s - 1), p.get(s + 1)) {
        (Some(&x), Some(&y)) if x.distance(y) > 1e-12 => (x - y) / x.distance(y),
        _ => t1,
    };
    rec(p.get(..=s).unwrap_or(p), t1, tc, tol, depth + 1, out);
    rec(p.get(s..).unwrap_or(p), -tc, t2, tol, depth + 1, out);
}

/// Cubics through `p` (first and last points are interpolated) with end tangents `t1` (pointing
/// along the run at its start) and `t2` (pointing back along the run at its end), each within
/// `tol` of the points.
pub(crate) fn fit_cubics(p: &[Pt], t1: Pt, t2: Pt, tol: f64) -> Vec<Cubic> {
    let mut out = Vec::new();
    if p.len() >= 2 && tol > 0.0 && p.iter().all(|q| q.x.is_finite() && q.y.is_finite()) {
        rec(p, t1, t2, tol, 0, &mut out);
    }
    out
}

/// Unit direction from `p[i]` towards `p[i + k]` (`sign > 0`) or `p[i - k]` (`sign < 0`).
pub(crate) fn tangent(p: &[Pt], i: usize, k: usize, sign: i32) -> Pt {
    let j = if sign > 0 {
        (i + k).min(p.len().saturating_sub(1))
    } else {
        i.saturating_sub(k)
    };
    match (p.get(i), p.get(j)) {
        (Some(&a), Some(&b)) if a.distance(b) > 1e-12 => (b - a) / a.distance(b),
        _ => Pt::new(1.0, 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracing::geom::sample_cubics;

    #[test]
    fn a_quarter_arc_fits_as_one_or_few_cubics_within_tolerance() {
        let arc: Vec<Pt> = (0..=48)
            .map(|i| {
                let angle = f64::from(i) / 48.0 * std::f64::consts::FRAC_PI_2;
                Pt::new(20.0 * angle.cos(), 20.0 * angle.sin())
            })
            .collect();
        let segs = fit_cubics(&arc, Pt::new(0.0, 1.0), Pt::new(1.0, 0.0), 0.05);
        assert!(!segs.is_empty());
        let samples = sample_cubics(&segs, 0.05);
        for p in &arc {
            let d = samples
                .iter()
                .map(|s| s.distance(*p))
                .fold(f64::MAX, f64::min);
            assert!(d <= 0.06, "{p:?} is {d} from the fit");
        }
        assert_eq!(
            (segs.first().unwrap()[0], segs.last().unwrap()[3]),
            (arc[0], arc[48])
        );
    }

    #[test]
    fn a_straight_run_fits_as_one_line_like_cubic() {
        let run: Vec<Pt> = (0..=20).map(|i| Pt::new(f64::from(i), 0.0)).collect();
        let segs = fit_cubics(&run, Pt::new(1.0, 0.0), Pt::new(-1.0, 0.0), 0.05);
        assert_eq!(segs.len(), 1);
        assert!(segs[0][1].y.abs() < 1e-9 && segs[0][2].y.abs() < 1e-9);
    }

    #[test]
    fn degenerate_input_gives_no_curve() {
        assert!(fit_cubics(&[], Pt::new(1.0, 0.0), Pt::new(-1.0, 0.0), 0.1).is_empty());
        assert!(fit_cubics(
            &[Pt::new(0.0, 0.0)],
            Pt::new(1.0, 0.0),
            Pt::new(-1.0, 0.0),
            0.1
        )
        .is_empty());
        assert!(fit_cubics(
            &[Pt::new(0.0, 0.0), Pt::new(1.0, 0.0)],
            Pt::new(1.0, 0.0),
            Pt::new(-1.0, 0.0),
            0.0
        )
        .is_empty());
        assert!(fit_cubics(
            &[Pt::new(f64::NAN, 0.0), Pt::new(1.0, 0.0)],
            Pt::new(1.0, 0.0),
            Pt::new(-1.0, 0.0),
            0.1
        )
        .is_empty());
    }
}
