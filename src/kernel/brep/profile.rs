//! Exact profile curves from a sketch profile. The sketch hands over its closed loops as
//! sampled polygons that remember, per segment, the sketch entity it came from; here runs of
//! one entity become exact lines and arcs again (arcs are recognised from their samples, which
//! lie exactly on the circle). Splines, ellipses and conics stay polylines.

use crate::kernel::math::*;
use crate::sketch::sketch::ProfileLoop;
use std::f64::consts::{PI, TAU};

/// One exact piece of a profile loop.
#[derive(Clone, Debug, PartialEq)]
pub enum Seg2 {
    Line(V2, V2),
    /// c + r·(cos a, sin a) for a from a0 turning by `sweep` (positive = counter-clockwise)
    Arc { c: V2, r: f64, a0: f64, sweep: f64 },
    Poly(Vec<V2>),
}

impl Seg2 {
    pub fn start(&self) -> V2 {
        self.at(0.0)
    }
    pub fn end(&self) -> V2 {
        self.at(1.0)
    }
    /// Point at fraction s of the piece.
    pub fn at(&self, s: f64) -> V2 {
        match self {
            Seg2::Line(a, b) => *a + (*b - *a) * s,
            Seg2::Arc { c, r, a0, sweep } => {
                let a = a0 + sweep * s;
                *c + V2::new(a.cos(), a.sin()) * *r
            }
            Seg2::Poly(p) => {
                if s >= 1.0 {
                    return *p.last().unwrap();
                }
                let t = s * (p.len() - 1) as f64;
                let i = (t.floor() as usize).min(p.len() - 2);
                p[i] + (p[i + 1] - p[i]) * (t - i as f64)
            }
        }
    }
    /// Direction of travel at fraction s.
    pub fn tangent(&self, s: f64) -> V2 {
        match self {
            Seg2::Line(a, b) => safe_norm2(*b - *a, V2::X),
            Seg2::Arc { a0, sweep, .. } => {
                let a = a0 + sweep * s;
                V2::new(-a.sin(), a.cos()) * sweep.signum()
            }
            Seg2::Poly(p) => {
                let t = s * (p.len() - 1) as f64;
                let i = (t.floor() as usize).min(p.len() - 2);
                safe_norm2(p[i + 1] - p[i], V2::X)
            }
        }
    }
}

/// A profile loop as exact pieces; `tag_of[i]` is the tag of piece i, `first_seg[i]` the sample
/// segment of the sketch loop it starts at.
#[derive(Clone, Debug)]
pub struct ExactLoop {
    pub segs: Vec<Seg2>,
    pub first_seg: Vec<usize>,
    /// signed area of the loop (> 0 counter-clockwise)
    pub area: f64,
}

