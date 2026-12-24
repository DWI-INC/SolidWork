//! Sewing and healing: a closed exact body from loose trimmed faces, as an exchange file or a
//! surface model gives them.
//!
//! Loose faces share nothing: every face brings its own edge curves, and the ends of curves that
//! belong together agree only within the sender's tolerance. `sew` makes one body of them:
//!
//! 1. End points closer than the tolerance become one vertex; edges shorter than it disappear.
//! 2. Edges of two faces with the same ends that run along each other become one edge. Where one
//!    face's edge is several on the other side, it is cut at their vertices first.
//! 3. Vertices and curves go onto the exact surfaces of their faces, so nothing of the sender's
//!    rounding is left where the surfaces decide the geometry.
//! 4. Seams go, and faces that reach more than half way round a periodic surface are cut into
//!    halves (the rest of the kernel relies on that).
//! 5. Faces are turned until neighbours agree, and the body until its volume is positive.
//!
//! What stays open or does not fit is an error naming the place.

use super::boolean::{interior_point, point_in, shoelace};
use super::geom::{unwrap_near, Curve, Surface, TessOptions};
use super::query;
use super::topo::{project_run, Body, TOL};
use crate::kernel::bvh::Bvh;
use crate::kernel::math::*;
use crate::kernel::spline::NurbsCurve;
use crate::kernel::ssi::{edge_curve, refine_all, EdgeGeom, Field};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::fmt;

/// An edge of a loose face, running along its loop from t0 to t1.
#[derive(Clone, Debug)]
pub struct LooseEdge {
    pub curve: Curve,
    pub t0: f64,
    pub t1: f64,
}

/// A trimmed face on its own. The loops run with the material on their left seen from outside;
/// a face without loops is the whole closed surface (sphere, torus).
#[derive(Clone, Debug)]
pub struct LooseFace {
    pub surface: Surface,
    /// the outward normal is the surface normal (true) or its opposite
    pub sense: bool,
    pub loops: Vec<Vec<LooseEdge>>,
    pub tag: u32,
}

/// What `sew` had to do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HealReport {
    /// the largest distance between end points that became one vertex
    pub gap: f64,
    /// edges shorter than the tolerance that were dropped
    pub dropped: usize,
    /// edges cut because the neighbour has a vertex on them
    pub cut: usize,
    /// edges whose curve was replaced by the exact intersection of their faces
    pub refitted: usize,
    /// faces whose orientation did not agree with their neighbours'
    pub turned: usize,
    /// the largest distance left between an edge and its faces' surfaces
    pub off_surface: f64,
    /// the volume enclosed
    pub volume: f64,
}

/// Why loose faces do not make a body.
#[derive(Clone, Debug, PartialEq)]
pub enum HealError {
    /// this many edges have no partner (one of them here): the shell has a gap
    Open(usize, V3),
    /// more than two faces share the edge here
    Crowded(V3),
    /// the edge here misses its faces or corners by this much
    Edge(V3, f64),
    /// a face's boundary here does not close or crosses itself
    Loop(V3),
    /// the faces cannot be oriented consistently
    Orientation,
    /// the sewn body is not a valid solid
    Invalid(String),
}

impl fmt::Display for HealError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let at = |p: &V3| format!("({:.3}, {:.3}, {:.3})", p.x, p.y, p.z);
        match self {
            HealError::Open(n, p) => write!(f, "{n} offene Kante(n), z. B. bei {}", at(p)),
            HealError::Crowded(p) => write!(f, "mehr als zwei Flächen an der Kante bei {}", at(p)),
            HealError::Edge(p, d) => write!(f, "die Kante bei {} liegt {:.4} mm neben ihren Flächen oder Ecken", at(p), d),
            HealError::Loop(p) => write!(f, "die Flächenbegrenzung bei {} ist nicht geschlossen", at(p)),
            HealError::Orientation => write!(f, "die Flächen lassen sich nicht einheitlich ausrichten"),
            HealError::Invalid(e) => write!(f, "kein gültiger Volumenkörper: {e}"),
        }
    }
}

#[derive(Clone, Debug)]
struct NetEdge {
    curve: Curve,
    t0: f64,
    t1: f64,
    v0: usize,
    v1: usize,
}

impl NetEdge {
    fn at(&self, s: f64) -> V3 {
        self.curve.eval(self.t0 + (self.t1 - self.t0) * s)
    }
    fn mid(&self) -> V3 {
        self.at(0.5)
    }
}

/// An edge used by a face, along it or against it.
type Use = (usize, bool);

#[derive(Clone, Debug)]
struct NetFace {
    surface: Surface,
    sense: bool,
    /// material on the left in the surface's (u, v)
    loops: Vec<Vec<Use>>,
    tag: u32,
    /// the middle of the face in u and v, once known: every point of a face that spans at most
    /// half a turn is in the turn nearest to it
    mid: [Option<f64>; 2],
}

/// How far past half a turn a face may reach before it is cut (the sender's rounding).
const SPAN_SLACK: f64 = 0.01;

/// The faces while they are being joined.
struct Net {
    pts: Vec<V3>,
    edges: Vec<NetEdge>,
    faces: Vec<NetFace>,
    tol: f64,
    report: HealReport,
}

/// Joins loose faces into one closed body; `tol` is the largest gap that is closed.
pub fn sew(faces: &[LooseFace], tol: f64) -> Result<(Body, HealReport), HealError> {
    let mut net = Net::gather(faces, tol);
    net.pair_edges()?;
    net.drop_seams();
    net.settle()?;
    net.halve(false)?;
    net.halve(true)?;
    net.orient()?;
    let mut body = net.build()?;
    net.report.volume = query::volume(&body);
    if net.report.volume < 0.0 {
        net.report.volume = -net.report.volume;
        for f in &mut net.faces {
            f.sense = !f.sense;
        }
        net.report.turned = net.faces.len() - net.report.turned.min(net.faces.len());
        body = net.build()?;
    }
    net.report.off_surface = query::edge_surface_gap(&body);
    Ok((body, net.report))
}

fn find(up: &mut [usize], mut i: usize) -> usize {
    while up[i] != i {
        up[i] = up[up[i]];
        i = up[i];
    }
    i
}

