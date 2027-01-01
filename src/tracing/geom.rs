//! Small geometry helpers for the tracing pipeline: points, cubic Bézier curves, resampling,
//! smoothing, line and circle fits, and subpath anchors.
//!
//! Adapted from craft-trace (`craft-libs/crates/trace/src/logo/geom.rs`,
//! `logo/bezier.rs` and `logo/restore.rs`), Copyright (c) 2026 ArtCraft Team and the
//! craft-libs contributors, licensed MIT OR Apache-2.0 (see the repository NOTICE).
//! The external `craft-geom` and `kurbo` types are replaced by the internal [`Pt`], [`Cubic`]
//! and [`SubPath`] vocabulary, so the tracing feature still depends only on `eikopixel`.

use std::collections::HashMap;
use std::ops::{Add, Div, Mul, Neg, Sub};

/// A point or vector in output space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pt {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

impl Pt {
    pub(crate) const ORIGIN: Pt = Pt { x: 0.0, y: 0.0 };

    pub(crate) const fn new(x: f64, y: f64) -> Self {
        Pt { x, y }
    }

    pub(crate) fn dot(self, other: Pt) -> f64 {
        self.x * other.x + self.y * other.y
    }

    pub(crate) fn cross(self, other: Pt) -> f64 {
        self.x * other.y - self.y * other.x
    }

    pub(crate) fn hypot(self) -> f64 {
        self.x.hypot(self.y)
    }

    pub(crate) fn hypot2(self) -> f64 {
        self.x * self.x + self.y * self.y
    }

    pub(crate) fn distance(self, other: Pt) -> f64 {
        (self - other).hypot()
    }

    pub(crate) fn distance_squared(self, other: Pt) -> f64 {
        (self - other).hypot2()
    }
}

