//! Boundary following on the pixel-crack grid.
//!
//! Vertices are pixel corners `(x, y)` with `0 ≤ x ≤ w`, `0 ≤ y ≤ h`. Every edge between an inside
//! and an outside pixel becomes a directed edge with the inside pixel on its right (y down), so
//! outer boundaries run clockwise and holes counter-clockwise. At a saddle (two inside pixels
//! touching only diagonally) the walk turns right, which keeps diagonal neighbours apart — the
//! same 4-connectivity used to label components.
//!
//! Adapted from craft-trace (`craft-libs/crates/trace/src/contour.rs`), Copyright (c) 2026
//! ArtCraft Team and the craft-libs contributors, MIT OR Apache-2.0 (see the repository NOTICE).

/// A closed boundary loop.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Loop {
    /// Corner vertices in order (the loop closes back to the first).
    pub(crate) pts: Vec<(i32, i32)>,
    /// Twice the signed area (positive = outer boundary, negative = hole).
    pub(crate) area2: i64,
}

/// One 4-connected component of the mask: its outer loop and holes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Component {
    pub(crate) outer: Loop,
    pub(crate) holes: Vec<Loop>,
    /// Inside pixel count.
    pub(crate) pixels: usize,
}

const R: u8 = 1;
const D: u8 = 2;
const L: u8 = 4;
const U: u8 = 8;

fn right_of(d: u8) -> u8 {
    match d {
        R => D,
        D => L,
        L => U,
        _ => R,
    }
}

fn step(d: u8) -> (i32, i32) {
    match d {
        R => (1, 0),
        D => (0, 1),
        L => (-1, 0),
        _ => (0, -1),
    }
}

/// 4-connected component labels (`u32::MAX` outside) and per-component pixel counts.
pub(crate) fn label(mask: &[bool], w: usize, h: usize) -> (Vec<u32>, Vec<usize>) {
    let mut comp = vec![u32::MAX; w * h];
    let mut sizes = Vec::new();
    let mut stack: Vec<u32> = Vec::new();
    for s in 0..w * h {
        if !mask[s] || comp[s] != u32::MAX {
            continue;
        }
        let id = sizes.len() as u32;
        let mut n = 0usize;
        comp[s] = id;
        stack.push(s as u32);
        while let Some(i) = stack.pop() {
            let i = i as usize;
            n += 1;
            let (x, y) = (i % w, i / w);
            let mut go = |j: usize| {
                if mask[j] && comp[j] == u32::MAX {
                    comp[j] = id;
                    stack.push(j as u32);
                }
            };
            if x > 0 {
                go(i - 1);
            }
            if x + 1 < w {
                go(i + 1);
            }
            if y > 0 {
                go(i - w);
            }
            if y + 1 < h {
                go(i + w);
            }
        }
        sizes.push(n);
    }
    (comp, sizes)
}