impl Net {
    fn gather(faces: &[LooseFace], tol: f64) -> Net {
        let mut net = Net { pts: vec![], edges: vec![], faces: vec![], tol, report: HealReport::default() };
        // every end point, then those within the tolerance of each other joined
        let ends: Vec<V3> = faces.iter().flat_map(|f| f.loops.iter().flatten()).flat_map(|e| [e.curve.eval(e.t0), e.curve.eval(e.t1)]).collect();
        let cell = |p: V3| ((p.x / tol).floor() as i64, (p.y / tol).floor() as i64, (p.z / tol).floor() as i64);
        let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
        let mut up: Vec<usize> = (0..ends.len()).collect();
        for (i, p) in ends.iter().enumerate() {
            let (x, y, z) = cell(*p);
            for k in 0..27 {
                for &j in grid.get(&(x + k % 3 - 1, y + k / 3 % 3 - 1, z + k / 9 - 1)).into_iter().flatten() {
                    if ends[j].distance(*p) <= tol {
                        let (a, b) = (find(&mut up, i), find(&mut up, j));
                        up[a.max(b)] = a.min(b);
                    }
                }
            }
            grid.entry((x, y, z)).or_default().push(i);
        }
        let mut id = vec![usize::MAX; ends.len()];
        let mut sum: Vec<(V3, f64)> = vec![];
        for i in 0..ends.len() {
            let r = find(&mut up, i);
            if id[r] == usize::MAX {
                id[r] = sum.len();
                sum.push((V3::ZERO, 0.0));
            }
            id[i] = id[r];
            sum[id[i]].0 += ends[i];
            sum[id[i]].1 += 1.0;
        }
        net.pts = sum.into_iter().map(|(p, n)| p / n).collect();
        let mut spread = vec![BBox::default(); net.pts.len()];
        ends.iter().zip(&id).for_each(|(p, &v)| spread[v].add(*p));
        net.report.gap = spread.iter().map(BBox::diagonal).fold(0.0, f64::max);
        let mut k = 0;
        for f in faces {
            let mut loops = vec![];
            for l in &f.loops {
                let mut uses: Vec<Use> = vec![];
                for e in l {
                    let (v0, v1) = (id[k], id[k + 1]);
                    k += 2;
                    let long = e.curve.length(e.t0, e.t1);
                    if v0 == v1 && long <= 4.0 * tol {
                        net.report.dropped += 1;
                        continue;
                    }
                    // splines run up their parameter
                    if matches!(e.curve, Curve::Nurbs(_)) && e.t1 < e.t0 {
                        net.edges.push(NetEdge { curve: e.curve.clone(), t0: e.t1, t1: e.t0, v0: v1, v1: v0 });
                        uses.push((net.edges.len() - 1, false));
                    } else {
                        net.edges.push(NetEdge { curve: e.curve.clone(), t0: e.t0, t1: e.t1, v0, v1 });
                        uses.push((net.edges.len() - 1, true));
                    }
                }
                // seen from outside the material is on the left; against the surface normal it
                // is on the right
                if !f.sense {
                    uses.reverse();
                    uses.iter_mut().for_each(|u| u.1 = !u.1);
                }
                if !uses.is_empty() {
                    loops.push(uses);
                }
            }
            net.faces.push(NetFace { surface: f.surface.clone(), sense: f.sense, loops, tag: f.tag, mid: [None; 2] });
        }
        net
    }

    /// The faces using each edge, once per use.
    fn uses(&self) -> Vec<Vec<usize>> {
        let mut out = vec![vec![]; self.edges.len()];
        for (fi, f) in self.faces.iter().enumerate() {
            f.loops.iter().flatten().for_each(|u| out[u.0].push(fi));
        }
        out
    }

    /// Whether edge b runs along edge a, and if so whether in the same direction.
    fn along(&self, a: usize, b: usize) -> Option<bool> {
        let (ea, eb) = (&self.edges[a], &self.edges[b]);
        if !((ea.v0 == eb.v0 && ea.v1 == eb.v1) || (ea.v0 == eb.v1 && ea.v1 == eb.v0)) {
            return None;
        }
        // twice the tolerance: the ends alone may already be one apart
        let near = |s: f64| ea.curve.closest(eb.at(s), ea.t0, ea.t1);
        let hits = [0.25, 0.5, 0.75].map(near);
        if hits.iter().any(|h| h.1 > 2.0 * self.tol) {
            return None;
        }
        Some((hits[2].0 - hits[0].0) * (ea.t1 - ea.t0) > 0.0)
    }

    /// Makes one edge of each pair that runs together. Edges left alone are cut at the vertices
    /// of other lone edges on them and tried again.
    fn pair_edges(&mut self) -> Result<(), HealError> {
        self.join_pairs();
        let lone: Vec<usize> = self.uses().iter().enumerate().filter(|(_, u)| u.len() == 1).map(|(e, _)| e).collect();
        if !lone.is_empty() {
            let mut verts: Vec<usize> = lone.iter().flat_map(|&e| [self.edges[e].v0, self.edges[e].v1]).collect();
            verts.sort_unstable();
            verts.dedup();
            let boxes: Vec<BBox> = lone.iter().map(|&e| self.edges[e].curve.bbox(self.edges[e].t0, self.edges[e].t1)).collect();
            let tree = Bvh::build(&boxes);
            let mut cuts: HashMap<usize, Vec<(f64, usize)>> = HashMap::new();
            for &v in &verts {
                let p = self.pts[v];
                let around = BBox { min: p - V3::splat(2.0 * self.tol), max: p + V3::splat(2.0 * self.tol) };
                tree.query_box(&around, |k| {
                    let e = lone[k as usize];
                    let ed = &self.edges[e];
                    if ed.v0 == v || ed.v1 == v {
                        return;
                    }
                    let (t, d) = ed.curve.closest(p, ed.t0, ed.t1);
                    if d <= self.tol {
                        cuts.entry(e).or_default().push((t, v));
                    }
                });
            }
            self.report.cut += cuts.len();
            self.cut_edges(cuts);
            self.join_pairs();
        }
        let uses = self.uses();
        if let Some(e) = uses.iter().position(|u| u.len() > 2) {
            return Err(HealError::Crowded(self.edges[e].mid()));
        }
        let open: Vec<usize> = (0..uses.len()).filter(|&e| uses[e].len() == 1).collect();
        match open.first() {
            Some(&e) => Err(HealError::Open(open.len(), self.edges[e].mid())),
            None => Ok(()),
        }
    }

    fn join_pairs(&mut self) {
        let uses = self.uses();
        let mut by_ends: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
        let mut becomes: Vec<Option<Use>> = vec![None; self.edges.len()];
        for e in (0..self.edges.len()).filter(|&e| uses[e].len() == 1) {
            let (a, b) = (self.edges[e].v0, self.edges[e].v1);
            let list = by_ends.entry((a.min(b), a.max(b))).or_default();
            match list.iter().enumerate().find_map(|(k, &o)| self.along(o, e).map(|same| (k, o, same))) {
                Some((k, o, same)) => {
                    becomes[e] = Some((o, same));
                    list.remove(k);
                }
                None => list.push(e),
            }
        }
        for u in self.faces.iter_mut().flat_map(|f| f.loops.iter_mut().flatten()) {
            if let Some((o, same)) = becomes[u.0] {
                *u = (o, u.1 == same);
            }
        }
    }

    /// Cuts edges at the given parameters (each with its vertex), in every loop that uses them.
    fn cut_edges(&mut self, cuts: HashMap<usize, Vec<(f64, usize)>>) {
        let mut parts: HashMap<usize, Vec<usize>> = HashMap::new();
        for (e, mut at) in cuts {
            let ed = self.edges[e].clone();
            let up = (ed.t1 - ed.t0).signum();
            at.sort_by(|a, b| (a.0 * up).total_cmp(&(b.0 * up)));
            at.dedup_by_key(|c| c.1);
            let mut ids = vec![];
            let (mut t, mut v) = (ed.t0, ed.v0);
            for (tc, vc) in at.into_iter().chain([(ed.t1, ed.v1)]) {
                self.edges.push(NetEdge { curve: ed.curve.clone(), t0: t, t1: tc, v0: v, v1: vc });
                ids.push(self.edges.len() - 1);
                (t, v) = (tc, vc);
            }
            parts.insert(e, ids);
        }
        for l in self.faces.iter_mut().flat_map(|f| f.loops.iter_mut()) {
            if l.iter().any(|u| parts.contains_key(&u.0)) {
                *l = l
                    .iter()
                    .flat_map(|&(e, fwd)| match parts.get(&e) {
                        None => vec![(e, fwd)],
                        Some(p) if fwd => p.iter().map(|&k| (k, true)).collect(),
                        Some(p) => p.iter().rev().map(|&k| (k, false)).collect(),
                    })
                    .collect();
            }
        }
    }

