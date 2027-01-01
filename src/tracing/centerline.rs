//! Centre-line (stroke) tracing: parts of a colour layer no wider than the stroke width are
//! traced as stroked centre lines instead of filled outlines.
//!
//! This is a compact subset of craft-trace's centre-line pipeline
//! (`craft-libs/crates/trace/src/centerline.rs`, `centerline/distance.rs`,
//! `centerline/thin.rs` and `centerline/graph.rs`), Copyright (c) 2026 ArtCraft Team and the
//! craft-libs contributors, MIT OR Apache-2.0 (see the repository NOTICE). It keeps:
//!
//! 1. **Distance**: an exact squared Euclidean distance transform (Felzenszwalb & Huttenlocher,
//!    "Distance Transforms of Sampled Functions", §3) in each blob crop.
//! 2. **Skeleton**: Guo–Hall A1 thinning (Guo & Hall 1989, doi:10.1145/62065.62074) with
//!    staircase removal.
//! 3. **Graph**: skeleton runs between line ends and junctions (and rings) become polylines;
//!    terminal spurs shorter than the line width are pruned.
//! 4. **Ink**: each skeleton point is moved to the middle of the line's ink across it (read from
//!    the image's anti-aliased pixels), and the stroke width is the median of the reads.
//! 5. **Curves**: each run is fitted with the same line/curve fitter as outlines.
//!
//! Not ported from craft-trace: thin-feature ("arm") extraction from wider shapes, maximal-disc
//! junction merging and split-crossing simplification, square-cap detection, and exact cut ends
//! for arms. Components whose widest point exceeds the stroke width stay filled areas.

use std::collections::BTreeSet;

use super::fit::{fit_closed, fit_piece, subpath};
use super::geom::{Pt, SubPath};
use super::outline::Style;

/// One line of a colour layer: its centre-line subpaths and the width to stroke them with.
pub(crate) struct Line {
    pub(crate) subpaths: Vec<SubPath>,
    /// Stroke width in pixels.
    pub(crate) width: f64,
}

/// A valid crop is at most this many pixels plus a one-pixel paper border.
const MAX_PIXELS: u64 = 16 * 1024 * 1024;

fn crop_size(w: usize, h: usize) -> Option<usize> {
    if w < 3 || h < 3 {
        return None;
    }
    let inner = (w - 2).checked_mul(h - 2)?;
    if inner as u64 > MAX_PIXELS {
        return None;
    }
    w.checked_mul(h).filter(|&n| n <= isize::MAX as usize)
}

/// The 8 neighbours of pixel `i` inside the `w` × `h` image.
fn neighbours(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = ((i % w) as i64, (i / w) as i64);
    const AROUND: [(i64, i64); 8] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    AROUND.into_iter().filter_map(move |(dx, dy)| {
        let (nx, ny) = (x + dx, y + dy);
        (nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64)
            .then(|| ny as usize * w + nx as usize)
    })
}

/// A grid around one line: its pixels with a one-pixel empty border.
struct Grid {
    on: Vec<bool>,
    w: usize,
    h: usize,
    /// Image position of grid pixel (0, 0).
    x0: i64,
    y0: i64,
}

impl Grid {
    fn from_component(comp: &[usize], image_width: usize) -> Option<Self> {
        if image_width == 0 {
            return None;
        }
        let xs = comp.iter().map(|&i| i % image_width);
        let ys = comp.iter().map(|&i| i / image_width);
        let (x0, x1, y0, y1) = (xs.clone().min()?, xs.max()?, ys.clone().min()?, ys.max()?);
        let (w, h) = (
            x1.checked_sub(x0)?.checked_add(3)?,
            y1.checked_sub(y0)?.checked_add(3)?,
        );
        let n = crop_size(w, h)?;
        let mut g = Self {
            on: vec![false; n],
            w,
            h,
            x0: x0 as i64 - 1,
            y0: y0 as i64 - 1,
        };
        for &i in comp {
            *g.on
                .get_mut((i / image_width - y0 + 1) * w + i % image_width - x0 + 1)? = true;
        }
        Some(g)
    }