impl Add for Pt {
    type Output = Pt;
    fn add(self, rhs: Pt) -> Pt {
        Pt::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl Sub for Pt {
    type Output = Pt;
    fn sub(self, rhs: Pt) -> Pt {
        Pt::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl Mul<f64> for Pt {
    type Output = Pt;
    fn mul(self, rhs: f64) -> Pt {
        Pt::new(self.x * rhs, self.y * rhs)
    }
}

impl Div<f64> for Pt {
    type Output = Pt;
    fn div(self, rhs: f64) -> Pt {
        Pt::new(self.x / rhs, self.y / rhs)
    }
}

impl Neg for Pt {
    type Output = Pt;
    fn neg(self) -> Pt {
        Pt::new(-self.x, -self.y)
    }
}

/// One cubic Bézier segment: start, two handles, end.
pub(crate) type Cubic = [Pt; 4];

/// Longest outline (in points) any step will build, whatever the input.
pub(crate) const MAX_POINTS: usize = 400_000;

pub(crate) fn finite(p: Pt) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

pub(crate) fn bez(c: &Cubic, t: f64) -> Pt {
    let u = 1.0 - t;
    let (a, b, cc, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    Pt::new(
        a * c[0].x + b * c[1].x + cc * c[2].x + d * c[3].x,
        a * c[0].y + b * c[1].y + cc * c[2].y + d * c[3].y,
    )
}

/// First derivative of a cubic Bézier at `t`.
pub(crate) fn bez_deriv(c: &Cubic, t: f64) -> Pt {
    let u = 1.0 - t;
    (c[1] - c[0]) * (3.0 * u * u) + (c[2] - c[1]) * (6.0 * u * t) + (c[3] - c[2]) * (3.0 * t * t)
}

/// Signed area enclosed by a cubic Bézier and the chord from its end back to its start
/// (Green's theorem; exact for the cubic polynomial, evaluated with 4-point Gauss–Legendre).
pub(crate) fn signed_area_cubic(c: &Cubic) -> f64 {
    const X: [f64; 4] = [
        0.069_431_844_202_973_71,
        0.330_009_478_207_571_87,
        0.669_990_521_792_428_1,
        0.930_568_155_797_026_2,
    ];
    const W: [f64; 4] = [
        0.173_927_422_568_726_93,
        0.326_072_577_431_273_1,
        0.326_072_577_431_273_1,
        0.173_927_422_568_726_93,
    ];
    let mut sum = 0.0;
    for (&t, &w) in X.iter().zip(W.iter()) {
        let p = bez(c, t);
        let d = bez_deriv(c, t);
        sum += w * (p.x * d.y - p.y * d.x);
    }
    sum * 0.5
}

/// The largest distance from a point of `p` to the nearest point of `c` (sampled along the curve;
/// an upper bound on the true nearest distance, so the acceptance check in the fitter stays
/// conservative).
pub(crate) fn cubic_max_distance(c: &Cubic, p: &[Pt]) -> f64 {
    let samples: Vec<Pt> = (0..=48).map(|i| bez(c, f64::from(i) / 48.0)).collect();
    p.iter()
        .map(|&q| {
            samples
                .iter()
                .map(|&s| s.distance(q))
                .fold(f64::INFINITY, f64::min)
        })
        .fold(0.0, f64::max)
}

/// Distance from `p` to the segment `a`–`b`.
pub(crate) fn seg_dist(p: Pt, a: Pt, b: Pt) -> f64 {
    let ab = b - a;
    let l2 = ab.hypot2();
    if l2 < 1e-18 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// A closed polyline resampled at (about) `step` spacing; also returns the exact spacing used.
pub(crate) fn resample_closed(p: &[Pt], step: f64) -> Option<(Vec<Pt>, f64)> {
    let n = p.len();
    if n < 3 || step.is_nan() || step <= 0.0 || !p.iter().all(|&q| finite(q)) {
        return None;
    }
    let mut cum = Vec::with_capacity(n + 1);
    cum.push(0.0);
    for i in 0..n {
        let (a, b) = (*p.get(i)?, *p.get((i + 1) % n)?);
        cum.push(cum.last().copied().unwrap_or(0.0) + a.distance(b));
    }
    let total = cum.last().copied().unwrap_or(0.0);
    if total.is_nan() || total <= step {
        return None;
    }
    let m = ((total / step) as usize).clamp(8, MAX_POINTS);
    let mut out = Vec::with_capacity(m);
    let mut j = 0usize;
    for i in 0..m {
        let s = total * i as f64 / m as f64;
        while cum.get(j + 1).is_some_and(|&c| c < s) {
            j += 1;
        }
        let (c0, c1) = (*cum.get(j)?, *cum.get(j + 1)?);
        let t = if c1 > c0 { (s - c0) / (c1 - c0) } else { 0.0 };
        let (a, b) = (*p.get(j % n)?, *p.get((j + 1) % n)?);
        out.push(a + (b - a) * t);
    }
    Some((out, total / m as f64))
}

/// An open polyline resampled at (about) `step` spacing, both ends kept; also returns the exact
/// spacing used.
pub(crate) fn resample_open(p: &[Pt], step: f64) -> Option<(Vec<Pt>, f64)> {
    let n = p.len();
    let (first, last) = (*p.first()?, *p.last()?);
    if n < 2 || step.is_nan() || step <= 0.0 || !p.iter().all(|&q| finite(q)) {
        return None;
    }
    let mut cum = Vec::with_capacity(n);
    cum.push(0.0);
    for pair in p.windows(2) {
        cum.push(cum.last().copied().unwrap_or(0.0) + pair[0].distance(pair[1]));
    }
    let total = cum.last().copied().unwrap_or(0.0);
    if total.is_nan() || total <= 0.0 {
        return None;
    }
    let m = ((total / step).round() as usize).clamp(1, MAX_POINTS);
    let mut out = Vec::with_capacity(m + 1);
    out.push(first);
    let mut j = 0usize;
    for i in 1..m {
        let s = total * i as f64 / m as f64;
        while cum.get(j + 1).is_some_and(|&c| c < s) {
            j += 1;
        }
        let (c0, c1) = (*cum.get(j)?, *cum.get(j + 1)?);
        let t = if c1 > c0 { (s - c0) / (c1 - c0) } else { 0.0 };
        let (a, b) = (*p.get(j)?, *p.get(j + 1)?);
        out.push(a + (b - a) * t);
    }
    out.push(last);
    Some((out, total / m as f64))
}

fn kernel(sigma: f64) -> Vec<f64> {
    let s = sigma.max(0.3);
    let r = ((3.0 * s).ceil() as i64).max(1);
    let mut k: Vec<f64> = (-r..=r)
        .map(|i| (-0.5 * (i as f64 / s).powi(2)).exp())
        .collect();
    let sum: f64 = k.iter().sum();
    for weight in &mut k {
        *weight /= sum;
    }
    k
}

/// Gaussian smoothing of a closed polyline (σ in samples).
pub(crate) fn smooth_closed(p: &[Pt], sigma: f64) -> Vec<Pt> {
    let n = p.len() as i64;
    if n < 3 {
        return p.to_vec();
    }
    let k = kernel(sigma);
    let r = (k.len() as i64 - 1) / 2;
    (0..n)
        .map(|i| {
            let mut s = Pt::ORIGIN;
            let mut idx = (i - r).rem_euclid(n) as usize;
            for w in &k {
                if let Some(q) = p.get(idx) {
                    s = s + *q * *w;
                }
                idx += 1;
                if idx == p.len() {
                    idx = 0;
                }
            }
            s
        })
        .collect()
}

/// Gaussian smoothing of an open run with both ends pinned (the run is extended by odd reflection
/// so tangents at the ends survive), by at most an eighth of the run's samples.
pub(crate) fn smooth_open(p: &[Pt], sigma: f64) -> Vec<Pt> {
    smooth_pinned(p, sigma.max(0.4).min(p.len() as f64 / 8.0))
}

/// [`smooth_open`] by `sigma` (in samples, at least 0.4) whatever the run's length.
pub(crate) fn smooth_pinned(p: &[Pt], sigma: f64) -> Vec<Pt> {
    let n = p.len();
    if n < 5 {
        return p.to_vec();
    }
    let s = sigma.max(0.4);
    let k = kernel(s);
    let r = (k.len() - 1) / 2;
    let r_ext = r.min(n - 2);
    let (first, last) = match (p.first(), p.last()) {
        (Some(&f), Some(&l)) => (f, l),
        _ => return p.to_vec(),
    };
    let mut ext: Vec<Pt> = Vec::with_capacity(n + 2 * r_ext);
    for i in (1..=r_ext).rev() {
        ext.push(first + (first - p.get(i).copied().unwrap_or(first)));
    }
    ext.extend_from_slice(p);
    for i in 1..=r_ext {
        ext.push(last + (last - p.get(n - 1 - i).copied().unwrap_or(last)));
    }
    let kk = if r_ext == r {
        k
    } else {
        kernel_of_radius(s, r_ext)
    };
    let rr = (kk.len() - 1) / 2;
    let mut out: Vec<Pt> = (0..n)
        .map(|i| {
            let mut acc = Pt::ORIGIN;
            for (j, w) in kk.iter().enumerate() {
                let idx = i + r_ext + j;
                if let Some(q) = idx.checked_sub(rr).and_then(|x| ext.get(x)) {
                    acc = acc + *q * *w;
                }
            }
            acc
        })
        .collect();
    if let (Some(f), Some(l)) = (out.first_mut(), p.first()) {
        *f = *l;
    }
    if let (Some(f), Some(l)) = (out.last_mut(), p.last()) {
        *f = *l;
    }
    out
}

fn kernel_of_radius(sigma: f64, r: usize) -> Vec<f64> {
    let mut k: Vec<f64> = (-(r as i64)..=r as i64)
        .map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp())
        .collect();
    let sum: f64 = k.iter().sum();
    for weight in &mut k {
        *weight /= sum;
    }
    k
}

/// Turning angle (degrees) at each point of a closed polyline over a window of `w` samples.
pub(crate) fn turning(p: &[Pt], w: usize) -> Vec<f64> {
    (0..p.len()).map(|i| turning_at(p, w, i)).collect()
}

fn turning_at(p: &[Pt], w: usize, i: usize) -> f64 {
    let n = p.len();
    let (Some(&c), Some(&a), Some(&b)) = (p.get(i), p.get((i + n - w % n) % n), p.get((i + w) % n))
    else {
        return 0.0;
    };
    let (v1, v2) = (c - a, b - c);
    (v1.cross(v2)).atan2(v1.dot(v2)).abs().to_degrees()
}

/// Local maxima of the turning angle above `thr` degrees, at least `w` samples apart.
pub(crate) fn find_corners(p: &[Pt], w: usize, thr: f64) -> Vec<usize> {
    let n = p.len();
    if n < 8 || w == 0 {
        return Vec::new();
    }
    let last = turning_at(p, w, n - 1);
    let first = turning_at(p, w, 0);
    let mut previous = last;
    let mut current = first;
    let mut idx: Vec<usize> = Vec::new();
    for i in 0..n {
        let next = match i + 1 {
            j if j == n - 1 => last,
            j if j == n => first,
            j => turning_at(p, w, j),
        };
        if current >= thr
            && current >= previous
            && current > next
            && idx.last().is_none_or(|&l| i - l > w)
        {
            idx.push(i);
        }
        previous = current;
        current = next;
    }
    if idx.len() > 1 {
        if let (Some(&f), Some(&l)) = (idx.first(), idx.last()) {
            if f + n - l <= w {
                idx.pop();
            }
        }
    }
    idx
}

/// A straight line through `pts`: centroid, unit direction (first → last) and the largest
/// distance of any point from the line.
pub(crate) struct Line {
    pub(crate) c: Pt,
    pub(crate) d: Pt,
    pub(crate) resid: f64,
}

pub(crate) fn line_fit(pts: &[Pt]) -> Option<Line> {
    let n = pts.len();
    if n < 2 {
        return None;
    }
    let c = pts.iter().fold(Pt::ORIGIN, |a, p| a + *p) / n as f64;
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for p in pts {
        let v = *p - c;
        sxx += v.x * v.x;
        sxy += v.x * v.y;
        syy += v.y * v.y;
    }
    let ang = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let mut d = Pt::new(ang.cos(), ang.sin());
    if d.dot(*pts.last()? - *pts.first()?) < 0.0 {
        d = -d;
    }
    let nrm = Pt::new(-d.y, d.x);
    let resid = pts
        .iter()
        .map(|p| (*p - c).dot(nrm).abs())
        .fold(0.0, f64::max);
    resid.is_finite().then_some(Line { c, d, resid })
}

fn solve3(m: [f64; 9], b: [f64; 3]) -> Option<[f64; 3]> {
    let det = m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6])
        + m[2] * (m[3] * m[7] - m[4] * m[6]);
    if det.abs() < 1e-12 {
        return None;
    }
    let rep = |col: usize| {
        let mut t = m;
        for r in 0..3 {
            t[r * 3 + col] = b[r];
        }
        t[0] * (t[4] * t[8] - t[5] * t[7]) - t[1] * (t[3] * t[8] - t[5] * t[6])
            + t[2] * (t[3] * t[7] - t[4] * t[6])
    };
    Some([rep(0) / det, rep(1) / det, rep(2) / det])
}

/// A circle through `pts` (algebraic fit): centre, radius, largest radial error.
pub(crate) struct Circle {
    pub(crate) c: Pt,
    pub(crate) r: f64,
    pub(crate) resid: f64,
}

pub(crate) fn circle_fit(pts: &[Pt]) -> Option<Circle> {
    if pts.len() < 3 {
        return None;
    }
    // Centre the data for conditioning.
    let m = pts.iter().fold(Pt::ORIGIN, |a, p| a + *p) / pts.len() as f64;
    let (mut a, mut b) = ([0.0f64; 9], [0.0f64; 3]);
    for p in pts {
        let (x, y) = (p.x - m.x, p.y - m.y);
        let row = [2.0 * x, 2.0 * y, 1.0];
        let rhs = x * x + y * y;
        for i in 0..3 {
            for j in 0..3 {
                a[i * 3 + j] += row[i] * row[j];
            }
            b[i] += row[i] * rhs;
        }
    }
    let s = solve3(a, b)?;
    let r2 = s[2] + s[0] * s[0] + s[1] * s[1];
    if r2.is_nan() || r2 <= 1e-12 {
        return None;
    }
    let (c, r) = (Pt::new(s[0] + m.x, s[1] + m.y), r2.sqrt());
    let resid = pts
        .iter()
        .map(|p| (p.distance(c) - r).abs())
        .fold(0.0, f64::max);
    (resid.is_finite() && r.is_finite()).then_some(Circle { c, r, resid })
}

/// Cubic Béziers approximating the arc of radius `r` about `c` from angle `a0` to `a1`.
pub(crate) fn arc_cubics(c: Pt, r: f64, a0: f64, a1: f64) -> Vec<Cubic> {
    let n = ((a1 - a0).abs() / std::f64::consts::FRAC_PI_2)
        .ceil()
        .clamp(1.0, 64.0) as usize;
    let da = (a1 - a0) / n as f64;
    let k = 4.0 / 3.0 * (da / 4.0).tan();
    (0..n)
        .map(|j| {
            let (s, e) = (a0 + j as f64 * da, a0 + (j + 1) as f64 * da);
            let p0 = Pt::new(c.x + r * s.cos(), c.y + r * s.sin());
            let p3 = Pt::new(c.x + r * e.cos(), c.y + r * e.sin());
            [
                p0,
                p0 + Pt::new(-s.sin(), s.cos()) * (k * r),
                p3 - Pt::new(-e.sin(), e.cos()) * (k * r),
                p3,
            ]
        })
        .collect()
}

/// Points along the curves, about `spacing` apart.
pub(crate) fn sample_cubics(cs: &[Cubic], spacing: f64) -> Vec<Pt> {
    let mut out = Vec::new();
    for c in cs {
        let len = (c[1] - c[0]).hypot() + (c[2] - c[1]).hypot() + (c[3] - c[2]).hypot();
        let n = ((len / spacing.max(1e-3)) as usize).clamp(8, 20_000);
        out.extend((0..=n).map(|i| bez(c, i as f64 / n as f64)));
        if out.len() > MAX_POINTS * 4 {
            break;
        }
    }
    out
}

/// True when every point of `a` has a point of `b` within `lim`.
pub(crate) fn all_within(a: &[Pt], b: &[Pt], lim: f64) -> bool {
    if lim.is_nan() || lim <= 0.0 {
        return false;
    }
    let key = |p: Pt| ((p.x / lim).floor() as i64, (p.y / lim).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<Pt>> = HashMap::new();
    for &q in b {
        grid.entry(key(q)).or_default().push(q);
    }
    a.iter().all(|&p| {
        let (kx, ky) = key(p);
        (-1..=1).any(|dx| {
            (-1..=1).any(|dy| {
                grid.get(&(kx + dx, ky + dy))
                    .is_some_and(|v| v.iter().any(|q| q.distance(p) <= lim))
            })
        })
    })
}

/// Whether an anchor joins its two segments smoothly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnchorKind {
    Smooth,
    Corner,
}

/// One path anchor: point and incoming/outgoing handles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Anchor {
    pub(crate) p: Pt,
    pub(crate) h_in: Pt,
    pub(crate) h_out: Pt,
    pub(crate) kind: AnchorKind,
}

/// A chain of cubic Bézier segments, closed or open.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SubPath {
    pub(crate) anchors: Vec<Anchor>,
    pub(crate) closed: bool,
}

impl SubPath {
    pub(crate) fn new(anchors: Vec<Anchor>, closed: bool) -> Self {
        SubPath { anchors, closed }
    }