    /// Takes out edges a face uses twice (the seam of a periodic face, a slit): the loop falls
    /// into the two parts between them, two loops joined by a seam become one or two.
    fn drop_seams(&mut self) {
        for f in &mut self.faces {
            loop {
                let mut seen: HashMap<usize, (usize, usize)> = HashMap::new();
                let mut twice = None;
                for (l, uses) in f.loops.iter().enumerate() {
                    for (k, u) in uses.iter().enumerate() {
                        if let Some(first) = seen.insert(u.0, (l, k)) {
                            twice.get_or_insert((first, (l, k)));
                        }
                    }
                }
                let Some(((la, a), (lb, b))) = twice else { break };
                if la == lb {
                    let l = f.loops.remove(la);
                    let inner = l[a + 1..b].to_vec();
                    let outer: Vec<Use> = l[b + 1..].iter().chain(&l[..a]).copied().collect();
                    f.loops.extend([inner, outer].into_iter().filter(|l| !l.is_empty()));
                } else {
                    let second = f.loops.remove(lb);
                    let first = f.loops.remove(la);
                    let joined: Vec<Use> = first[..a].iter().chain(&second[b + 1..]).chain(&second[..b]).chain(&first[a + 1..]).copied().collect();
                    if !joined.is_empty() {
                        f.loops.push(joined);
                    }
                }
            }
        }
    }

    /// Puts vertices and curves onto the exact surfaces of their faces.
    fn settle(&mut self) -> Result<(), HealError> {
        let uses = self.uses();
        let fields: Vec<Field> = self.faces.iter().map(|f| Field::of(&f.surface)).collect();
        let mut at: Vec<Vec<usize>> = vec![vec![]; self.pts.len()];
        for (e, u) in uses.iter().enumerate() {
            for v in [self.edges[e].v0, self.edges[e].v1] {
                for &f in u {
                    if !at[v].contains(&f) {
                        at[v].push(f);
                    }
                }
            }
        }
        let reach = 2.0 * self.tol.max(self.report.gap);
        for (v, faces) in at.iter().enumerate() {
            if faces.is_empty() {
                continue;
            }
            let p = self.pts[v];
            // a pole or a tip near by is meant
            let tip = faces.iter().flat_map(|&f| tips(&self.faces[f].surface)).find(|q| q.distance(p) <= reach);
            if let Some(q) = tip.filter(|q| faces.iter().all(|&f| fields[f].value(*q).abs() <= reach)) {
                self.pts[v] = q;
                continue;
            }
            if let Some(q) = corner(&faces.iter().map(|&f| &fields[f]).collect::<Vec<_>>(), p) {
                if q.distance(p) <= reach {
                    self.pts[v] = q;
                }
            }
        }
        for (e, u) in uses.iter().enumerate() {
            if let &[f, g] = u.as_slice() {
                let new = self.fit_edge(e, [&self.faces[f].surface, &self.faces[g].surface], [&fields[f], &fields[g]])?;
                let old = &mut self.edges[e];
                if new.0 != old.curve && !matches!(new.0, Curve::Line { .. }) {
                    self.report.refitted += 1;
                }
                (old.curve, old.t0, old.t1) = new;
            }
        }
        Ok(())
    }

    /// The curve of an edge between its settled vertices: a line through them, the curve as it
    /// is when it already lies on both surfaces, else their exact intersection along it. A curve
    /// the surfaces do not determine (tangent faces) stays when it is within the tolerance.
    fn fit_edge(&self, e: usize, s: [&Surface; 2], f: [&Field; 2]) -> Result<(Curve, f64, f64), HealError> {
        let ed = &self.edges[e];
        let (a, z) = (self.pts[ed.v0], self.pts[ed.v1]);
        let off = |p: V3| f[0].value(p).abs().max(f[1].value(p).abs());
        let limit = 2.0 * self.tol.max(self.report.gap);
        if let Curve::Line { .. } = ed.curve {
            let l = a.distance(z);
            let miss = [0.25, 0.5, 0.75].iter().map(|k| off(a.lerp(z, *k))).fold(0.0, f64::max);
            if l <= TOL || miss > limit {
                return Err(HealError::Edge(ed.mid(), miss));
            }
            return Ok((Curve::Line { p: a, d: (z - a) / l }, 0.0, l));
        }
        let closed = ed.v0 == ed.v1;
        let fine = 1e-9 * (1.0 + a.length().max(z.length()));
        let ends = ed.at(0.0).distance(a).max(ed.at(1.0).distance(z));
        let gap = (0..=8).map(|k| off(ed.at(k as f64 / 8.0))).fold(0.0, f64::max);
        if gap > limit {
            return Err(HealError::Edge(ed.mid(), gap));
        }
        if gap <= fine && ends <= fine {
            return Ok((ed.curve.clone(), ed.t0, ed.t1));
        }
        let ts = ed.curve.samples(ed.t0, ed.t1, &TessOptions::default());
        let mut pts: Vec<V3> = ts.iter().map(|&t| ed.curve.eval(t)).map(|p| refine_all(&f, p, 0.1 * fine).filter(|q| q.distance(p) <= limit).unwrap_or(p)).collect();
        let n = pts.len();
        (pts[0], pts[n - 1]) = (a, z);
        if let Some(g) = edge_curve(s[0], s[1], &pts, closed, 100.0 * fine) {
            let (curve, t0, t1) = match g {
                EdgeGeom::Line { a, b } => (Curve::Line { p: a, d: safe_norm(b - a, V3::X) }, 0.0, a.distance(b)),
                EdgeGeom::Circle { c, x, y, r, t0, t1 } => (Curve::Circle { c, x, y, r }, t0, t1),
                EdgeGeom::Ellipse { c, x, y, a, b, t0, t1 } => (Curve::Ellipse { c, x, y, a, b }, t0, t1),
                EdgeGeom::Spline { curve, .. } => {
                    let (t0, t1) = curve.domain();
                    (Curve::Nurbs(curve), t0, t1)
                }
            };
            if curve.eval(t0).distance(a).max(curve.eval(t1).distance(z)) <= 0.5 * TOL * (1.0 + a.length().min(z.length())) {
                return Ok((curve, t0, t1));
            }
        }
        // where the faces are tangent or on one surface they do not determine the edge: a curve
        // through the points put onto them
        let on = 1e-6 * (1.0 + a.length().max(z.length()));
        for new in [arc_through(&pts, closed), spline_through(&pts, closed)].into_iter().flatten() {
            let (c, t0, t1) = &new;
            let ends = c.eval(*t0).distance(a).max(c.eval(*t1).distance(z));
            if ends <= 0.1 * TOL && (0..=16).all(|k| off(c.eval(t0 + (t1 - t0) * k as f64 / 16.0)) <= on) {
                return Ok(new);
            }
        }
        // the sender's curve, its ends moved to the vertices along it
        let (t0, t1) = match closed {
            true => (ed.t0, ed.t1),
            false => (self.end_param(ed, a, ed.t0), self.end_param(ed, z, ed.t1)),
        };
        let left = ed.curve.eval(t0).distance(a).max(ed.curve.eval(t1).distance(z));
        if left > 0.5 * TOL * (1.0 + a.length().min(z.length())) || (t1 - t0) * (ed.t1 - ed.t0) <= 0.0 {
            return Err(HealError::Edge(ed.mid(), left));
        }
        Ok((ed.curve.clone(), t0, t1))
    }