/// Trace every component of `mask` (row-major, `w × h`; a mask of another length gives nothing).
///
/// A walk around the mask's pixels with the inside on the right. Each turn is worked out during
/// the walk from the two pixels ahead of the current corner: turn right if the one ahead on the
/// right is outside, go straight if the one ahead on the left is, else turn left (so at a saddle
/// the walk turns right and diagonal pixels stay apart). A loop starts at the top edge of an
/// inside pixel whose upper neighbour is outside, found by scanning the pixels in order; one flag
/// per pixel records whether the walk has been along its top edge, so that each loop is walked
/// once.
pub(crate) fn trace_mask(mask: &[bool], w: usize, h: usize) -> Vec<Component> {
    if w.checked_mul(h) != Some(mask.len()) {
        return vec![];
    }
    let (comp, sizes) = label(mask, w, h);
    let inside = |x: i32, y: i32| {
        x >= 0
            && y >= 0
            && (x as usize) < w
            && (y as usize) < h
            && mask.get(y as usize * w + x as usize) == Some(&true)
    };
    // The pixels ahead of corner (x, y) going `d`: on the right of the way and on its left.
    let ahead = |x: i32, y: i32, d: u8| {
        let (nw, ne, se, sw) = ((x - 1, y - 1), (x, y - 1), (x, y), (x - 1, y));
        let (r, l) = match d {
            R => (se, ne),
            D => (sw, se),
            L => (nw, sw),
            _ => (ne, nw),
        };
        (inside(r.0, r.1), inside(l.0, l.1))
    };
    // A loop has fewer edges than the grid has corners, four times over.
    let longest = 4 * (w + 1) * (h + 1);
    let mut walked = vec![false; w * h];
    let mut outers: Vec<Option<Loop>> = vec![None; sizes.len()];
    let mut holes: Vec<Vec<Loop>> = vec![Vec::new(); sizes.len()];
    for (s, (&on, &owner)) in mask.iter().zip(&comp).enumerate() {
        // Every loop has a rightward edge (the top edge of some inside pixel); start there so the
        // loop closes exactly (right-turn rule at the start corner, too).
        if !on || walked.get(s) != Some(&false) || (s >= w && mask.get(s - w) == Some(&true)) {
            continue;
        }
        let (sx, sy) = ((s % w) as i32, (s / w) as i32);
        if let Some(v) = walked.get_mut(s) {
            *v = true;
        }
        let mut pts = vec![(sx, sy)];
        let (mut x, mut y) = (sx + 1, sy);
        let mut d = R;
        let mut area2: i64 = 0;
        let mut prev = (sx, sy);
        for _ in 0..longest {
            area2 += i64::from(prev.0) * i64::from(y) - i64::from(x) * i64::from(prev.1);
            prev = (x, y);
            let (right, left) = ahead(x, y, d);
            let next = if !right {
                right_of(d)
            } else if !left {
                d
            } else {
                // left turn
                right_of(right_of(right_of(d)))
            };
            if (x, y) == (sx, sy) && next == R {
                break;
            }
            if next == R {
                if let Some(v) = walked.get_mut(y as usize * w + x as usize) {
                    *v = true;
                }
            }
            // Keep only turn vertices.
            if next != d {
                pts.push((x, y));
            }
            let (dx, dy) = step(next);
            x += dx;
            y += dy;
            d = next;
        }
        let l = Loop { pts, area2 };
        if l.area2 > 0 {
            if let Some(o) = outers.get_mut(owner as usize) {
                *o = Some(l);
            }
        } else if let Some(hs) = holes.get_mut(owner as usize) {
            hs.push(l);
        }
    }
    let mut out = Vec::with_capacity(sizes.len());
    for ((o, hs), &pixels) in outers.into_iter().zip(holes).zip(&sizes) {
        if let Some(outer) = o {
            out.push(Component {
                outer,
                holes: hs,
                pixels,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single(mask: &[bool], w: usize, h: usize) -> Component {
        trace_mask(mask, w, h).remove(0)
    }

    #[test]
    fn a_solid_square_is_one_clockwise_loop() {
        let (w, h) = (4, 4);
        let mask: Vec<bool> = (0..w * h)
            .map(|i| (1..3).contains(&(i % w)) && (1..3).contains(&(i / w)))
            .collect();
        let comp = single(&mask, w, h);
        assert_eq!(comp.outer.area2, 8);
        assert!(comp.holes.is_empty());
        assert_eq!(comp.pixels, 4);
        assert_eq!(comp.outer.pts, vec![(1, 1), (3, 1), (3, 3), (1, 3)]);
    }

    #[test]
    fn a_ring_has_an_outer_loop_and_an_opposite_winding_hole() {
        let (w, h) = (5, 5);
        let mask: Vec<bool> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                (1..4).contains(&x) && (1..4).contains(&y) && !(x == 2 && y == 2)
            })
            .collect();
        let comp = single(&mask, w, h);
        // The outer loop bounds the 3x3 ring (area 9) and the hole is its centre pixel.
        assert_eq!(comp.outer.area2, 18);
        assert_eq!(comp.holes.len(), 1);
        assert_eq!(comp.holes[0].area2, -2);
        assert_eq!(comp.pixels, 8);
    }

    #[test]
    fn diagonal_pixels_stay_separate_components() {
        let mask = [true, false, false, true];
        let comps = trace_mask(&mask, 2, 2);
        assert_eq!(comps.len(), 2);
        assert!(comps.iter().all(|c| c.pixels == 1 && c.outer.area2 == 2));
    }

    #[test]
    fn a_mask_of_the_wrong_length_gives_nothing() {
        assert!(trace_mask(&[true; 3], 2, 2).is_empty());
        assert!(trace_mask(&[true; 4], usize::MAX, 2).is_empty());
    }

    #[test]
    fn every_4x4_mask_has_one_outer_per_component() {
        for bits in 0u32..(1 << 16) {
            let mask: Vec<bool> = (0..16).map(|i| bits >> i & 1 == 1).collect();
            let (_, sizes) = label(&mask, 4, 4);
            let comps = trace_mask(&mask, 4, 4);
            assert_eq!(comps.len(), sizes.len(), "{bits:016b}");
            assert_eq!(
                comps.iter().map(|c| c.pixels).sum::<usize>(),
                sizes.iter().sum::<usize>()
            );
            for c in &comps {
                assert!(c.outer.area2 > 0);
                assert!(c.holes.iter().all(|h| h.area2 < 0));
                assert_eq!(
                    c.outer.area2 + c.holes.iter().map(|h| h.area2).sum::<i64>(),
                    2 * c.pixels as i64
                );
            }
        }
    }
}