    fn offsets(&self) -> [isize; 8] {
        let w = self.w as isize;
        [-w, -w + 1, 1, w + 1, w, w - 1, -1, -w - 1]
    }

    fn is_interior(&self, i: usize) -> bool {
        self.w > 0
            && i < self.on.len()
            && !i.is_multiple_of(self.w)
            && i % self.w + 1 < self.w
            && i / self.w > 0
            && i / self.w + 1 < self.h
    }

    /// N, NE, E, SE, S, SW, W, NW, with paper outside the interior.
    fn ring(&self, i: usize) -> [bool; 8] {
        if !self.is_interior(i) {
            return [false; 8];
        }
        self.offsets().map(|o| {
            self.on
                .get(i.wrapping_add_signed(o))
                .copied()
                .unwrap_or(false)
        })
    }

    fn interior(&self) -> impl Iterator<Item = usize> + use<> {
        let (w, h) = (self.w, self.h);
        (1..h.saturating_sub(1)).flat_map(move |y| (1..w.saturating_sub(1)).map(move |x| y * w + x))
    }

    fn neighbours(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        self.offsets()
            .into_iter()
            .map(move |o| i.wrapping_add_signed(o))
            .filter(move |&j| self.is_interior(i) && self.on.get(j) == Some(&true))
    }

    fn degree(&self, i: usize) -> usize {
        self.neighbours(i).count()
    }

    /// The centre of pixel `i` in image coordinates.
    fn centre(&self, i: usize) -> Pt {
        Pt::new(
            (self.x0 + (i % self.w) as i64) as f64 + 0.5,
            (self.y0 + (i / self.w) as i64) as f64 + 0.5,
        )
    }
}

/// Guo–Hall A1's test for a pixel with neighbours `p` (P2..P9) in sub-iteration `step`.
fn guo_hall_removable(p: &[bool; 8], step: usize) -> bool {
    let [p2, p3, p4, p5, p6, p7, p8, p9] = *p;
    let c = usize::from(!p2 && (p3 || p4))
        + usize::from(!p4 && (p5 || p6))
        + usize::from(!p6 && (p7 || p8))
        + usize::from(!p8 && (p9 || p2));
    let n1 = usize::from(p9 || p2)
        + usize::from(p3 || p4)
        + usize::from(p5 || p6)
        + usize::from(p7 || p8);
    let n2 = usize::from(p2 || p3)
        + usize::from(p4 || p5)
        + usize::from(p6 || p7)
        + usize::from(p8 || p9);
    let m = if step == 0 {
        (p6 || p7 || !p9) && p8
    } else {
        (p2 || p3 || !p5) && p4
    };
    c == 1 && (2..=3).contains(&n1.min(n2)) && !m
}