    /// The parameter of the curve point nearest p around the end t (which it may pass a little).
    fn end_param(&self, ed: &NetEdge, p: V3, t: f64) -> f64 {
        let speed = ed.curve.deriv(t).length().max(1e-12);
        let pad = 4.0 * self.tol.max(self.report.gap) / speed;
        let (mut lo, mut hi) = (t - pad, t + pad);
        if let Curve::Nurbs(n) = &ed.curve {
            let (a, b) = n.domain();
            (lo, hi) = (lo.max(a), hi.min(b));
        }
        ed.curve.closest(p, lo, hi).0
    }

    /// A loop's points in (u, v) along its uses, continuous over the turns of the surface: per
    /// use the edge parameters and the points.
    fn trace(&self, s: &Surface, l: &[Use], near: V2) -> Vec<(Vec<f64>, Vec<V2>)> {
        let opt = TessOptions::default();
        let mut near = near;
        l.iter()
            .map(|&(e, fwd)| {
                let ed = &self.edges[e];
                let mut ts = ed.curve.samples(ed.t0, ed.t1, &opt);
                if ts.len() < 9 {
                    ts = (0..=8).map(|k| ed.t0 + (ed.t1 - ed.t0) * k as f64 / 8.0).collect();
                }
                if !fwd {
                    ts.reverse();
                }
                let pts: Vec<V3> = ts.iter().map(|&t| ed.curve.eval(t)).collect();
                let uv = project_run(s, &pts, near);
                near = *uv.last().unwrap();
                (ts, uv)
            })
            .collect()
    }