    pub(crate) fn segment_count(&self) -> usize {
        if self.closed {
            self.anchors.len()
        } else {
            self.anchors.len().saturating_sub(1)
        }
    }

    /// Segment `i`: from anchor `i` to the next anchor (wrapping when closed).
    pub(crate) fn segment(&self, i: usize) -> Cubic {
        let n = self.anchors.len();
        let a = self.anchors[i % n];
        let b = self.anchors[(i + 1) % n];
        [a.p, a.h_out, b.h_in, b.p]
    }

    pub(crate) fn segment_is_line(&self, i: usize) -> bool {
        let n = self.anchors.len();
        let a = &self.anchors[i % n];
        let b = &self.anchors[(i + 1) % n];
        seg_dist(a.h_out, a.p, b.p) < 1e-6 && seg_dist(b.h_in, a.p, b.p) < 1e-6
    }

    /// The signed area of the subpath (positive clockwise in y-down coordinates).
    pub(crate) fn signed_area(&self) -> f64 {
        (0..self.segment_count())
            .map(|i| signed_area_cubic(&self.segment(i)))
            .sum()
    }

    pub(crate) fn reverse(&mut self) {
        self.anchors.reverse();
        for anchor in &mut self.anchors {
            std::mem::swap(&mut anchor.h_in, &mut anchor.h_out);
        }
    }