/// Thins `g` in place: Guo–Hall rounds, then staircase removal.
fn thin(g: &mut Grid) {
    let n = g.on.len();
    for _ in 0..g.w + g.h {
        let mut any = false;
        for step in 0..2 {
            let picked: Vec<usize> = (0..n)
                .filter(|&i| {
                    g.on.get(i) == Some(&true)
                        && g.is_interior(i)
                        && guo_hall_removable(&g.ring(i), step)
                })
                .collect();
            any |= !picked.is_empty();
            for i in picked {
                if let Some(on) = g.on.get_mut(i) {
                    *on = false;
                }
            }
        }
        if !any {
            break;
        }
    }
    // Staircase removal: sequential, in scan order, until stable (at most 4 passes).
    for _ in 0..4 {
        let mut changed = false;
        for i in 0..g.on.len() {
            if g.on.get(i) != Some(&true) || g.degree(i) < 3 {
                continue;
            }
            let p = g.ring(i);
            // Yokoi's x1..x8 = E, NE, N, NW, W, SW, S, SE.
            let x = [p[2], p[1], p[0], p[7], p[6], p[5], p[4], p[3]];
            let off = |k: usize| !x.get(k % 8).copied().unwrap_or(false);
            let c8: usize = [0usize, 2, 4, 6]
                .iter()
                .map(|&k| usize::from(off(k)) - usize::from(off(k) && off(k + 1) && off(k + 2)))
                .sum();
            if c8 == 1 {
                if let Some(on) = g.on.get_mut(i) {
                    *on = false;
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Felzenszwalb & Huttenlocher's 1-D squared distance transform.
fn transform(f: &[f64], out: &mut [f64], envelope: &mut Vec<(usize, f64)>) -> Option<()> {
    const FAR: f64 = 1e20;
    envelope.clear();
    for (q, &fq) in f.iter().enumerate() {
        let mut left = -FAR;
        while let Some(&(v, z)) = envelope.last() {
            let (qf, vf) = (q as f64, v as f64);
            left = ((fq + qf * qf) - (*f.get(v)? + vf * vf)) / (2.0 * (qf - vf));
            if left > z {
                break;
            }
            envelope.pop();
        }
        if envelope.is_empty() {
            left = -FAR;
        }
        envelope.push((q, left));
    }
    let mut k = 0;
    for (q, d) in out.iter_mut().enumerate() {
        while envelope.get(k + 1).is_some_and(|&(_, z)| z < q as f64) {
            k += 1;
        }
        let &(v, _) = envelope.get(k)?;
        *d = (q as f64 - v as f64).powi(2) + *f.get(v)?;
    }
    Some(())
}

/// Squared centre-to-paper distances for a validated, paper-bordered component crop.
fn squared_distance(mask: &[bool], w: usize, h: usize) -> Option<Vec<f32>> {
    let size = crop_size(w, h)?;
    if mask.len() != size {
        return None;
    }
    let mut grid: Vec<f64> = mask.iter().map(|&on| if on { 1e20 } else { 0.0 }).collect();
    let n = w.max(h);
    let (mut f, mut d, mut envelope) = (vec![0.0; n], vec![0.0; n], Vec::with_capacity(n));
    for x in 0..w {
        for (y, v) in f.get_mut(..h)?.iter_mut().enumerate() {
            *v = *grid.get(y * w + x)?;
        }
        transform(f.get(..h)?, d.get_mut(..h)?, &mut envelope)?;
        for (y, &v) in d.get(..h)?.iter().enumerate() {
            *grid.get_mut(y * w + x)? = v;
        }
    }
    for row in grid.chunks_exact_mut(w) {
        transform(row, d.get_mut(..w)?, &mut envelope)?;
        row.copy_from_slice(d.get(..w)?);
    }
    Some(grid.into_iter().map(|v| v as f32).collect())
}

/// A skeleton graph node (a line end or a junction).
struct Node {
    pos: Pt,
    /// Radius of the node's maximal disc (distance to the ink's edge), px.
    r: f64,
    junction: bool,
}

/// A skeleton run between two nodes, or a closed ring.
struct Branch {
    pts: Vec<Pt>,
    ends: [Option<usize>; 2],
    closed: bool,
}

impl Branch {
    fn length(&self) -> f64 {
        self.pts
            .windows(2)
            .map(|w| w[0].distance(w[1]))
            .sum::<f64>()
            + if self.closed {
                self.pts
                    .first()
                    .zip(self.pts.last())
                    .map_or(0.0, |(a, b)| a.distance(*b))
            } else {
                0.0
            }
    }
}

struct Graph {
    nodes: Vec<Node>,
    branches: Vec<Branch>,
}

/// Builds the skeleton graph: nodes are line ends and junction clusters, branches are the runs
/// between them (and rings with no node).
fn build_graph(g: &Grid, dist: &[f32]) -> Option<Graph> {
    let n = g.on.len();
    if g.on.len() != n || dist.len() != n {
        return None;
    }
    let dval = |i: usize| f64::from(dist.get(i).copied().unwrap_or(0.0)).sqrt();
    let degree: Vec<u8> = (0..n)
        .map(|i| {
            if g.on.get(i) == Some(&true) {
                g.degree(i) as u8
            } else {
                0
            }
        })
        .collect();
    let mut node_of = vec![usize::MAX; n];
    let mut graph = Graph {
        nodes: Vec::new(),
        branches: Vec::new(),
    };
    let mut members = Vec::new();
    // Ends on their own; touching junction pixels together, deepest pixel first on ties.
    for i in g.interior() {
        let pixel_degree = *degree.get(i)?;
        if g.on.get(i) != Some(&true)
            || pixel_degree == 2
            || pixel_degree == 0
            || *node_of.get(i)? != usize::MAX
        {
            continue;
        }
        let id = graph.nodes.len();
        *node_of.get_mut(i)? = id;
        members.clear();
        members.push(i);
        if pixel_degree > 2 {
            let mut cursor = 0;
            while let Some(&pixel) = members.get(cursor) {
                cursor += 1;
                for neighbour in g.neighbours(pixel) {
                    if *node_of.get(neighbour)? == usize::MAX && *degree.get(neighbour)? > 2 {
                        *node_of.get_mut(neighbour)? = id;
                        members.push(neighbour);
                    }
                }
            }
        }
        let best = members
            .iter()
            .copied()
            .max_by(|&a, &b| dval(a).total_cmp(&dval(b)).then(b.cmp(&a)))?;
        graph.nodes.push(Node {
            pos: g.centre(best),
            r: (dval(best) - 0.5).max(0.5),
            junction: pixel_degree > 2,
        });
    }
    let mut visited = vec![false; n];
    let mut seen_edge = BTreeSet::new();
    for pixel in g.interior() {
        let node = *node_of.get(pixel)?;
        if node == usize::MAX {
            continue;
        }
        for neighbour in g.neighbours(pixel) {
            let next_node = *node_of.get(neighbour)?;
            if next_node == node {
                continue;
            }
            if next_node != usize::MAX {
                if seen_edge.insert((pixel.min(neighbour), pixel.max(neighbour))) {
                    graph.branches.push(Branch {
                        pts: vec![graph.nodes.get(node)?.pos, graph.nodes.get(next_node)?.pos],
                        ends: [Some(node), Some(next_node)],
                        closed: false,
                    });
                }
                continue;
            }
            if *visited.get(neighbour)? {
                continue;
            }
            let mut pixels = vec![pixel];
            let (mut previous, mut current) = (pixel, neighbour);
            let mut guard = n;
            while *node_of.get(current)? == usize::MAX && guard > 0 {
                guard -= 1;
                *visited.get_mut(current)? = true;
                pixels.push(current);
                let Some(next) = g.neighbours(current).find(|&candidate| {
                    candidate != previous
                        && (visited.get(candidate) == Some(&false)
                            || node_of.get(candidate) != Some(&usize::MAX))
                }) else {
                    break;
                };
                (previous, current) = (current, next);
            }
            if guard == 0 {
                return None;
            }
            let end = (*node_of.get(current)? != usize::MAX).then_some(*node_of.get(current)?);
            if end.is_some() {
                pixels.push(current);
            }
            let mut points: Vec<Pt> = pixels.iter().map(|&i| g.centre(i)).collect();
            *points.first_mut()? = graph.nodes.get(node)?.pos;
            if let Some(end) = end {
                *points.last_mut()? = graph.nodes.get(end)?.pos;
            }
            graph.branches.push(Branch {
                pts: points,
                ends: [Some(node), end],
                closed: false,
            });
        }
    }
    // Rings: cycles of degree-2 pixels with no node.
    for start in g.interior() {
        if g.on.get(start) != Some(&true)
            || degree.get(start) != Some(&2)
            || *visited.get(start)?
            || *node_of.get(start)? != usize::MAX
        {
            continue;
        }
        let mut pixels = vec![];
        let (mut previous, mut current) = (usize::MAX, start);
        let mut closed = false;
        let mut guard = n;
        while guard > 0 {
            guard -= 1;
            *visited.get_mut(current)? = true;
            pixels.push(current);
            let Some(next) = g
                .neighbours(current)
                .find(|&candidate| candidate != previous && visited.get(candidate) == Some(&false))
            else {
                closed =
                    g.neighbours(current).any(|neighbour| neighbour == start) && pixels.len() > 2;
                break;
            };
            (previous, current) = (current, next);
        }
        if guard == 0 {
            return None;
        }
        graph.branches.push(Branch {
            pts: pixels.iter().map(|&i| g.centre(i)).collect(),
            ends: [None, None],
            closed,
        });
    }
    Some(graph)
}

impl Graph {
    fn degrees(&self) -> Vec<usize> {
        let mut deg = vec![0usize; self.nodes.len()];
        for b in &self.branches {
            for e in b.ends.iter().flatten() {
                if let Some(d) = deg.get_mut(*e) {
                    *d += 1;
                }
            }
        }
        deg
    }

    /// Prune terminal spurs: a branch ending at a line end is dropped when it reaches less than
    /// the pruning threshold beyond the junction it hangs from. Repeated until stable.
    fn prune(&mut self, max_width: f64) {
        loop {
            let deg = self.degrees();
            let mut drop: Option<usize> = None;
            for (i, b) in self.branches.iter().enumerate() {
                if b.closed {
                    continue;
                }
                let leaf = match (b.ends[0], b.ends[1]) {
                    (Some(a), Some(c))
                        if (deg[a] == 1 && deg[c] > 1) || (deg[c] == 1 && deg[a] > 1) =>
                    {
                        Some(if deg[a] == 1 { (a, c) } else { (c, a) })
                    }
                    _ => None,
                };
                let Some((leaf_node, junction)) = leaf else {
                    continue;
                };
                let node = &self.nodes[junction];
                let threshold = (1.5 * (2.0 * node.r).min(max_width)).max(3.0);
                if b.length() - node.r < threshold {
                    drop = Some(i);
                    let _ = leaf_node;
                    break;
                }
            }
            let Some(i) = drop else { break };
            let removed = self.branches.remove(i);
            for e in removed.ends.iter().flatten() {
                let deg = self.degrees();
                if deg.get(*e).copied().unwrap_or(0) == 0 {
                    self.nodes[*e].junction = false;
                }
            }
        }
    }
}

/// What the image says of a line's ink.
struct Ink<'a> {
    rgba: &'a [[u8; 4]],
    w: usize,
    h: usize,
    /// The line's colour.
    color: [f64; 3],
    /// How far (pixels) from the skeleton the ink is looked for.
    reach: i64,
}

/// The ink across a line at one point: where its middle lies from the point, how wide it is, and
/// whether its edges are soft (some pixel is part ink, part paper).
struct Across {
    middle: f64,
    width: f64,
    soft: bool,
}

impl Ink<'_> {
    fn far(&self, x: i64, y: i64) -> Option<f64> {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            return None;
        }
        let p = self.rgba.get(y as usize * self.w + x as usize)?;
        Some(
            p[..3]
                .iter()
                .zip(self.color)
                .map(|(&v, c)| (f64::from(v) - c).powi(2))
                .sum::<f64>()
                .sqrt(),
        )
    }

    /// How far the paper's colour is from the line's around pixel `(x, y)`: the farthest colour
    /// within reach, along its row and its column.
    fn paper(&self, x: i64, y: i64) -> f64 {
        (-self.reach..=self.reach)
            .flat_map(|k| [self.far(x + k, y), self.far(x, y + k)])
            .flatten()
            .fold(0.0, f64::max)
    }

    /// The ink across the line through the pixel `p` lies in: along its column (`upright`) or row.
    fn across(&self, p: Pt, upright: bool) -> Option<Across> {
        if !p.x.is_finite() || !p.y.is_finite() {
            return None;
        }
        let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
        let paper = self.paper(x, y);
        // Paper too like the ink says nothing.
        if paper < 24.0 {
            return None;
        }
        let tone = |k: i64| {
            (if upright {
                self.far(x, y + k)
            } else {
                self.far(x + k, y)
            })
            .map_or(0.0, |d| (1.0 - d / paper).clamp(0.0, 1.0))
        };
        // From the pixel with most ink near the skeleton's out to where the ink ends, or rises
        // again (another line).
        let peak = [0, -1, 1, -2, 2].into_iter().fold(0, |best, k| {
            if tone(k) > tone(best) + 1e-9 {
                k
            } else {
                best
            }
        });
        let here = tone(peak);
        let (mut sum, mut moment, mut soft) = (here, here * peak as f64, here > 0.1 && here < 0.9);
        for side in [-1, 1] {
            let mut last = here;
            for k in 1..=self.reach {
                let t = tone(peak + side * k);
                if t < 0.04 || t > last + 0.1 {
                    break;
                }
                sum += t;
                moment += t * (peak + side * k) as f64;
                soft |= t > 0.1 && t < 0.9;
                last = t;
            }
        }
        let centre = if upright {
            y as f64 + 0.5 - p.y
        } else {
            x as f64 + 0.5 - p.x
        };
        (sum > 0.0).then_some(Across {
            middle: centre + moment / sum,
            width: sum,
            soft,
        })
    }

    /// How much ink (pixels) lies beyond `tip`, going `dir` (a unit vector).
    fn beyond(&self, tip: Pt, dir: Pt) -> f64 {
        if !tip.x.is_finite() || !tip.y.is_finite() || !dir.x.is_finite() || !dir.y.is_finite() {
            return 0.0;
        }
        let paper = self.paper(tip.x.floor() as i64, tip.y.floor() as i64);
        if paper < 24.0 {
            return 0.0;
        }
        let mut sum = 0.0;
        for step in 1..=4 * (self.reach + 2) {
            let q = tip + dir * (step as f64 * 0.25);
            let t = self
                .far(q.x.floor() as i64, q.y.floor() as i64)
                .map_or(0.0, |d| (1.0 - d / paper).clamp(0.0, 1.0));
            if t < 0.04 {
                break;
            }
            sum += 0.25 * t;
        }
        sum
    }
}

/// The centre lines of one line component (pixel indices of the `w`-wide image).
#[allow(clippy::too_many_arguments)]
fn trace_line(
    mut g: Grid,
    dist: &[f32],
    pixels: usize,
    max_width: f64,
    rgba: &[[u8; 4]],
    image_w: usize,
    image_h: usize,
    ink_color: [f64; 3],
    style: &Style,
) -> Option<Line> {
    thin(&mut g);
    let mut graph = build_graph(&g, dist)?;
    graph.prune(max_width);
    let meet = graph.degrees();
    if graph.branches.is_empty() {
        return None;
    }
    // The line's mean width: its pixels over its length (the skeleton stops about half a width
    // short of each end).
    let length: f64 = graph.branches.iter().map(Branch::length).sum();
    let px = pixels as f64;
    let coarse =
        ((-length + (length * length + 4.0 * px).sqrt()) / 2.0).clamp(1.0, max_width.max(1.0));
    let ink = Ink {
        rgba,
        w: image_w,
        h: image_h,
        color: ink_color,
        reach: (max_width / 2.0).ceil().clamp(1.0, 64.0) as i64 + 2,
    };
    let (mut widths, mut soft, mut read) = (vec![], 0usize, 0usize);
    for r in &mut graph.branches {
        let n = r.pts.len();
        let old = r.pts.clone();
        for i in 0..n {
            // A junction stays where its pixels put it.
            if branch_end_at(r.ends, i, n).is_some_and(|e| meet.get(e).is_some_and(|&d| d > 1)) {
                continue;
            }
            let (a, b) = if r.closed {
                (*old.get((i + n - 2 % n) % n)?, *old.get((i + 2) % n)?)
            } else {
                (
                    *old.get(i.saturating_sub(2))?,
                    *old.get((i + 2).min(n - 1))?,
                )
            };
            let d = b - a;
            if d.hypot() < 1e-9 {
                continue;
            }
            let upright = d.x.abs() >= d.y.abs();
            let Some(across) = ink.across(*old.get(i)?, upright) else {
                continue;
            };
            let moved = if upright {
                Pt::new(old[i].x, old[i].y + across.middle)
            } else {
                Pt::new(old[i].x + across.middle, old[i].y)
            };
            r.pts[i] = moved;
            widths.push(across.width * if upright { d.x.abs() } else { d.y.abs() } / d.hypot());
            read += 1;
            soft += usize::from(across.soft);
        }
    }
    // The stroke is as wide as the ink at the line's middle point (where no ink could be read, as
    // wide as its pixels make it).
    let mid = widths.len() / 2;
    let width = if widths.is_empty() {
        coarse
    } else {
        *widths.select_nth_unstable_by(mid, f64::total_cmp).1
    };
    let width = width.clamp(0.25, max_width.max(1.0));
    // Extend an open end that stops short of the ink by the reach beyond the tip, less the half
    // width its cap adds.
    for r in graph
        .branches
        .iter_mut()
        .filter(|r| !r.closed && r.pts.len() >= 2)
    {
        for k in 0..2 {
            if r.ends
                .get(k)
                .copied()
                .flatten()
                .is_some_and(|e| meet.get(e).is_some_and(|&d| d > 1))
            {
                continue;
            }
            let n = r.pts.len();
            let at = |i: usize| {
                if k == 0 {
                    i.min(n - 1)
                } else {
                    n - 1 - i.min(n - 1)
                }
            };
            let tip = r.pts[at(0)];
            let inner = r.pts[at((width.round().clamp(0.0, n as f64) as usize + 2).max(3))];
            let d = tip - inner;
            if d.hypot() < 1e-9 {
                continue;
            }
            let along = d / d.hypot();
            let reach = ink.beyond(tip, along);
            let more = reach - width / 2.0;
            if more > 0.05 && more > 1.0 - (tip - inner).hypot() {
                let i = at(0);
                r.pts[i] = tip + along * more;
            }
        }
    }
    let mut style = *style;
    if read > 0 && soft * 4 < read {
        // Hard pixels: the middle is only known to about half a pixel (as for outlines).
        style.tol *= 2.5;
        style.line_tol *= 2.5;
        style.sigma = 1.5;
    }
    let subpaths: Vec<SubPath> = graph
        .branches
        .iter()
        .filter_map(|r| {
            if r.closed {
                subpath(&fit_closed(&r.pts, &style)?, true)
            } else {
                subpath(&fit_piece(&r.pts, &style, false), false)
            }
        })
        .collect();
    if subpaths.is_empty() {
        return None;
    }
    let _ = pixels;
    Some(Line { subpaths, width })
}

fn branch_end_at(ends: [Option<usize>; 2], index: usize, len: usize) -> Option<usize> {
    if index == 0 {
        ends[0]
    } else if index + 1 == len {
        ends[1]
    } else {
        None
    }
}

/// The lines of colour `label` in `labels` (`w` × `h`, row-major) no wider than `max_width`
/// pixels, and which pixels they cover (to leave out of the filled areas). `ink` is the colour of
/// the layer's ink (its palette colour), which the lines' middles and widths are read against.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lines(
    labels: &[u16],
    label: u16,
    w: usize,
    h: usize,
    max_width: f64,
    rgba: &[[u8; 4]],
    ink: [f64; 3],
    style: &Style,
) -> (Vec<bool>, Vec<Line>) {
    let mut out = vec![];
    let n = w.saturating_mul(h);
    let mut thin_pixels = vec![false; n];
    if n == 0
        || n != labels.len()
        || n as u64 > MAX_PIXELS
        || !max_width.is_finite()
        || max_width <= 0.0
        || !ink.iter().all(|v| v.is_finite())
    {
        return (thin_pixels, out);
    }
    let mask = |i: usize| labels.get(i) == Some(&label);
    let mut seen = vec![false; w * h];
    for start in 0..w * h {
        if !mask(start) || seen[start] {
            continue;
        }
        let mut comp = vec![];
        seen[start] = true;
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            comp.push(i);
            for j in neighbours(i, w, h) {
                if mask(j) && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        // Only components whose widest point fits within the stroke width become centre lines.
        let Some(g) = Grid::from_component(&comp, w) else {
            continue;
        };
        let Some(dt) = squared_distance(&g.on, g.w, g.h) else {
            continue;
        };
        let widest = 2.0 * f64::from(dt.iter().copied().fold(0.0f32, f32::max)).sqrt() - 1.0;
        if widest > max_width {
            continue;
        }
        if let Some(line) = trace_line(g, &dt, comp.len(), max_width, rgba, w, h, ink, style) {
            for &i in &comp {
                thin_pixels[i] = true;
            }
            out.push(line);
        }
    }
    (thin_pixels, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels_of(w: usize, h: usize, f: impl Fn(usize, usize) -> u16) -> Vec<u16> {
        (0..w * h).map(|i| f(i % w, i / w)).collect()
    }

    #[test]
    fn edt_equals_brute_force_on_a_random_mask() {
        let mut seed = 19u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize
        };
        for case in 0..40 {
            let (w, h) = (3 + rnd() % 16, 3 + rnd() % 16);
            let mask: Vec<bool> = (0..w * h)
                .map(|i| {
                    i >= w
                        && i < w * (h - 1)
                        && i % w != 0
                        && i % w + 1 < w
                        && (case % 5 == 0 || rnd() % 4 != 0)
                })
                .collect();
            let d = squared_distance(&mask, w, h).unwrap();
            for (i, &actual) in d.iter().enumerate() {
                let expected = mask
                    .iter()
                    .enumerate()
                    .filter(|&(_, &on)| !on)
                    .map(|(j, _)| {
                        let dx = (i % w).abs_diff(j % w);
                        let dy = (i / w).abs_diff(j / w);
                        (dx * dx + dy * dy) as f32
                    })
                    .min_by(f32::total_cmp)
                    .unwrap();
                assert_eq!(actual, expected, "case {case}, pixel {i}");
            }
        }
    }

    #[test]
    fn a_thick_bar_thins_to_a_one_pixel_line() {
        let (w, h) = (40usize, 12usize);
        let mask: Vec<bool> = (0..w * h)
            .map(|i| (3..37).contains(&(i % w)) && (3..8).contains(&(i / w)))
            .collect();
        let comp: Vec<usize> = mask
            .iter()
            .enumerate()
            .filter_map(|(i, &on)| on.then_some(i))
            .collect();
        let mut g = Grid::from_component(&comp, w).unwrap();
        thin(&mut g);
        let on: Vec<usize> = (0..g.on.len()).filter(|&i| g.on[i]).collect();
        assert!(on.len() >= 20, "{} pixels", on.len());
        assert!(on.iter().all(|&i| g.degree(i) <= 2));
        assert!(!on.is_empty());
    }

    #[test]
    fn a_horizontal_line_is_traced_as_one_stroke_at_its_width() {
        // A black line 3 px wide (rows 4..7, columns 4..36) on white.
        let (w, h) = (40usize, 12usize);
        let labels = labels_of(w, h, |x, y| {
            u16::from((4..36).contains(&x) && (4..7).contains(&y))
        });
        let rgba: Vec<[u8; 4]> = labels
            .iter()
            .map(|&l| {
                if l == 1 {
                    [0, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                }
            })
            .collect();
        let (thin_pixels, lines) = lines(
            &labels,
            1,
            w,
            h,
            10.0,
            &rgba,
            [0.0, 0.0, 0.0],
            &Style::default(),
        );
        assert_eq!(lines.len(), 1, "one line");
        assert_eq!(thin_pixels.iter().filter(|&&t| t).count(), 96);
        let line = &lines[0];
        assert!((line.width - 3.0).abs() < 0.6, "width {}", line.width);
        assert!(!line.subpaths.is_empty());
        // The centre line runs horizontally near y = 5.5 and spans most of the line.
        let pts: Vec<Pt> = line
            .subpaths
            .iter()
            .flat_map(|sp| sp.anchors.iter().map(|a| a.p))
            .collect();
        assert!(pts.iter().all(|p| (p.y - 5.5).abs() < 1.0), "{pts:?}");
        let (lo, hi) = pts
            .iter()
            .fold((f64::MAX, f64::MIN), |m, p| (m.0.min(p.x), m.1.max(p.x)));
        assert!(hi - lo > 25.0, "line spans {lo}..{hi}");
    }

    #[test]
    fn a_wide_blob_stays_a_filled_area() {
        let (w, h) = (24usize, 24usize);
        let labels = labels_of(w, h, |x, y| {
            u16::from((4..20).contains(&x) && (4..20).contains(&y))
        });
        let rgba: Vec<[u8; 4]> = labels
            .iter()
            .map(|&l| {
                if l == 1 {
                    [0, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                }
            })
            .collect();
        let (thin_pixels, lines) = lines(
            &labels,
            1,
            w,
            h,
            4.0,
            &rgba,
            [0.0, 0.0, 0.0],
            &Style::default(),
        );
        assert!(lines.is_empty());
        assert!(thin_pixels.iter().all(|&t| !t));
    }
}