    /// Cuts every face that reaches more than half way round its surface (in v when `across`,
    /// else in u) along two opposite iso-lines.
    fn halve(&mut self, across: bool) -> Result<(), HealError> {
        // where to cut each face, and the cuts in its edges
        let mut plans: Vec<Option<(f64, bool)>> = vec![None; self.faces.len()];
        let mut cuts: HashMap<usize, Vec<(f64, usize)>> = HashMap::new();
        for fi in 0..self.faces.len() {
            let s = self.faces[fi].surface.clone();
            if !(if across { s.periodic_v() } else { s.periodic_u() }) {
                continue;
            }
            let runs: Vec<Vec<(Vec<f64>, Vec<V2>)>> = self.faces[fi].loops.iter().map(|l| self.trace(&s, l, V2::ZERO)).collect();
            let a_of = |q: V2| if across { q.y } else { q.x };
            let wraps = |r: &[(Vec<f64>, Vec<V2>)]| (a_of(*r.last().unwrap().1.last().unwrap()) - a_of(r[0].1[0])).abs() > 1.5 * PI;
            let span = |r: &[(Vec<f64>, Vec<V2>)]| {
                let (lo, hi) = r.iter().flat_map(|x| &x.1).map(|q| a_of(*q)).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| (l.min(x), h.max(x)));
                hi - lo
            };
            // nothing but holes in a closed surface (through a pole a loop's side is not certain)
            let whole = !across
                && matches!(s, Surface::Sphere { .. } | Surface::Torus { .. })
                && self.faces[fi].loops.iter().zip(&runs).all(|(l, r)| {
                    !wraps(r) && !self.meets_tip(&s, l) && signed(&r.iter().flat_map(|x| x.1.iter().copied()).collect::<Vec<_>>()) < 0.0
                });
            if !whole && !runs.iter().any(|r| wraps(r) || span(r) > PI + SPAN_SLACK) {
                continue;
            }
            // away from every vertex: the middle of the widest gap (cuts come in opposite pairs)
            let mut taken: Vec<f64> = runs.iter().flatten().flat_map(|x| [a_of(x.1[0]), a_of(*x.1.last().unwrap())]).map(|a| a.rem_euclid(PI)).collect();
            taken.sort_by(f64::total_cmp);
            let base = (0..taken.len())
                .map(|i| (taken[i], if i + 1 < taken.len() { taken[i + 1] - taken[i] } else { taken[0] + PI - taken[i] }))
                .max_by(|x, y| x.1.total_cmp(&y.1))
                .map_or(0.0, |(a, w)| a + 0.5 * w);
            plans[fi] = Some((base, whole));
            for (l, r) in self.faces[fi].loops.clone().iter().zip(&runs) {
                for (&(e, _), (ts, uv)) in l.iter().zip(r) {
                    for k in 0..ts.len() - 1 {
                        let (a0, a1) = (a_of(uv[k]), a_of(uv[k + 1]));
                        let cell = |a: f64| ((a - base) / PI).floor();
                        if cell(a0) == cell(a1) {
                            continue;
                        }
                        let line = base + PI * cell(a0).max(cell(a1));
                        let side = |a: f64| a >= line;
                        let (mut lo, mut hi) = (ts[k], ts[k + 1]);
                        for _ in 0..60 {
                            let m = 0.5 * (lo + hi);
                            let q = s.project(self.edges[e].curve.eval(m));
                            let a = unwrap_near(a_of(q.uv), line);
                            if side(a) == side(a0) {
                                lo = m;
                            } else {
                                hi = m;
                            }
                        }
                        let t = 0.5 * (lo + hi);
                        let p = self.edges[e].curve.eval(t);
                        // the neighbour may cut the edge at the same place
                        let list = cuts.entry(e).or_default();
                        if !list.iter().any(|c| self.pts[c.1].distance(p) <= 10.0 * TOL * (1.0 + p.length())) {
                            self.pts.push(p);
                            list.push((t, self.pts.len() - 1));
                        }
                    }
                }
            }
        }
        self.cut_edges(cuts);
        let faces = std::mem::take(&mut self.faces);
        for (f, plan) in faces.into_iter().zip(plans) {
            match plan {
                Some((base, whole)) => {
                    let halves = match self.halves(&f, base, whole, across) {
                        Ok(h) => h,
                        // the file may have the material on the wrong side
                        Err(e) => {
                            let mut g = f.clone();
                            g.loops.iter_mut().for_each(turn_round);
                            self.report.turned += 1;
                            self.halves(&g, base, whole, across).map_err(|_| e)?
                        }
                    };
                    self.faces.extend(halves);
                }
                None => self.faces.push(f),
            }
        }
        Ok(())
    }

    /// The halves of a face whose edges are already cut at the iso-lines `base` and `base` + π.
    ///
    /// In coordinates (a, b), a across the cut and b along it (material on the left, as in
    /// (u, v)), each boundary run inside one half ends on an iso-line. Between a run leaving a
    /// half to the right and the next one above it entering again the iso-line lies in the face:
    /// that stretch bounds the half on the left upwards and the one on the right downwards.
    fn halves(&mut self, f: &NetFace, base: f64, whole: bool, across: bool) -> Result<Vec<NetFace>, HealError> {
        let s = &f.surface;
        let ab = |q: V2| if across { V2::new(q.y, -q.x) } else { q };
        // directed pieces of each half's boundary
        let mut pieces: [Vec<Use>; 2] = [vec![], vec![]];
        // runs that close inside a half
        let mut inside: [Vec<Vec<Use>>; 2] = [vec![], vec![]];
        // per line: where the boundary crosses it (b, vertex, towards larger a)
        let mut crossings: [Vec<(f64, usize, bool)>; 2] = [vec![], vec![]];
        let end = |net: &Net, u: Use| if u.1 { net.edges[u.0].v1 } else { net.edges[u.0].v0 };
        for l in &f.loops {
            let run = self.trace(s, l, V2::ZERO);
            let cell: Vec<i64> = run.iter().map(|r| ((ab(r.1[r.1.len() / 2]).x - base) / PI).floor() as i64).collect();
            let n = l.len();
            let half = |k: usize| cell[k].rem_euclid(2) as usize;
            if (0..n).all(|k| cell[k] == cell[0]) && ab(*run[n - 1].1.last().unwrap()).distance(ab(run[0].1[0])) < 1.0 {
                inside[half(0)].push(l.clone());
                continue;
            }
            for k in 0..n {
                pieces[half(k)].push(l[k]);
                let v = end(self, l[k]);
                // through a pole the boundary changes sides without crossing a line
                if half((k + 1) % n) == half(k) || tips(s).iter().any(|q| q.distance(self.pts[v]) <= TOL) {
                    continue;
                }
                let last = *run[k].1.last().unwrap();
                let q = ab(last);
                let line = ((q.x - base) / PI).round() as i64;
                // all along a line in one turn
                let b = match (across, s.periodic_v()) {
                    (true, _) => -unwrap_near(last.x, f.mid[0].unwrap_or(0.0)),
                    (false, true) => last.y.rem_euclid(TAU),
                    _ => last.y,
                };
                crossings[line.rem_euclid(2) as usize].push((b, v, cell[k] < line));
            }
        }
        // the stretches of the iso-lines inside the face
        for line in 0..2 {
            let a = base + PI * line as f64;
            let c = &mut crossings[line];
            c.sort_by(|x, y| x.0.total_cmp(&y.0));
            let around = !across && s.periodic_v();
            let bad = |net: &Net, v: usize| Err(HealError::Loop(net.pts[v]));
            let mut stretches: Vec<(End, End)> = vec![];
            if c.is_empty() {
                if whole {
                    stretches.push((End::Limit, End::Limit));
                }
            } else {
                let c = std::mem::take(c);
                let n = c.len();
                for k in 0..n {
                    let (b, v, up) = c[k];
                    let after = if k + 1 < n { Some(c[k + 1]) } else { around.then(|| (c[0].0 + TAU, c[0].1, c[0].2)) };
                    match (up, after) {
                        (true, Some((bn, vn, false))) => stretches.push((End::At(b, v), End::At(bn, vn))),
                        (true, None) => stretches.push((End::At(b, v), End::Limit)),
                        (true, Some(_)) => return bad(self, v),
                        (false, Some((_, vn, false))) => return bad(self, vn),
                        (false, _) => {}
                    }
                    if k == 0 && !up && !around {
                        stretches.push((End::Limit, End::At(b, v)));
                    }
                }
            }
            for (from, to) in stretches {
                let Some(e) = self.iso_edge(s, a, from, to, across) else {
                    return Err(HealError::Loop(match (from, to) {
                        (End::At(_, v), _) | (_, End::At(_, v)) => self.pts[v],
                        _ => s.eval(0.0, 0.0),
                    }));
                };
                // the half to the left of line 1 is 0, of line 0 it is 1
                let left = 1 - line;
                pieces[left].push((e, true));
                pieces[line].push((e, false));
            }
        }
        // follow the pieces round in each half
        let mut out = vec![];
        for half in 0..2 {
            let mut left = std::mem::take(&mut pieces[half]);
            let mut loops = std::mem::take(&mut inside[half]);
            while let Some(first) = left.pop() {
                let start = end(self, (first.0, !first.1));
                let mut l = vec![first];
                loop {
                    let v = end(self, *l.last().unwrap());
                    if v == start {
                        break;
                    }
                    let Some(k) = left.iter().position(|u| end(self, (u.0, !u.1)) == v) else { return Err(HealError::Loop(self.pts[v])) };
                    l.push(left.remove(k));
                }
                loops.push(l);
            }
            let mut f = f.clone();
            f.mid[across as usize] = Some(base + PI * (half as f64 + 0.5));
            out.extend(self.group(&f, loops)?);
        }
        Ok(out)
    }

    /// The edge along an iso-line at a between two places (b and vertex, or as far as the
    /// surface goes: a pole, a cone's tip, all the way round).
    fn iso_edge(&mut self, s: &Surface, a: f64, from: End, to: End, across: bool) -> Option<usize> {
        let (curve, sign) = if across {
            // v = a on a torus: the circle about its axis, b running against u
            let Surface::Torus { o, x, y, z, major, minor } = s else { return None };
            (Curve::Circle { c: *o + *z * (minor * a.sin()), x: *x, y: *y, r: major + minor * a.cos() }, -1.0)
        } else {
            let ring = |x: &V3, y: &V3| *x * a.cos() + *y * a.sin();
            match s {
                Surface::Cylinder { x, y, z, o, r } => (Curve::Line { p: *o + ring(x, y) * *r, d: *z }, 1.0),
                Surface::Cone { o, x, y, z, r0, k } => {
                    let d = ring(x, y) * *k + *z;
                    (Curve::Line { p: *o + ring(x, y) * *r0, d: d.normalize() }, d.length())
                }
                Surface::Sphere { o, x, y, z, r } => (Curve::Circle { c: *o, x: ring(x, y), y: *z, r: *r }, 1.0),
                Surface::Torus { o, x, y, z, major, minor } => (Curve::Circle { c: *o + ring(x, y) * *major, x: ring(x, y), y: *z, r: *minor }, 1.0),
                _ => return None,
            }
        };
        let round = matches!(s, Surface::Torus { .. });
        let limit = |low: bool| match s {
            Surface::Sphere { .. } => Some(if low { -FRAC_PI_2 } else { FRAC_PI_2 }),
            Surface::Cone { r0, k, .. } if (*k > 0.0) == low && *k != 0.0 => Some(-r0 / k),
            _ => None,
        };
        let place = |net: &mut Net, at: End, low: bool| -> Option<(f64, usize)> {
            match at {
                End::At(b, v) => Some((b, v)),
                End::Limit if round && across => None,
                End::Limit if round => {
                    if low {
                        net.pts.push(curve.eval(0.0));
                        Some((0.0, net.pts.len() - 1))
                    } else {
                        Some((TAU, net.pts.len() - 1))
                    }
                }
                End::Limit => {
                    let b = limit(low)?;
                    let p = curve.eval(b * sign);
                    // both cuts meet in the pole: one vertex
                    let v = net.pts.iter().rposition(|q| q.distance(p) <= TOL).unwrap_or_else(|| {
                        net.pts.push(p);
                        net.pts.len() - 1
                    });
                    Some((b, v))
                }
            }
        };
        let (b0, v0) = place(self, from, true)?;
        let (b1, v1) = place(self, to, false)?;
        let (mut curve, mut t0, mut t1) = (curve, b0 * sign, b1 * sign);
        // the corners may lie as far off the surface as the edges they cut
        let (a, z) = (self.pts[v0], self.pts[v1]);
        if v0 != v1 && curve.eval(t0).distance(a).max(curve.eval(t1).distance(z)) > 0.1 * TOL {
            let on = |k: usize| curve.eval(t0 + (t1 - t0) * k as f64 / 4.0);
            (curve, t0, t1) = match curve {
                Curve::Line { .. } => (Curve::Line { p: a, d: safe_norm(z - a, V3::Z) }, 0.0, a.distance(z)),
                _ => arc_through(&[a, on(1), on(2), on(3), z], false)?,
            };
        }
        self.edges.push(NetEdge { curve, t0, t1, v0, v1 });
        Some(self.edges.len() - 1)
    }

    /// The faces a set of loops on one surface bounds: each loop with the material inside, with
    /// the holes that lie in it.
    fn group(&self, f: &NetFace, loops: Vec<Vec<Use>>) -> Result<Vec<NetFace>, HealError> {
        let face = |loops: Vec<Vec<Use>>| NetFace { loops, ..f.clone() };
        // rings round a tube bound one face together (it is cut across next)
        let ring = |l: &Vec<Use>| {
            let r = self.trace(&f.surface, l, V2::ZERO);
            f.surface.periodic_v() && (r[r.len() - 1].1.last().unwrap().y - r[0].1[0].y).abs() > 1.5 * PI
        };
        if loops.len() <= 1 || loops.iter().any(ring) {
            return Ok(if loops.is_empty() { vec![] } else { vec![face(loops)] });
        }
        let polys: Vec<Vec<V2>> = loops.iter().map(|l| self.polygon(&f.surface, l, self.middle(f, &loops[0]))).collect();
        let areas: Vec<f64> = polys.iter().map(|p| signed(p)).collect();
        let outer: Vec<usize> = (0..loops.len()).filter(|&i| areas[i] > 0.0).collect();
        let mut held: Vec<Vec<usize>> = vec![vec![]; loops.len()];
        for h in (0..loops.len()).filter(|&i| areas[i] <= 0.0) {
            let holds = |o: usize| point_in(polys[h][0], &polys[o]);
            match outer.iter().copied().filter(|&o| holds(o)).min_by(|&a, &b| areas[a].total_cmp(&areas[b])) {
                Some(o) => held[o].push(h),
                None => return Err(HealError::Loop(self.edges[loops[h][0].0].mid())),
            }
        }
        Ok(outer.iter().map(|&o| face(std::iter::once(o).chain(held[o].iter().copied()).map(|i| loops[i].clone()).collect())).collect())
    }

    /// A loop in (u, v) with every edge in the turn nearest `mid`, as the body will have it.
    fn polygon(&self, s: &Surface, l: &[Use], mid: V2) -> Vec<V2> {
        l.iter().flat_map(|u| self.trace(s, std::slice::from_ref(u), self.start(s, *u, mid)).remove(0).1).collect()
    }

    /// Where the trace of an edge begins: its first point, or `mid` when that is a pole.
    fn start(&self, s: &Surface, u: Use, mid: V2) -> V2 {
        let e = &self.edges[u.0];
        let p = s.project(e.at(if u.1 { 0.0 } else { 1.0 }));
        if p.u_free {
            return mid;
        }
        V2::new(if s.periodic_u() { unwrap_near(p.uv.x, mid.x) } else { p.uv.x }, if s.periodic_v() { unwrap_near(p.uv.y, mid.y) } else { p.uv.y })
    }

    fn meets_tip(&self, s: &Surface, l: &[Use]) -> bool {
        let t = tips(s);
        !t.is_empty() && l.iter().any(|u| [self.edges[u.0].v0, self.edges[u.0].v1].iter().any(|&v| t.iter().any(|q| q.distance(self.pts[v]) <= TOL)))
    }

    /// The middle of a face in (u, v), from what the cuts gave and its outer loop.
    fn middle(&self, f: &NetFace, outer: &[Use]) -> V2 {
        let near = V2::new(f.mid[0].unwrap_or(0.0), f.mid[1].unwrap_or(0.0));
        let (lo, hi) = self
            .trace(&f.surface, outer, near)
            .iter()
            .flat_map(|r| &r.1)
            .fold((V2::splat(f64::INFINITY), V2::splat(f64::NEG_INFINITY)), |(lo, hi), q| (lo.min(*q), hi.max(*q)));
        let c = (lo + hi) * 0.5;
        let c = V2::new(f.mid[0].unwrap_or(c.x), f.mid[1].unwrap_or(c.y));
        // a half turn through a pole is as wide on either side: the material is on the left
        if f.mid[0].is_none() && self.meets_tip(&f.surface, outer) && signed(&self.polygon(&f.surface, outer, c)) < 0.0 {
            let d = c + V2::X * PI;
            if signed(&self.polygon(&f.surface, outer, d)) > 0.0 {
                return d;
            }
        }
        c
    }

    /// Turns faces until every edge is used once in each direction, as few as possible.
    fn orient(&mut self) -> Result<(), HealError> {
        // loops as the file has them wrong: a face whose outer loop has its material outside
        for i in 0..self.faces.len() {
            let f = &self.faces[i];
            if f.loops.is_empty() {
                return Err(HealError::Invalid("eine Fläche ohne Begrenzung".into()));
            }
            let mids: Vec<V2> = f.loops.iter().map(|l| self.middle(f, l)).collect();
            let areas: Vec<f64> = f.loops.iter().zip(&mids).map(|(l, m)| signed(&self.polygon(&f.surface, l, *m))).collect();
            let big = (0..areas.len()).max_by(|&a, &b| areas[a].abs().total_cmp(&areas[b].abs())).unwrap_or(0);
            let f = &mut self.faces[i];
            f.mid = [Some(mids[big].x), Some(mids[big].y)];
            f.loops.swap(0, big);
            if areas[big] < 0.0 {
                f.loops.iter_mut().for_each(turn_round);
            }
        }
        let mut sides: Vec<Vec<(usize, bool)>> = vec![vec![]; self.edges.len()];
        for (fi, f) in self.faces.iter().enumerate() {
            for u in f.loops.iter().flatten() {
                sides[u.0].push((fi, u.1 == f.sense));
            }
        }
        let mut near: Vec<Vec<(usize, bool)>> = vec![vec![]; self.faces.len()];
        for s in sides.iter().filter(|s| !s.is_empty()) {
            let &[(f, a), (g, b)] = s.as_slice() else { return Err(HealError::Invalid("eine Kante ohne zweite Fläche".into())) };
            near[f].push((g, a == b));
            near[g].push((f, a == b));
        }
        let mut turn: Vec<Option<bool>> = vec![None; self.faces.len()];
        for start in 0..self.faces.len() {
            if turn[start].is_some() {
                continue;
            }
            turn[start] = Some(false);
            let mut shell = vec![start];
            let mut k = 0;
            while k < shell.len() {
                let f = shell[k];
                k += 1;
                for &(g, clash) in &near[f] {
                    let want = turn[f].unwrap() != clash;
                    match turn[g] {
                        None => {
                            turn[g] = Some(want);
                            shell.push(g);
                        }
                        Some(t) if t != want => return Err(HealError::Orientation),
                        _ => {}
                    }
                }
            }
            let turned = shell.iter().filter(|&&f| turn[f] == Some(true)).count();
            let other = turned * 2 > shell.len();
            for &f in &shell {
                if turn[f] == Some(!other) {
                    self.faces[f].sense = !self.faces[f].sense;
                    self.report.turned += 1;
                }
            }
        }
        Ok(())
    }

    fn build(&self) -> Result<Body, HealError> {
        let mut b = Body::default();
        let mut vid: HashMap<usize, usize> = HashMap::new();
        let mut eid: HashMap<usize, usize> = HashMap::new();
        for f in &self.faces {
            let mut loops = vec![];
            for l in &f.loops {
                let mut uses = vec![];
                for &(e, fwd) in l {
                    let id = *eid.entry(e).or_insert_with(|| {
                        let ed = &self.edges[e];
                        let [v0, v1] = [ed.v0, ed.v1].map(|v| *vid.entry(v).or_insert_with(|| b.add_vertex(self.pts[v])));
                        b.add_edge(ed.curve.clone(), ed.t0, ed.t1, v0, v1)
                    });
                    uses.push((id, fwd));
                }
                loops.push(uses);
            }
            let mid = V2::new(f.mid[0].unwrap_or(0.0), f.mid[1].unwrap_or(0.0));
            let polys: Vec<Vec<V2>> = f.loops.iter().map(|l| self.polygon(&f.surface, l, mid)).collect();
            let q = interior_point(&polys[0], &polys[1..]).ok_or_else(|| HealError::Loop(self.edges[f.loops[0][0].0].mid()))?;
            let n = f.surface.normal(q.x, q.y);
            b.add_face(f.surface.clone(), f.surface.eval(q.x, q.y), if f.sense { n } else { -n }, f.tag, loops);
        }
        b.validate().map_err(HealError::Invalid)?;
        Ok(b)
    }
}