/// Centre of the circle through three points.
fn circumcenter(a: V2, b: V2, c: V2) -> Option<V2> {
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    if d.abs() < 1e-14 {
        return None;
    }
    let (a2, b2, c2) = (a.length_squared(), b.length_squared(), c.length_squared());
    Some(V2::new((a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d, (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d))
}

/// The arc through the points, if they all lie on one circle.
fn fit_arc(pts: &[V2]) -> Option<Seg2> {
    let m = pts.len();
    if m < 4 {
        return None;
    }
    let c = circumcenter(pts[0], pts[m / 3], pts[2 * m / 3])?;
    let r = (pts[0] - c).length();
    let scale = r.max(1.0);
    if pts.iter().any(|p| ((*p - c).length() - r).abs() > 1e-7 * scale) {
        return None;
    }
    let ang = |p: V2| (p.y - c.y).atan2(p.x - c.x);
    let mut sweep = 0.0;
    for w in pts.windows(2) {
        let mut d = ang(w[1]) - ang(w[0]);
        if d > PI {
            d -= TAU;
        } else if d < -PI {
            d += TAU;
        }
        sweep += d;
    }
    Some(Seg2::Arc { c, r, a0: ang(pts[0]), sweep })
}

/// Splits pieces so none turns more than half a circle and closed ones get two halves
/// (faces then never wrap round their axis).
fn split(seg: Seg2, out: &mut Vec<Seg2>) {
    match seg {
        Seg2::Arc { c, r, a0, sweep } => {
            let n = ((sweep.abs() / PI) - 1e-9).ceil().max(1.0) as usize;
            for k in 0..n {
                out.push(Seg2::Arc { c, r, a0: a0 + sweep * k as f64 / n as f64, sweep: sweep / n as f64 });
            }
        }
        Seg2::Poly(p) if p.len() > 3 && (p[0] - *p.last().unwrap()).length() < 1e-12 => {
            let h = p.len() / 2;
            out.push(Seg2::Poly(p[..=h].to_vec()));
            out.push(Seg2::Poly(p[h..].to_vec()));
        }
        s => out.push(s),
    }
}

/// The exact pieces of a sketch loop. Straight segments become one line each; runs of curve
/// segments of one entity become an arc when they lie on a circle, else a polyline.
pub fn exact_loop(lp: &ProfileLoop) -> Option<ExactLoop> {
    let n = lp.pts.len();
    if n < 2 {
        return None;
    }
    // runs: [start, end) sample segments
    let mut runs: Vec<(usize, usize)> = vec![];
    let mut i = 0;
    while i < n {
        if lp.seg_rad[i].is_none() {
            runs.push((i, i + 1));
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < n && lp.seg_rad[j].is_some() && lp.seg_ent[j] == lp.seg_ent[i] {
            j += 1;
        }
        runs.push((i, j));
        i = j;
    }
    // a curve entity running over the loop's start: one run
    if runs.len() > 1 {
        let (f, l) = (runs[0], *runs.last().unwrap());
        if lp.seg_rad[f.0].is_some() && lp.seg_rad[l.0].is_some() && lp.seg_ent[f.0] == lp.seg_ent[l.0] {
            return None; // rare; the sampled builder handles it
        }
    }
    let mut segs = vec![];
    let mut first_seg = vec![];
    for (a, b) in runs {
        let pts: Vec<V2> = (a..=b).map(|k| lp.pts[k % n]).collect();
        let piece = if lp.seg_rad[a].is_none() {
            Seg2::Line(pts[0], pts[1])
        } else {
            fit_arc(&pts).unwrap_or(Seg2::Poly(pts))
        };
        let before = segs.len();
        split(piece, &mut segs);
        first_seg.extend(std::iter::repeat(a).take(segs.len() - before));
    }
    // drop zero-length pieces
    let keep: Vec<bool> = segs.iter().map(|s| (s.end() - s.start()).length() > 1e-12 || matches!(s, Seg2::Arc { .. })).collect();
    let segs2: Vec<Seg2> = segs.iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s.clone()).collect();
    let first2: Vec<usize> = first_seg.iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| *s).collect();
    if segs2.len() < 2 {
        return None;
    }
    // the pieces must chain
    for k in 0..segs2.len() {
        if (segs2[k].end() - segs2[(k + 1) % segs2.len()].start()).length() > 1e-7 * (1.0 + segs2[k].end().length()) {
            return None;
        }
    }
    Some(ExactLoop { segs: segs2, first_seg: first2, area: lp.area() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::builders::simple_loop;

    #[test]
    fn circle_samples_become_two_half_arcs() {
        let c = V2::new(3.0, -1.0);
        let n = 64;
        let pts: Vec<V2> = (0..n).map(|k| c + V2::new((TAU * k as f64 / n as f64).cos(), (TAU * k as f64 / n as f64).sin()) * 2.5).collect();
        let lp = ProfileLoop { pts: pts.clone(), seg_ent: vec![7; n], seg_rad: vec![Some((V2::X, V2::X)); n] };
        let e = exact_loop(&lp).unwrap();
        assert_eq!(e.segs.len(), 2);
        match &e.segs[0] {
            Seg2::Arc { c: cc, r, sweep, .. } => {
                assert!((*cc - c).length() < 1e-9 && (r - 2.5).abs() < 1e-9 && (sweep - PI).abs() < 1e-9);
            }
            s => panic!("{:?}", s),
        }
    }

    #[test]
    fn rectangle_is_four_lines() {
        let lp = simple_loop(vec![V2::new(0.0, 0.0), V2::new(4.0, 0.0), V2::new(4.0, 2.0), V2::new(0.0, 2.0)]);
        let e = exact_loop(&lp).unwrap();
        assert_eq!(e.segs.len(), 4);
        assert!(e.segs.iter().all(|s| matches!(s, Seg2::Line(..))));
        assert!((e.area - 8.0).abs() < 1e-12);
    }
}