    /// A closed or open polyline through `pts`.
    pub(crate) fn polyline(pts: &[Pt], closed: bool) -> Self {
        let anchors = pts
            .iter()
            .map(|&p| Anchor {
                p,
                h_in: p,
                h_out: p,
                kind: AnchorKind::Corner,
            })
            .collect();
        SubPath { anchors, closed }
    }
}

/// Synthetic test shapes (code-drawn, no external artwork).
#[cfg(test)]
pub(crate) mod testutil {
    use super::Pt;

    /// A square from (10, 10) to (30, 30) with corners rounded to radius `rad`, as a dense loop.
    pub(crate) fn rounded_square(rad: f64) -> Vec<Pt> {
        let mut pts = Vec::new();
        let corners = [
            (30.0 - rad, 10.0 + rad, -90.0),
            (30.0 - rad, 30.0 - rad, 0.0),
            (10.0 + rad, 30.0 - rad, 90.0),
            (10.0 + rad, 10.0 + rad, 180.0),
        ];
        for (cx, cy, start) in corners {
            for k in 0..=24 {
                let a = (start + 90.0 * k as f64 / 24.0).to_radians();
                pts.push(Pt::new(cx + rad * a.cos(), cy + rad * a.sin()));
            }
        }
        pts
    }

    /// A circle of radius `r` about (`cx`, `cy`) with `n` points.
    pub(crate) fn circle(cx: f64, cy: f64, r: f64, n: usize) -> Vec<Pt> {
        (0..n)
            .map(|i| {
                Pt::new(
                    cx + r * (i as f64 / n as f64 * std::f64::consts::TAU).cos(),
                    cy + r * (i as f64 / n as f64 * std::f64::consts::TAU).sin(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::circle;
    use super::*;

    #[test]
    fn resampling_makes_even_spacing() {
        let (r, step) = resample_closed(&circle(50.0, 50.0, 20.0, 37), 0.5).expect("resample");
        assert!((step - 0.5).abs() < 0.01);
        let gaps: Vec<f64> = (0..r.len())
            .map(|i| r[i].distance(r[(i + 1) % r.len()]))
            .collect();
        assert!(gaps.iter().all(|g| (g - step).abs() < 0.02), "{gaps:?}");
    }

    #[test]
    fn resampling_refuses_degenerate_input() {
        assert!(resample_closed(&[], 1.0).is_none());
        assert!(resample_closed(&[Pt::new(0.0, 0.0); 5], 1.0).is_none());
        assert!(resample_closed(&circle(50.0, 50.0, 5.0, 10), 0.0).is_none());
        assert!(resample_closed(
            &[Pt::new(f64::NAN, 0.0), Pt::new(1.0, 0.0), Pt::new(0.0, 1.0)],
            0.1
        )
        .is_none());
        assert!(resample_open(&[Pt::new(0.0, 0.0); 5], 1.0).is_none());
    }

    #[test]
    fn smoothing_a_circle_keeps_its_radius() {
        let s = smooth_closed(&circle(50.0, 50.0, 20.0, 600), 4.0);
        for p in &s {
            assert!((p.distance(Pt::new(50.0, 50.0)) - 20.0).abs() < 0.05);
        }
    }

    #[test]
    fn open_smoothing_pins_the_ends() {
        let run: Vec<Pt> = (0..60)
            .map(|i| Pt::new(i as f64 * 0.2, (i as f64 * 0.7).sin() * 0.05))
            .collect();
        let s = smooth_open(&run, 3.0);
        assert_eq!((s[0], s[59]), (run[0], run[59]));
        assert_eq!(s.len(), run.len());
    }

    #[test]
    fn a_square_has_four_corners_and_a_circle_has_none() {
        let sq: Vec<Pt> = (0..400)
            .map(|i| {
                let t = i as f64 / 100.0;
                match t as usize {
                    0 => Pt::new(t * 10.0, 0.0),
                    1 => Pt::new(10.0, (t - 1.0) * 10.0),
                    2 => Pt::new(10.0 - (t - 2.0) * 10.0, 10.0),
                    _ => Pt::new(0.0, 10.0 - (t - 3.0) * 10.0),
                }
            })
            .collect();
        assert_eq!(find_corners(&sq, 6, 60.0).len(), 4);
        assert!(find_corners(&circle(0.0, 0.0, 20.0, 500), 6, 40.0).is_empty());
    }

    #[test]
    fn line_and_circle_fits_recover_their_shapes() {
        let line: Vec<Pt> = (0..50)
            .map(|i| Pt::new(i as f64, 2.0 * i as f64 + 1.0))
            .collect();
        let l = line_fit(&line).expect("line");
        assert!(l.resid < 1e-9 && l.d.x > 0.0);
        let c = circle_fit(&circle(50.0, 50.0, 12.5, 100)).expect("circle");
        assert!((c.r - 12.5).abs() < 1e-6 && c.c.distance(Pt::new(50.0, 50.0)) < 1e-6);
        assert!(c.resid < 1e-6);
        assert!(line_fit(&[Pt::new(0.0, 0.0)]).is_none());
    }

    #[test]
    fn arcs_stay_on_the_circle() {
        let cs = arc_cubics(Pt::new(5.0, 5.0), 10.0, 0.3, 4.0);
        for p in sample_cubics(&cs, 0.05) {
            assert!((p.distance(Pt::new(5.0, 5.0)) - 10.0).abs() < 0.01);
        }
    }

    #[test]
    fn signed_area_of_a_clockwise_square_is_positive() {
        let segs = [
            line_seg(Pt::new(0.0, 0.0), Pt::new(1.0, 0.0)),
            line_seg(Pt::new(1.0, 0.0), Pt::new(1.0, 1.0)),
            line_seg(Pt::new(1.0, 1.0), Pt::new(0.0, 1.0)),
            line_seg(Pt::new(0.0, 1.0), Pt::new(0.0, 0.0)),
        ];
        let area: f64 = segs.iter().map(signed_area_cubic).sum();
        assert!((area - 1.0).abs() < 1e-9, "{area}");
    }

    fn line_seg(a: Pt, b: Pt) -> Cubic {
        let d = b - a;
        [a, a + d / 3.0, a + d * (2.0 / 3.0), b]
    }

    #[test]
    fn within_checks_both_near_and_far() {
        let a = circle(50.0, 50.0, 10.0, 100);
        let b = circle(50.0, 50.0, 10.2, 100);
        assert!(all_within(&a, &b, 0.5));
        assert!(!all_within(&a, &b, 0.1));
        assert!(!all_within(&a, &b, 0.0));
    }

    #[test]
    fn within_agrees_with_a_brute_force_search() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut rand = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for round in 0..20 {
            let spread = [3.0, 40.0, 1.0e5][round % 3];
            let cloud = |n: usize, rand: &mut dyn FnMut() -> f64| -> Vec<Pt> {
                (0..n)
                    .map(|_| Pt::new((rand() - 0.5) * spread, (rand() - 0.5) * spread))
                    .collect()
            };
            let a = cloud(1 + round % 7, &mut rand);
            let mut b = cloud(200, &mut rand);
            b.extend(
                a.iter()
                    .map(|p| Pt::new(p.x + (rand() - 0.5) * 0.3, p.y + (rand() - 0.5) * 0.3)),
            );
            for lim in [0.05, 0.2, 1.5, 30.0] {
                let brute = a.iter().all(|&p| b.iter().any(|q| q.distance(p) <= lim));
                assert_eq!(all_within(&a, &b, lim), brute, "round {round}, lim {lim}");
                assert_eq!(
                    all_within(&b, &a, lim),
                    b.iter().all(|&p| a.iter().any(|q| q.distance(p) <= lim)),
                    "round {round}, lim {lim}"
                );
            }
        }
    }
}