/// An end of a stretch on an iso-line: at a crossing (b, vertex) or as far as the surface goes.
#[derive(Clone, Copy, Debug)]
enum End {
    At(f64, usize),
    Limit,
}

/// The circle through points along an arc: its ends (or start and thirds of a closed one) and
/// its middle.
fn arc_through(p: &[V3], closed: bool) -> Option<(Curve, f64, f64)> {
    let n = p.len();
    if n < 4 {
        return None;
    }
    let (a, m, z) = if closed { (p[0], p[n / 3], p[2 * n / 3]) } else { (p[0], p[n / 2], p[n - 1]) };
    let (u, w) = (m - a, z - a);
    let nn = u.cross(w);
    if nn.length() <= 1e-9 * u.length() * w.length() {
        return None;
    }
    let c = a + (w.cross(nn) * -u.length_squared() + u.cross(nn) * w.length_squared()) * -0.5 / nn.length_squared();
    let r = c.distance(a);
    let x = (a - c) / r;
    let y = nn.normalize().cross(x);
    let end = if closed { TAU } else { (z - c).dot(y).atan2((z - c).dot(x)).rem_euclid(TAU) };
    Some((Curve::Circle { c, x, y, r }, 0.0, end))
}

fn spline_through(p: &[V3], closed: bool) -> Option<(Curve, f64, f64)> {
    if closed || p.len() < 4 {
        return None;
    }
    let c = NurbsCurve::interpolate(p, 3)?;
    let (t0, t1) = c.domain();
    Some((Curve::Nurbs(c), t0, t1))
}

