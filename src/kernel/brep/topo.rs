//! Topology of the boundary representation: a body is a set of faces bounded by loops of
//! coedges; each coedge is one side of an edge, which runs between two vertices on a curve.
//!
//! Every edge of a closed body is used by exactly two coedges running in opposite directions,
//! and every face's loops run counter-clockwise seen from outside (holes clockwise). Each coedge
//! also carries its pcurve: the edge mapped into the face's (u, v) parameters, which is what
//! lets a face be tessellated, trimmed and intersected in its own domain.

use super::geom::*;
use crate::kernel::math::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vertex {
    pub p: V3,
}

/// A piece of a curve from parameter t0 (at vertex v0) to t1 (at v1); t1 may be below t0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub curve: Curve,
    pub t0: f64,
    pub t1: f64,
    pub v0: usize,
    pub v1: usize,
}

/// An edge mapped into a face's parameters, as a function of the edge parameter t.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Pcurve {
    /// uv = a + b·t
    Line { a: V2, b: V2 },
    /// uv = c + cos t·ex + sin t·ey (a circle on a plane)
    Ellipse { c: V2, ex: V2, ey: V2 },
    /// projected point by point, unwrapped towards `near`
    Project { near: V2 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coedge {
    pub edge: usize,
    /// runs along the edge (t0 → t1) or against it
    pub fwd: bool,
    pub pcurve: Pcurve,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Loop {
    pub coedges: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Face {
    pub surface: Surface,
    /// the outward normal is the surface normal (true) or its opposite
    pub sense: bool,
    /// the outer loop first, then the holes
    pub loops: Vec<usize>,
    /// selection tag shared with the polygon model (all faces of one sketch entity share it)
    pub tag: u32,
    /// a parameter point inside the face: periodic parameters are unwrapped towards it
    pub hint: V2,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Body {
    pub vertices: Vec<Vertex>,
    pub edges: Vec<Edge>,
    pub coedges: Vec<Coedge>,
    pub loops: Vec<Loop>,
    pub faces: Vec<Face>,
}

/// Distance below which two points are the same.
pub const TOL: f64 = 1e-7;

impl Body {
    /// Adds the shells of another body. They stay solids of their own, even where they touch
    /// this one's (see `brep::lumps`).
    pub fn append(&mut self, o: &Body) {
        let (nv, ne, nc, nl) = (self.vertices.len(), self.edges.len(), self.coedges.len(), self.loops.len());
        self.vertices.extend(o.vertices.iter().cloned());
        self.edges.extend(o.edges.iter().cloned().map(|mut e| {
            e.v0 += nv;
            e.v1 += nv;
            e
        }));
        self.coedges.extend(o.coedges.iter().cloned().map(|mut c| {
            c.edge += ne;
            c
        }));
        self.loops.extend(o.loops.iter().map(|l| Loop { coedges: l.coedges.iter().map(|c| c + nc).collect() }));
        self.faces.extend(o.faces.iter().cloned().map(|mut f| {
            f.loops.iter_mut().for_each(|l| *l += nl);
            f
        }));
    }

    pub fn add_vertex(&mut self, p: V3) -> usize {
        self.vertices.push(Vertex { p });
        self.vertices.len() - 1
    }

    pub fn add_edge(&mut self, curve: Curve, t0: f64, t1: f64, v0: usize, v1: usize) -> usize {
        self.edges.push(Edge { curve, t0, t1, v0, v1 });
        self.edges.len() - 1
    }

    /// Adds a face from loops of (edge, forward) pairs: works out its sense from the wanted
    /// outward direction at `inside` (a point of the face), fits the pcurves and turns each
    /// loop to run counter-clockwise seen from outside (holes clockwise).
    pub fn add_face(&mut self, surface: Surface, inside: V3, outward: V3, tag: u32, loops: Vec<Vec<(usize, bool)>>) -> usize {
        let pr = surface.project(inside);
        let hint = pr.uv;
        let sense = surface.normal(hint.x, hint.y).dot(outward) >= 0.0;
        let fi = self.faces.len();
        self.faces.push(Face { surface, sense, loops: vec![], tag, hint });
        for (li, lp) in loops.into_iter().enumerate() {
            let mut ids = vec![];
            for (e, fwd) in lp {
                let pc = fit_pcurve(&self.faces[fi].surface, &self.edges[e], hint);
                self.coedges.push(Coedge { edge: e, fwd, pcurve: pc });
                ids.push(self.coedges.len() - 1);
            }
            self.loops.push(Loop { coedges: ids });
            let l = self.loops.len() - 1;
            self.faces[fi].loops.push(l);
            // orientation in the parameter plane: Su × Sv along the surface normal, so CCW in
            // (u, v) is CCW seen from outside when the sense is true
            let area = polygon_area2(&self.loop_uv(fi, l, &TessOptions::default()).iter().map(|q| q.0).collect::<Vec<_>>());
            let want = if (li == 0) == sense { 1.0 } else { -1.0 };
            if area * want < 0.0 {
                self.reverse_loop(l);
            }
        }
        fi
    }

    fn reverse_loop(&mut self, l: usize) {
        self.loops[l].coedges.reverse();
        for &c in &self.loops[l].coedges {
            self.coedges[c].fwd = !self.coedges[c].fwd;
        }
    }

    /// Start and end vertex of a coedge in its direction.
    pub fn coedge_ends(&self, c: usize) -> (usize, usize) {
        let ce = &self.coedges[c];
        let e = &self.edges[ce.edge];
        if ce.fwd {
            (e.v0, e.v1)
        } else {
            (e.v1, e.v0)
        }
    }

    /// Parameters of an edge's samples, in the coedge's direction.
    pub fn coedge_params(&self, c: usize, opt: &TessOptions) -> Vec<f64> {
        let ce = &self.coedges[c];
        let e = &self.edges[ce.edge];
        let mut s = e.curve.samples(e.t0, e.t1, opt);
        if !ce.fwd {
            s.reverse();
        }
        s
    }

    /// A sample point of an edge: its vertices exactly at the ends, so faces meeting there share
    /// bit-identical points.
    pub fn edge_point(&self, e: usize, t: f64) -> V3 {
        let ed = &self.edges[e];
        if t == ed.t0 {
            self.vertices[ed.v0].p
        } else if t == ed.t1 {
            self.vertices[ed.v1].p
        } else {
            ed.curve.eval(t)
        }
    }

    /// The loop's boundary as (uv, point) pairs, each coedge's samples without its last point
    /// (the next coedge starts there) unless the next one starts elsewhere in (u, v), as at a
    /// pole where one point of space spans a stretch of u.
    pub fn loop_uv(&self, f: usize, l: usize, opt: &TessOptions) -> Vec<(V2, V3)> {
        self.loop_uv_by(f, l, &|_| *opt)
    }

    /// `loop_uv` with each edge sampled under its own settings.
    pub fn loop_uv_by(&self, f: usize, l: usize, opt: &dyn Fn(usize) -> TessOptions) -> Vec<(V2, V3)> {
        let face = &self.faces[f];
        let mut runs: Vec<Vec<(V2, V3)>> = vec![];
        let mut near = face.hint;
        for &c in &self.loops[l].coedges {
            let ce = &self.coedges[c];
            let params = self.coedge_params(c, &opt(ce.edge));
            let pts: Vec<V3> = params.iter().map(|&t| self.edge_point(ce.edge, t)).collect();
            let uvs = pcurve_points(&face.surface, &ce.pcurve, &params, &pts, near);
            near = *uvs.last().unwrap_or(&near);
            runs.push(uvs.into_iter().zip(pts).collect());
        }
        let mut out = vec![];
        let k = runs.len();
        for i in 0..k {
            let r = &runs[i];
            let next = runs[(i + 1) % k].first().map(|q| q.0);
            let m = r.len();
            for (j, q) in r.iter().enumerate() {
                if j + 1 == m {
                    if let Some(nx) = next {
                        let scale = 1.0 + nx.length();
                        if (q.0 - nx).length() <= 1e-9 * scale {
                            continue;
                        }
                    }
                }
                out.push(*q);
            }
        }
        out
    }

    /// Checks the body is a closed, consistently oriented shell set: loops are closed chains,
    /// every edge has two coedges running opposite ways, every vertex lies on its edges' ends.
    pub fn validate(&self) -> Result<(), String> {
        // a body read from a file may point anywhere
        let within = |i: usize, n: usize| i < n;
        let sound = self.faces.iter().all(|f| f.loops.iter().all(|&l| within(l, self.loops.len())))
            && self.loops.iter().all(|l| l.coedges.iter().all(|&c| within(c, self.coedges.len())))
            && self.coedges.iter().all(|c| within(c.edge, self.edges.len()))
            && self.edges.iter().all(|e| within(e.v0, self.vertices.len()) && within(e.v1, self.vertices.len()));
        if !sound {
            return Err("Verweise auf fehlende Teile".into());
        }
        let mut uses = vec![(0usize, 0usize); self.edges.len()];
        for (fi, f) in self.faces.iter().enumerate() {
            if f.loops.is_empty() {
                return Err(format!("Fläche {} hat keine Begrenzung", fi));
            }
            for &l in &f.loops {
                let cs = &self.loops[l].coedges;
                if cs.is_empty() {
                    return Err(format!("leere Kante in Fläche {}", fi));
                }
                for k in 0..cs.len() {
                    let (_, end) = self.coedge_ends(cs[k]);
                    let (start, _) = self.coedge_ends(cs[(k + 1) % cs.len()]);
                    if end != start {
                        return Err(format!("Begrenzung von Fläche {} ist nicht geschlossen", fi));
                    }
                    let ce = &self.coedges[cs[k]];
                    if ce.fwd {
                        uses[ce.edge].0 += 1;
                    } else {
                        uses[ce.edge].1 += 1;
                    }
                }
            }
        }
        for (ei, e) in self.edges.iter().enumerate() {
            if uses[ei] != (1, 1) {
                return Err(format!("Kante {} wird {}× vorwärts und {}× rückwärts benutzt", ei, uses[ei].0, uses[ei].1));
            }
            let (a, b) = (e.curve.eval(e.t0), e.curve.eval(e.t1));
            if (a - self.vertices[e.v0].p).length() > TOL * (1.0 + a.length()) || (b - self.vertices[e.v1].p).length() > TOL * (1.0 + b.length()) {
                return Err(format!("Kante {} endet nicht an ihren Ecken", ei));
            }
        }
        Ok(())
    }

    /// Euler characteristic V − E + F − (loops − faces): 2 per closed shell without handles.
    pub fn euler(&self) -> i64 {
        let inner = self.loops.len() as i64 - self.faces.len() as i64;
        self.vertices.len() as i64 - self.edges.len() as i64 + self.faces.len() as i64 - inner
    }

    /// The faces carrying a tag.
    pub fn faces_tagged(&self, tag: u32) -> impl Iterator<Item = &Face> {
        self.faces.iter().filter(move |f| f.tag == tag)
    }
}

/// Unwraps the periodic parameters of uv towards `near`.
fn unwrap(s: &Surface, uv: V2, near: V2) -> V2 {
    V2::new(if s.periodic_u() { unwrap_near(uv.x, near.x) } else { uv.x }, if s.periodic_v() { unwrap_near(uv.y, near.y) } else { uv.y })
}

/// Maps points of an edge into a surface's parameters, continuous along the edge and in the turn
/// nearest `near`. Where u is undetermined (a pole, an apex) it takes the neighbour's u.
pub(crate) fn project_run(s: &Surface, pts: &[V3], near: V2) -> Vec<V2> {
    let mut last = near;
    let pr: Vec<Proj> = pts
        .iter()
        .map(|p| {
            let q = s.project_near(*p, last);
            last = q.uv;
            q
        })
        .collect();
    let mut out: Vec<Option<V2>> = vec![None; pts.len()];
    let mut prev = near;
    for (i, q) in pr.iter().enumerate() {
        if q.u_free {
            continue;
        }
        let uv = unwrap(s, q.uv, prev);
        out[i] = Some(uv);
        prev = uv;
    }
    // undetermined u: from the nearest determined neighbour
    let known: Vec<usize> = (0..pts.len()).filter(|&i| out[i].is_some()).collect();
    for i in 0..pts.len() {
        if out[i].is_none() {
            let u = known.iter().min_by_key(|&&k| (k as i64 - i as i64).abs()).map(|&k| out[k].unwrap().x).unwrap_or(near.x);
            let v = unwrap(s, pr[i].uv, V2::new(u, near.y)).y;
            out[i] = Some(V2::new(u, v));
        }
    }
    out.into_iter().map(|q| q.unwrap()).collect()
}

/// The pcurve of an edge on a surface: a straight line in (u, v) when the edge maps linearly
/// (lines on planes, cylinders and cones; parallels and meridians of surfaces of revolution),
/// an ellipse for a circle on a plane, otherwise point-by-point projection.
pub fn fit_pcurve(s: &Surface, e: &Edge, near: V2) -> Pcurve {
    let n = 9;
    let ts: Vec<f64> = (0..n).map(|k| e.t0 + (e.t1 - e.t0) * k as f64 / (n - 1) as f64).collect();
    let pts: Vec<V3> = ts.iter().map(|&t| e.curve.eval(t)).collect();
    // start near the face's own parameters, then follow the edge
    let first = s.project_near(pts[0], near);
    let uvs = project_run(s, &pts, if first.u_free { near } else { unwrap(s, first.uv, near) });
    let scale = pts.iter().map(|p| p.length()).fold(1.0, f64::max);
    if (e.t1 - e.t0).abs() > 1e-300 {
        let b = (uvs[n - 1] - uvs[0]) / (e.t1 - e.t0);
        let a = uvs[0] - b * e.t0;
        if uvs.iter().zip(&ts).all(|(q, t)| (*q - (a + b * *t)).length() < 1e-7 * scale) {
            return Pcurve::Line { a, b };
        }
    }
    if let (Surface::Plane { o, x, y }, Curve::Circle { c, x: cx, y: cy, r }) = (s, &e.curve) {
        let to = |v: V3| V2::new(v.dot(*x), v.dot(*y));
        return Pcurve::Ellipse { c: to(*c - *o), ex: to(*cx) * *r, ey: to(*cy) * *r };
    }
    Pcurve::Project { near: uvs[n / 2] }
}

/// Parameters of a coedge's sample points (`params` its edge parameters, `pts` the points).
pub fn pcurve_points(s: &Surface, pc: &Pcurve, params: &[f64], pts: &[V3], near: V2) -> Vec<V2> {
    match pc {
        Pcurve::Line { a, b } => params.iter().map(|t| *a + *b * *t).collect(),
        Pcurve::Ellipse { c, ex, ey } => params.iter().map(|t| *c + *ex * t.cos() + *ey * t.sin()).collect(),
        Pcurve::Project { near: n0 } => {
            let _ = near;
            project_run(s, pts, *n0)
        }
    }
}