/// The other way round.
fn turn_round(l: &mut Vec<Use>) {
    l.reverse();
    l.iter_mut().for_each(|u| u.1 = !u.1);
}

/// The points where a surface's u is undetermined: a sphere's poles, a cone's tip.
fn tips(s: &Surface) -> Vec<V3> {
    match s {
        Surface::Sphere { o, z, r, .. } => vec![*o + *z * *r, *o - *z * *r],
        Surface::Cone { o, z, r0, k, .. } if *k != 0.0 => vec![*o - *z * (r0 / k)],
        _ => vec![],
    }
}

/// The signed area of a closed run of points.
fn signed(p: &[V2]) -> f64 {
    shoelace(p)
}

/// The point near p on the faces' surfaces: on the three most independent of them, or on as many
/// as there are.
fn corner(f: &[&Field], p: V3) -> Option<V3> {
    let fine = 1e-13 * (1.0 + p.length());
    let n: Vec<V3> = f.iter().map(|f| f.eval(p).1).collect();
    let mut best: Option<(f64, [usize; 3])> = None;
    let mut pair: Option<(f64, [usize; 2])> = None;
    for i in 0..n.len() {
        for j in i + 1..n.len() {
            let c = n[i].cross(n[j]);
            if pair.is_none_or(|b| c.length() > b.0) {
                pair = Some((c.length(), [i, j]));
            }
            for k in j + 1..n.len() {
                let d = c.dot(n[k]).abs();
                if best.is_none_or(|b| d > b.0) {
                    best = Some((d, [i, j, k]));
                }
            }
        }
    }
    match (best, pair) {
        (Some((d, [i, j, k])), _) if d > 1e-3 => refine_all(&[f[i], f[j], f[k]], p, fine),
        (_, Some((d, [i, j]))) if d > 1e-3 => refine_all(&[f[i], f[j]], p, fine),
        _ => refine_all(&f[..1], p, fine),
    }
}

#[cfg(test)]
mod tests {
    use super::super::boolean::{boolean, BoolOp};
    use super::super::primitives as prim;
    use super::*;
    use crate::kernel::builders::TagAllocator;
    use crate::kernel::spline::NurbsSurface;

    /// The faces of a body taken apart, each point moved by up to `noise`.
    fn apart(b: &Body, noise: f64) -> Vec<LooseFace> {
        let mut k = 0u32;
        let mut shake = move || {
            k = k.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (k >> 8) as f64 / (1u32 << 24) as f64 * 2.0 * noise - noise
        };
        b.faces
            .iter()
            .map(|f| LooseFace {
                surface: f.surface.clone(),
                sense: f.sense,
                tag: f.tag,
                loops: f
                    .loops
                    .iter()
                    .map(|&l| {
                        b.loops[l]
                            .coedges
                            .iter()
                            .map(|&c| {
                                let ce = &b.coedges[c];
                                let e = &b.edges[ce.edge];
                                let (t0, t1) = if ce.fwd { (e.t0, e.t1) } else { (e.t1, e.t0) };
                                let off = V3::new(shake(), shake(), shake());
                                LooseEdge { curve: e.curve.mapped(&|p| p + off, &|v| v), t0, t1 }
                            })
                            .collect()
                    })
                    .collect(),
            })
            .collect()
    }

    fn close(b: &Body, vol: f64) {
        b.validate().unwrap();
        let v = query::volume(b);
        assert!((v - vol).abs() <= 1e-6 * vol, "{v} vs {vol}");
    }

    fn plane(n: V3, o: V3) -> Surface {
        let x = n.any_orthonormal_vector();
        Surface::Plane { o, x, y: n.cross(x) }
    }

    fn circle(z: f64, r: f64, up: bool) -> LooseEdge {
        let c = Curve::Circle { c: V3::Z * z, x: V3::X, y: V3::Y, r };
        if up { LooseEdge { curve: c, t0: 0.0, t1: TAU } } else { LooseEdge { curve: c, t0: TAU, t1: 0.0 } }
    }

    #[test]
    fn bodies_taken_apart_come_back_together() {
        let t = &mut TagAllocator::default();
        let plate = prim::rounded_plate(&Frame::WORLD, 60.0, 40.0, 8.0, 10.0, t, 1).unwrap();
        let bore = prim::cylinder(&Frame { origin: V3::new(5.0, 3.0, -1.0), ..Frame::WORLD }, 6.0, 12.0, t, 2).unwrap();
        let bored = boolean(&plate, &bore, BoolOp::Subtract).unwrap();
        for b in [plate, bored, prim::cone(&Frame::WORLD, 9.0, 4.0, 12.0, t, 1).unwrap(), prim::torus(&Frame::WORLD, 20.0, 5.0, t, 1).unwrap()] {
            let vol = query::volume(&b);
            for noise in [0.0, 2e-4] {
                let (h, r) = sew(&apart(&b, noise), 1e-3).unwrap();
                close(&h, vol);
                assert_eq!(h.faces.len(), b.faces.len());
                assert!(r.off_surface < 1e-6 && r.gap <= 1e-3, "{r:?}");
            }
        }
    }

    /// A cone's side as a file may give it: a spline over a sliver of parameters that runs
    /// together at an end of u.
    #[test]
    fn a_spline_with_its_pole_in_u_measures_and_meshes_right() {
        let t = &mut TagAllocator::default();
        let b = prim::cone(&Frame::WORLD, 6.0, 0.0, 8.0, t, 1).unwrap();
        let mut faces = apart(&b, 0.0);
        for (k, f) in faces.iter_mut().enumerate().filter(|(_, f)| !f.surface.is_planar()) {
            let u = b.faces[k].hint.x;
            let side = f.surface.to_nurbs(u - 2.0, u + 2.0, 0.0, 8.0).unwrap().swapped();
            let (ku, kv) = (side.basis_u().reparametrized(0.0002, 0.0009), side.basis_v().reparametrized(-0.1, 1.1));
            let odd = NurbsSurface::new(ku, kv, side.rows()).unwrap();
            assert!(odd.has_pole_in_u() && !odd.conditioned().has_pole_in_u());
            assert!(odd.eval(0.0003, 0.2).distance(odd.conditioned().eval(0.25, 1.0 / 7.0)) < 1e-12);
            // swapped twice, once here and once by `conditioned`: the normal is the cone's again
            f.surface = Surface::Nurbs(odd.conditioned());
        }
        let (h, _) = sew(&faces, 1e-5).unwrap();
        close(&h, 96.0 * std::f64::consts::PI);
        let mesh = crate::kernel::csg::signed_volume(&super::super::tess::tessellate(&h, &Default::default()));
        assert!((mesh - 96.0 * std::f64::consts::PI).abs() < 0.01 * mesh, "{mesh}");
    }

    #[test]
    fn arcs_through_points() {
        let (c, x, y) = (V3::new(3.0, -2.0, 5.0), V3::X, V3::new(0.0, 0.6, 0.8));
        for (end, closed) in [(1.0, false), (4.5, false), (TAU, true)] {
            let at = |t: f64| c + (x * t.cos() + y * t.sin()) * 7.0;
            let pts: Vec<V3> = (0..=12).map(|k| at(end * k as f64 / 12.0)).collect();
            let (g, t0, t1) = arc_through(&pts, closed).unwrap();
            assert!((0..=8).all(|k| g.eval(t0 + (t1 - t0) * k as f64 / 8.0).distance(at(end * k as f64 / 8.0)) < 1e-9));
        }
    }

    #[test]
    fn whole_turns_are_halved() {
        // a cylinder as other systems write it: one side face, two whole circles, no seam
        let side = Surface::Cylinder { o: V3::ZERO, x: V3::X, y: V3::Y, z: V3::Z, r: 5.0 };
        let top = LooseFace { surface: plane(V3::Z, V3::Z * 20.0), sense: true, loops: vec![vec![circle(20.0, 5.0, true)]], tag: 1 };
        let bottom = LooseFace { surface: plane(-V3::Z, V3::ZERO), sense: true, loops: vec![vec![circle(0.0, 5.0, false)]], tag: 2 };
        let wall = LooseFace { surface: side.clone(), sense: true, loops: vec![vec![circle(0.0, 5.0, true)], vec![circle(20.0, 5.0, false)]], tag: 3 };
        let (b, _) = sew(&[top.clone(), bottom.clone(), wall], 1e-4).unwrap();
        close(&b, PI * 25.0 * 20.0);
        assert_eq!(b.faces.len(), 4);
        // the same with a seam
        let seam = |up: bool| {
            let curve = Curve::Line { p: V3::X * 5.0, d: V3::Z };
            if up { LooseEdge { curve, t0: 0.0, t1: 20.0 } } else { LooseEdge { curve, t0: 20.0, t1: 0.0 } }
        };
        let wall = LooseFace { surface: side, sense: true, loops: vec![vec![circle(0.0, 5.0, true), seam(true), circle(20.0, 5.0, false), seam(false)]], tag: 3 };
        let (b, _) = sew(&[top, bottom, wall], 1e-4).unwrap();
        close(&b, PI * 25.0 * 20.0);
    }

    #[test]
    fn spheres_and_cones_reach_their_poles() {
        let ball = Surface::Sphere { o: V3::ZERO, x: V3::X, y: V3::Y, z: V3::Z, r: 6.0 };
        let (b, _) = sew(&[LooseFace { surface: ball.clone(), sense: true, loops: vec![], tag: 1 }], 1e-4).unwrap();
        close(&b, prim::volume::sphere(6.0));
        // the upper half on its disc
        let lid = LooseFace { surface: plane(-V3::Z, V3::ZERO), sense: true, loops: vec![vec![circle(0.0, 6.0, false)]], tag: 1 };
        let dome = LooseFace { surface: ball, sense: true, loops: vec![vec![circle(0.0, 6.0, true)]], tag: 2 };
        close(&sew(&[lid.clone(), dome], 1e-4).unwrap().0, 0.5 * prim::volume::sphere(6.0));
        let cone = Surface::Cone { o: V3::ZERO, x: V3::X, y: V3::Y, z: V3::Z, r0: 6.0, k: -0.5 };
        let tip = LooseFace { surface: cone, sense: true, loops: vec![vec![circle(0.0, 6.0, true)]], tag: 2 };
        close(&sew(&[lid, tip], 1e-4).unwrap().0, prim::volume::cone(6.0, 0.0, 12.0));
        // a whole torus
        let ring = Surface::Torus { o: V3::ZERO, x: V3::X, y: V3::Y, z: V3::Z, major: 20.0, minor: 5.0 };
        let (b, _) = sew(&[LooseFace { surface: ring, sense: true, loops: vec![], tag: 1 }], 1e-4).unwrap();
        close(&b, prim::volume::torus(20.0, 5.0));
        assert_eq!(b.faces.len(), 4);
    }

    #[test]
    fn t_junctions_wrong_sides_and_slivers_are_mended() {
        let t = &mut TagAllocator::default();
        let b = prim::block(V3::ZERO, V3::new(20.0, 30.0, 40.0), t, 1).unwrap();
        let mut f = apart(&b, 0.0);
        // one edge in two pieces on one side only, with a splinter between them
        let e = f[0].loops[0][0].clone();
        let m = 0.4 * e.t0 + 0.6 * e.t1;
        let w = m + 1e-5 * (e.t1 - e.t0).signum();
        f[0].loops[0].splice(0..1, [LooseEdge { t1: m, ..e.clone() }, LooseEdge { t0: m, t1: w, ..e.clone() }, LooseEdge { t0: w, ..e }]);
        // one face inside out
        f[3].sense = !f[3].sense;
        f[3].loops.iter_mut().for_each(|l| {
            l.reverse();
            l.iter_mut().for_each(|e| std::mem::swap(&mut e.t0, &mut e.t1));
        });
        let (h, r) = sew(&f, 1e-3).unwrap();
        close(&h, 24000.0);
        assert_eq!((r.dropped, r.cut, r.turned), (1, 1, 1));
        // everything inside out
        for f in &mut f {
            f.sense = !f.sense;
        }
        close(&sew(&f, 1e-3).unwrap().0, 24000.0);
    }

    #[test]
    fn gaps_are_reported_with_their_place() {
        let t = &mut TagAllocator::default();
        let b = prim::block(V3::ZERO, V3::new(20.0, 30.0, 40.0), t, 1).unwrap();
        let mut f = apart(&b, 0.0);
        f.pop();
        assert!(matches!(sew(&f, 1e-3), Err(HealError::Open(4, _))));
        // faces further apart than the tolerance
        assert!(matches!(sew(&apart(&b, 0.05), 1e-3), Err(HealError::Open(..))));
    }
}
