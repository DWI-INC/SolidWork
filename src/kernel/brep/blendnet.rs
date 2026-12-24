//! Exact tools for constant rounds along edges that meet: the strips of all the edges and the
//! pieces that join them in the corners, as one body.
//!
//! `brep::blend` makes the tool of one edge. Where rounded edges meet, one tool after the other
//! would have to cut along curves on which the rounds touch each other tangentially. Here the
//! strips end where the corner begins, in planes both sides share, so the new faces and the
//! edges between them are laid down exactly and the boolean only cuts the part's own faces:
//!
//! - edges running on into each other (a line into an arc, on faces that do too): the strips
//!   meet in the plane square to the edge,
//! - two edges of a corner of three planes, the third one sharp: the round's cylinders meet in
//!   an ellipse, in the plane half way between the edges,
//! - three edges of such a corner: the ball that touches all three planes fills it, a
//!   spherical triangle between the ends of the three cylinders.
//!
//! All with one radius at the corner. Anything else is refused with the place and the reason.

use super::blend::{EdgeFaces, EdgePath};
use super::geom::{Curve, Surface};
use super::topo::Body;
use crate::kernel::math::*;
use std::f64::consts::{PI, TAU};

/// An edge to round.
#[derive(Clone, Debug)]
pub struct RoundEdge {
    /// a line, or an arc of less than a whole turn
    pub path: EdgePath,
    /// the faces at the path's start
    pub faces: EdgeFaces,
    /// their surfaces: planes along a line; planes, cylinders and cones about an arc's axis
    pub surfs: [Surface; 2],
    pub r: f64,
    /// how far the strip runs on past an end no other rounded edge meets
    pub reach: [f64; 2],
    /// tags of the round, the sides on the two faces and the two ends
    pub tags: [u32; 5],
}

/// The tool of the edges, to cut away (convex edges) or to add (concave ones).
#[derive(Clone, Debug)]
pub struct RoundNet {
    pub body: Body,
    /// no strip runs past the part: exactly the tool's volume goes or comes
    pub flush: bool,
}

/// Where a strip ends.
#[derive(Clone, Copy, Debug)]
enum End {
    /// on its own, running on by the reach
    Free,
    /// square to the edge at its end point
    Square,
    /// in the plane through `q` normal to `n`
    Plane { q: V3, n: V3 },
}

/// The round's section at one end of an edge: the edge point, the points where the arc meets
/// the two faces, and its centre.
#[derive(Clone, Copy, Debug)]
struct Section {
    e: V3,
    t: [V3; 2],
    c: V3,
}

/// One end of an edge as its corner sees it.
#[derive(Clone, Copy, Debug)]
struct EdgeEnd {
    edge: usize,
    end: usize,
    /// along the edge, away from the corner
    away: V3,
    n: [V3; 2],
}

fn at(p: V3) -> String {
    format!("({:.3}, {:.3}, {:.3})", p.x, p.y, p.z)
}

fn turned(v: V3, axis: V3, ang: f64) -> V3 {
    glam::DQuat::from_axis_angle(axis, ang) * v
}

impl RoundEdge {
    /// −1 when the ball lies in the material (convex edge), +1 outside it.
    fn side(&self) -> f64 {
        if self.faces.convex {
            -1.0
        } else {
            1.0
        }
    }

    /// The section at the path's start, square to it.
    fn section(&self) -> Option<Section> {
        let (p, t) = match self.path {
            EdgePath::Line { a, b } => (a, safe_norm(b - a, V3::ZERO)),
            EdgePath::Circle { c, axis, start, .. } => (start, safe_norm(axis.cross(start - c), V3::ZERO)),
        };
        let flat = |v: V3| safe_norm(v - t * v.dot(t), V3::ZERO);
        let (n1, n2) = (flat(self.faces.n1), flat(self.faces.n2));
        let k = n1.dot(n2);
        if t.length() < 0.5 || !(self.r > 0.0) || !(-0.999..=0.999).contains(&k) {
            return None;
        }
        let s = self.side();
        let c = p + (n1 + n2) * (s * self.r / (1.0 + k));
        Some(Section { e: p, t: [c - n1 * (s * self.r), c - n2 * (s * self.r)], c })
    }

    /// The end point, the direction away from it along the edge, and the normals there.
    fn end(&self, edge: usize, end: usize) -> (V3, EdgeEnd) {
        let (n1, n2) = (self.faces.n1, self.faces.n2);
        match self.path {
            EdgePath::Line { a, b } => {
                let d = safe_norm(b - a, V3::X);
                if end == 0 {
                    (a, EdgeEnd { edge, end, away: d, n: [n1, n2] })
                } else {
                    (b, EdgeEnd { edge, end, away: -d, n: [n1, n2] })
                }
            }
            EdgePath::Circle { c, axis, start, sweep } => {
                let ax = safe_norm(axis, V3::Z);
                let ang = if end == 0 { 0.0 } else { sweep };
                let rad = turned(start - c, ax, ang);
                let along = safe_norm(ax.cross(rad), V3::X) * sweep.signum();
                let away = if end == 0 { along } else { -along };
                (c + rad, EdgeEnd { edge, end, away, n: [turned(n1, ax, ang), turned(n2, ax, ang)] })
            }
        }
    }
}

/// The point at distance `r` from the three planes through p with unit normals n, on the side
/// `s` of them.
fn ball_centre(p: V3, n: [V3; 3], r: f64, s: f64) -> Option<V3> {
    let det = n[0].dot(n[1].cross(n[2]));
    if det.abs() < 1e-6 {
        return None;
    }
    Some(p + (n[1].cross(n[2]) + n[2].cross(n[0]) + n[0].cross(n[1])) * (s * r / det))
}

/// The body put together face by face; points and edges that coincide are the same.
struct Build {
    body: Body,
    tol: f64,
}

impl Build {
    fn vertex(&mut self, p: V3) -> usize {
        match self.body.vertices.iter().position(|v| v.p.distance(p) <= self.tol) {
            Some(v) => v,
            None => self.body.add_vertex(p),
        }
    }

    /// The edge along the curve from t0 to t1 and whether it runs that way.
    fn edge(&mut self, curve: Curve, t0: f64, t1: f64) -> (usize, bool) {
        let (v0, v1) = (self.vertex(curve.eval(t0)), self.vertex(curve.eval(t1)));
        let mid = curve.eval(0.5 * (t0 + t1));
        for (i, e) in self.body.edges.iter().enumerate() {
            let same = e.v0 == v0 && e.v1 == v1;
            if (same || (e.v0 == v1 && e.v1 == v0)) && e.curve.eval(0.5 * (e.t0 + e.t1)).distance(mid) <= 4.0 * self.tol {
                return (i, same);
            }
        }
        (self.body.add_edge(curve, t0, t1, v0, v1), true)
    }

    fn line(&mut self, a: V3, b: V3) -> (usize, bool) {
        self.edge(Curve::Line { p: a, d: safe_norm(b - a, V3::X) }, 0.0, (b - a).length())
    }

    /// The arc of radius r about c from a to b, the short way.
    fn arc(&mut self, c: V3, r: f64, a: V3, b: V3) -> (usize, bool) {
        let x = safe_norm(a - c, V3::X);
        let y = safe_norm((b - c) - x * (b - c).dot(x), V3::Y);
        self.edge(Curve::Circle { c, x, y, r }, 0.0, (b - c).dot(y).atan2((b - c).dot(x)))
    }

    /// The arc from a to b in which the plane with normal m cuts the cylinder of radius r
    /// about the line through c along t (c in the plane), the short way.
    fn cut_arc(&mut self, c: V3, t: V3, r: f64, m: V3, a: V3, b: V3) -> (usize, bool) {
        let cos = t.dot(m).abs();
        if cos > 1.0 - 1e-12 {
            return self.arc(c, r, a, b);
        }
        let y = safe_norm(t.cross(m), V3::X);
        let x = safe_norm(y.cross(m), V3::Y);
        let (ea, eb) = (r / cos, r);
        let ang = |p: V3| ((p - c).dot(y) / eb).atan2((p - c).dot(x) / ea);
        let (t0, mut t1) = (ang(a), ang(b));
        t1 = t0 + (t1 - t0 + PI).rem_euclid(TAU) - PI;
        self.edge(Curve::Ellipse { c, x, y, a: ea, b: eb }, t0, t1)
    }

    fn face(&mut self, surface: Surface, inside: V3, outward: V3, tag: u32, lp: Vec<(usize, bool)>) {
        self.body.add_face(surface, inside, outward, tag, vec![lp]);
    }

    /// The end of a strip that nothing continues.
    fn cap(&mut self, s: &Section, arc: (usize, bool), outward: V3, tag: u32) {
        let x = safe_norm(s.t[0] - s.e, V3::X);
        let y = safe_norm(outward.cross(x), V3::Y);
        let lp = vec![self.line(s.e, s.t[0]), arc, self.line(s.t[1], s.e)];
        // near the corner between the two sides, off the arc
        let inside = s.e * 0.8 + (s.t[0] + s.t[1]) * 0.1;
        self.face(Surface::Plane { o: s.e, x, y }, inside, outward, tag, lp);
    }
}

fn back((e, fwd): (usize, bool)) -> (usize, bool) {
    (e, !fwd)
}

/// The tool that rounds the edges, all convex or all concave. `edges_at` tells how many edges
/// of the part, rounded or not, end in a point; `corner_tag` gives the tags of the pieces in
/// the corners. The error names the place that is not one of the corners above.
pub fn round_net(edges: &[RoundEdge], tol: f64, edges_at: &dyn Fn(V3) -> usize, corner_tag: &mut dyn FnMut() -> u32) -> Result<RoundNet, String> {
    let Some(first) = edges.first() else { return Err("keine Kanten".into()) };
    if edges.iter().any(|e| e.faces.convex != first.faces.convex) {
        return Err("Außen- und Innenkanten zusammen".into());
    }
    let s = first.side();
    // the corners: ends of edges in one point
    let mut corners: Vec<(V3, Vec<EdgeEnd>)> = vec![];
    for (i, e) in edges.iter().enumerate() {
        for k in 0..2 {
            let (p, end) = e.end(i, k);
            match corners.iter_mut().find(|c| c.0.distance(p) <= tol) {
                Some(c) => c.1.push(end),
                None => corners.push((p, vec![end])),
            }
        }
    }
    let mut ends = vec![[End::Free; 2]; edges.len()];
    let mut b = Build { body: Body::default(), tol };
    for (p, list) in &corners {
        let r = edges[list[0].edge].r;
        if list.len() > 1 && list.iter().any(|e| (edges[e.edge].r - r).abs() > 1e-9 * (1.0 + r)) {
            return Err(format!("verschiedene Radien in der Ecke {}", at(*p)));
        }
        match list.as_slice() {
            [_] => {}
            [a, c] if a.away.dot(c.away) < -1.0 + 1e-10 => {
                let same = |x: V3, y: V3| x.dot(y) > 1.0 - 1e-10;
                if !((same(a.n[0], c.n[0]) && same(a.n[1], c.n[1])) || (same(a.n[0], c.n[1]) && same(a.n[1], c.n[0]))) {
                    return Err(format!("die Flächen knicken bei {}", at(*p)));
                }
                list.iter().for_each(|e| ends[e.edge][e.end] = End::Square);
            }
            [_, _] | [_, _, _] => {
                if list.iter().any(|e| !matches!(edges[e.edge].path, EdgePath::Line { .. })) {
                    return Err(format!("eine runde Kante endet in der Ecke {}", at(*p)));
                }
                let n = corner_planes(list).filter(|_| edges_at(*p) == 3).ok_or_else(|| format!("in der Ecke {} treffen sich nicht genau drei Ebenen", at(*p)))?;
                let c = ball_centre(*p, n, r, s).ok_or_else(|| format!("die Ebenen der Ecke {} sind fast abhängig", at(*p)))?;
                if let [a, d] = list.as_slice() {
                    ends[a.edge][a.end] = End::Plane { q: c, n: safe_norm(a.away - d.away, V3::X) };
                    ends[d.edge][d.end] = End::Plane { q: c, n: safe_norm(d.away - a.away, V3::X) };
                } else {
                    list.iter().for_each(|e| ends[e.edge][e.end] = End::Plane { q: c, n: e.away });
                    b.ball_corner(*p, c, r, s, list, edges, corner_tag)?;
                }
            }
            _ => return Err(format!("mehr als drei gerundete Kanten in der Ecke {}", at(*p))),
        }
    }
    for (e, end) in edges.iter().zip(&ends) {
        match e.path {
            EdgePath::Line { a, b: to } => b.straight(e, a, to, end)?,
            EdgePath::Circle { c, axis, sweep, .. } => b.curved(e, c, safe_norm(axis, V3::Z), sweep, end)?,
        }
    }
    let flush = ends.iter().flatten().all(|e| !matches!(e, End::Free));
    b.body.validate().map_err(|e| format!("die Streifen schließen nicht: {e}"))?;
    Ok(RoundNet { body: b.body, flush })
}

/// The three planes' normals of a corner, from the edges that meet there: any two of the edges
/// have one of the planes in common.
fn corner_planes(list: &[EdgeEnd]) -> Option<[V3; 3]> {
    let mut n: Vec<V3> = vec![];
    for m in list.iter().flat_map(|e| e.n) {
        if !n.iter().any(|q| q.dot(m) > 1.0 - 1e-10) {
            n.push(m);
        }
    }
    n.try_into().ok()
}

impl Build {
    /// The corner of three rounded edges: the planes' corner out to the ball about c.
    fn ball_corner(&mut self, p: V3, c: V3, r: f64, s: f64, list: &[EdgeEnd], edges: &[RoundEdge], corner_tag: &mut dyn FnMut() -> u32) -> Result<(), String> {
        let planes = corner_planes(list).ok_or("Ecke ohne drei Ebenen")?;
        // the ball's foot on each plane and on each edge
        let on_plane = planes.map(|n| c - n * (s * r));
        let on_edge: Vec<V3> = list.iter().map(|e| p + e.away * (c - p).dot(e.away)).collect();
        if list.iter().zip(&on_edge).any(|(e, q)| (*q - p).dot(e.away) <= 10.0 * self.tol) {
            return Err(format!("die Kugel passt nicht in die Ecke {}", at(p)));
        }
        let is = |x: V3, y: V3| x.dot(y) > 1.0 - 1e-10;
        for (k, n) in planes.iter().enumerate() {
            let two: Vec<usize> = (0..3).filter(|&i| list[i].n.iter().any(|m| is(*m, *n))).collect();
            let [i, j] = two[..] else { return Err(format!("die Ecke {} ist keine von drei Ebenen", at(p))) };
            let e = &edges[list[i].edge];
            let surf = e.surfs[if is(list[i].n[0], *n) { 0 } else { 1 }].clone();
            let lp = vec![self.line(p, on_edge[i]), self.line(on_edge[i], on_plane[k]), self.line(on_plane[k], on_edge[j]), self.line(on_edge[j], p)];
            self.face(surf, (p + on_edge[i] + on_edge[j] + on_plane[k]) * 0.25, *n * -s, corner_tag(), lp);
        }
        // the ball's axis where no corner of the triangle comes close to a pole
        let dirs = planes.map(|n| n * -s);
        let mid = safe_norm(dirs[0] + dirs[1] + dirs[2], V3::X);
        let u = mid.any_orthonormal_vector();
        let w = mid.cross(u);
        let steep = |z: &V3| dirs.iter().map(|d| d.dot(*z).abs()).fold(0.0, f64::max);
        let z = (0..12).map(|k| u * (PI * k as f64 / 12.0).cos() + w * (PI * k as f64 / 12.0).sin()).min_by(|a, b| steep(a).total_cmp(&steep(b))).unwrap();
        if steep(&z) > 0.98 {
            return Err(format!("die Ecke {} ist zu spitz", at(p)));
        }
        let lp = (0..3).map(|k| self.arc(c, r, on_plane[k], on_plane[(k + 1) % 3])).collect();
        self.face(Surface::Sphere { o: c, x: mid, y: z.cross(mid), z, r }, c + mid * r, -mid, corner_tag(), lp);
        Ok(())
    }

    fn straight(&mut self, e: &RoundEdge, a: V3, to: V3, end: &[End; 2]) -> Result<(), String> {
        let short = || format!("die Kante bei {} ist zu kurz für den Radius", at((a + to) * 0.5));
        let t = safe_norm(to - a, V3::X);
        let sec = e.section().ok_or("die Flächen einer Kante sind parallel")?;
        let cut = |k: usize| -> Option<(Section, V3)> {
            let far = if k == 0 { a } else { to };
            let (q, n) = match end[k] {
                End::Free => (far + t * (e.reach[k] * if k == 0 { -1.0 } else { 1.0 }), t),
                End::Square => (far, t),
                End::Plane { q, n } => (q, n),
            };
            let tn = t.dot(n);
            let slide = |p: V3| p + t * ((q - p).dot(n) / tn);
            (tn.abs() > 0.05).then(|| (Section { e: slide(sec.e), t: sec.t.map(slide), c: slide(sec.c) }, n))
        };
        let (s0, n0) = cut(0).ok_or_else(short)?;
        let (s1, n1) = cut(1).ok_or_else(short)?;
        if [(s0.e, s1.e), (s0.t[0], s1.t[0]), (s0.t[1], s1.t[1])].iter().any(|(p, q)| (*q - *p).dot(t) <= 10.0 * self.tol) {
            return Err(short());
        }
        let s = e.side();
        let arcs = [(s0, n0), (s1, n1)].map(|(q, n)| self.cut_arc(q.c, t, e.r, n, q.t[0], q.t[1]));
        let rails = [self.line(s0.t[0], s1.t[0]), self.line(s0.t[1], s1.t[1])];
        let x = safe_norm(sec.t[0] - sec.c, V3::X);
        let half = safe_norm(sec.t[0] + sec.t[1] - sec.c * 2.0, V3::X);
        let inside = (s0.c + s1.c) * 0.5 + half * e.r;
        self.face(Surface::Cylinder { o: sec.c, x, y: t.cross(x), z: t, r: e.r }, inside, -half, e.tags[0], vec![rails[0], arcs[1], back(rails[1]), back(arcs[0])]);
        let edge = self.line(s0.e, s1.e);
        for k in 0..2 {
            let n = [e.faces.n1, e.faces.n2][k];
            let lp = vec![edge, self.line(s1.e, s1.t[k]), back(rails[k]), self.line(s0.t[k], s0.e)];
            self.face(e.surfs[k].clone(), (s0.e + s1.e + s0.t[k] + s1.t[k]) * 0.25, n * -s, e.tags[1 + k], lp);
        }
        if let End::Free = end[0] {
            self.cap(&s0, arcs[0], -t, e.tags[3]);
        }
        if let End::Free = end[1] {
            self.cap(&s1, arcs[1], t, e.tags[4]);
        }
        Ok(())
    }

    fn curved(&mut self, e: &RoundEdge, centre: V3, axis: V3, sweep: f64, end: &[End; 2]) -> Result<(), String> {
        let sec = e.section().ok_or("die Flächen einer Kante sind parallel")?;
        let x = safe_norm(sec.e - centre, V3::X);
        let y = axis.cross(x);
        let rad = (sec.e - centre).length();
        let g = sweep.signum();
        let reach = |k: usize| if let End::Free = end[k] { e.reach[k] / rad } else { 0.0 };
        let (a0, a1) = (-g * reach(0), sweep + g * reach(1));
        if (a1 - a0).abs() > TAU - 1e-6 {
            return Err(format!("die Kante bei {} läuft fast ganz herum", at(sec.e)));
        }
        // (distance from the axis, height along it) of a point of the section
        let polar = |p: V3| ((p - centre).dot(x), (p - centre).dot(axis));
        if sec.t.iter().chain([&sec.e]).any(|p| polar(*p).0 <= 10.0 * self.tol) {
            return Err(format!("der Radius ist zu groß für den Bogen bei {}", at(sec.e)));
        }
        let turn = |p: V3, ang: f64| centre + turned(p - centre, axis, ang);
        let of = |ang: f64| Section { e: turn(sec.e, ang), t: sec.t.map(|p| turn(p, ang)), c: turn(sec.c, ang) };
        let (s0, s1, sm) = (of(a0), of(a1), of(0.5 * (a0 + a1)));
        let mut rail = |p: V3| {
            let (d, h) = polar(p);
            self.edge(Curve::Circle { c: centre + axis * h, x, y, r: d }, a0, a1)
        };
        let rails = [rail(sec.t[0]), rail(sec.t[1])];
        let edge = rail(sec.e);
        let arcs = [s0, s1].map(|q| self.arc(q.c, e.r, q.t[0], q.t[1]));
        let (major, h) = polar(sec.c);
        let o = centre + axis * h;
        let surf = if major.abs() <= self.tol { Surface::Sphere { o, x, y, z: axis, r: e.r } } else { Surface::Torus { o, x, y, z: axis, major, minor: e.r } };
        let half = safe_norm(sm.t[0] + sm.t[1] - sm.c * 2.0, V3::X);
        self.face(surf, sm.c + half * e.r, -half, e.tags[0], vec![rails[0], arcs[1], back(rails[1]), back(arcs[0])]);
        let s = e.side();
        for k in 0..2 {
            let n = turned([e.faces.n1, e.faces.n2][k], axis, 0.5 * (a0 + a1));
            let lp = vec![edge, self.line(s1.e, s1.t[k]), back(rails[k]), self.line(s0.t[k], s0.e)];
            self.face(e.surfs[k].clone(), (sm.e + sm.t[k]) * 0.5, n * -s, e.tags[1 + k], lp);
        }
        let along = |ang: f64| safe_norm(axis.cross(turned(x, axis, ang)), V3::X) * g;
        if let End::Free = end[0] {
            self.cap(&s0, arcs[0], -along(a0), e.tags[3]);
        }
        if let End::Free = end[1] {
            self.cap(&s1, arcs[1], along(a1), e.tags[4]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::brep::boolean::{boolean, BoolOp};
    use crate::kernel::brep::primitives as prim;
    use crate::kernel::brep::query::{edge_surface_gap, face_area, volume};
    use crate::kernel::builders::TagAllocator;

    /// The lines and arcs of a body whose middle `pick` accepts, as edges to round with r.
    fn edges_of(b: &Body, r: f64, pick: &dyn Fn(V3) -> bool) -> Vec<RoundEdge> {
        let mut out = vec![];
        for (i, e) in b.edges.iter().enumerate() {
            if !pick(e.curve.eval(0.5 * (e.t0 + e.t1))) {
                continue;
            }
            let (p0, p1) = (e.curve.eval(e.t0), e.curve.eval(e.t1));
            let path = match &e.curve {
                Curve::Line { .. } => EdgePath::Line { a: p0, b: p1 },
                Curve::Circle { c, x, y, .. } => EdgePath::Circle { c: *c, axis: x.cross(*y), start: p0, sweep: e.t1 - e.t0 },
                other => panic!("{other:?}"),
            };
            let mut sides = vec![];
            for f in &b.faces {
                for &c in f.loops.iter().flat_map(|&l| &b.loops[l].coedges) {
                    if b.coedges[c].edge == i {
                        let uv = f.surface.project(p0).uv;
                        sides.push((f.surface.normal(uv.x, uv.y) * if f.sense { 1.0 } else { -1.0 }, f.surface.clone(), b.coedges[c].fwd));
                    }
                }
            }
            let along = e.curve.deriv(e.t0) * (e.t1 - e.t0).signum() * if sides[0].2 { 1.0 } else { -1.0 };
            let into = sides[0].0.cross(along);
            let faces = EdgeFaces { n1: sides[0].0, n2: sides[1].0, f1: into, f2: V3::ZERO, convex: into.dot(sides[1].0) < 0.0 };
            out.push(RoundEdge { path, faces, surfs: [sides[0].1.clone(), sides[1].1.clone()], r, reach: [0.0; 2], tags: [0; 5].map(|_: u32| 100 + i as u32) });
        }
        out
    }

    /// Rounds the edges and checks that exactly the tool's volume came or went.
    fn round(b: &Body, edges: &[RoundEdge]) -> Result<Body, String> {
        let at = |p: V3| b.edges.iter().flat_map(|e| [e.v0, e.v1]).filter(|&v| b.vertices[v].p.distance(p) < 1e-7).count();
        let net = round_net(edges, 1e-7, &at, &mut || 99)?;
        assert!(net.flush);
        assert!(edge_surface_gap(&net.body) < 1e-9, "{}", edge_surface_gap(&net.body));
        let convex = edges[0].faces.convex;
        let out = boolean(b, &net.body, if convex { BoolOp::Subtract } else { BoolOp::Union })?;
        out.validate()?;
        assert!(edge_surface_gap(&out) < 1e-7);
        let (v0, v1, vt) = (volume(b), volume(&out), volume(&net.body));
        assert!(((v0 - v1).abs() - vt).abs() < 1e-8 * v0, "{v0} -> {v1}, tool {vt}");
        Ok(out)
    }

    fn count(b: &Body, kind: &str) -> usize {
        b.faces.iter().filter(|f| f.surface.name() == kind).count()
    }

    /// The area between a right angle and the arc of radius r in it, and how far its centroid
    /// lies from either side.
    fn fillet(r: f64) -> (f64, f64) {
        let area = r * r * (1.0 - PI / 4.0);
        (area, (r * r * r / 2.0 - PI * r * r / 4.0 * (r - 4.0 * r / (3.0 * PI))) / area)
    }

    #[test]
    fn a_block_rounded_all_over_is_a_box_grown_by_a_ball() {
        let t = &mut TagAllocator::default();
        let b = prim::block(V3::ZERO, V3::new(60.0, 40.0, 30.0), t, 1).unwrap();
        for r in [0.5, 5.0, 14.0] {
            let out = round(&b, &edges_of(&b, r, &|_| true)).unwrap();
            let (x, y, z) = (60.0 - 2.0 * r, 40.0 - 2.0 * r, 30.0 - 2.0 * r);
            let want = x * y * z + 2.0 * r * (x * y + y * z + z * x) + PI * r * r * (x + y + z) + 4.0 / 3.0 * PI * r.powi(3);
            assert!((volume(&out) - want).abs() < 1e-9 * want, "r {r}: {} vs {want}", volume(&out));
            assert_eq!((count(&out, "Ebene"), count(&out, "Zylinder"), count(&out, "Kugel")), (6, 12, 8), "r {r}");
        }
    }

    #[test]
    fn edges_round_a_face_meet_in_mitres() {
        let t = &mut TagAllocator::default();
        let b = prim::block(V3::ZERO, V3::new(60.0, 40.0, 30.0), t, 1).unwrap();
        for r in [1.0, 6.0, 19.0] {
            let out = round(&b, &edges_of(&b, r, &|p| p.z > 29.9)).unwrap();
            // the section along its centroid's path, a rectangle
            let (area, q) = fillet(r);
            let want = 72000.0 - area * (200.0 - 8.0 * q);
            assert!((volume(&out) - want).abs() < 1e-9 * want, "r {r}: {} vs {want}", volume(&out));
            assert_eq!((out.faces.len(), count(&out, "Zylinder")), (10, 4), "r {r}");
            // meshed along the rounds, mitres or not: 16 facets each, none across
            for f in (0..out.faces.len()).filter(|&f| out.faces[f].surface.name() == "Zylinder") {
                assert_eq!(crate::kernel::brep::tess::face_polygons(&out, f, &Default::default()).len(), 16, "r {r}");
            }
        }
        // two of the edges only: one mitre, two free ends flush with the sides
        let two = edges_of(&b, 6.0, &|p| p.z > 29.9 && (p.x < 0.1 || p.y < 0.1));
        let net = round_net(&two, 1e-7, &|_| 3, &mut || 99).unwrap();
        assert!(!net.flush);
        let out = boolean(&b, &net.body, BoolOp::Subtract).unwrap();
        let (area, q) = fillet(6.0);
        let want = 72000.0 - area * (100.0 - 2.0 * q);
        assert!((volume(&out) - want).abs() < 1e-9 * want, "{} vs {want}", volume(&out));
    }

    #[test]
    fn inner_edges_of_a_pocket_are_filled() {
        let t = &mut TagAllocator::default();
        let b = prim::block(V3::ZERO, V3::new(60.0, 40.0, 30.0), t, 1).unwrap();
        let p = prim::block(V3::new(10.0, 10.0, 15.0), V3::new(50.0, 30.0, 40.0), t, 2).unwrap();
        let b = boolean(&b, &p, BoolOp::Subtract).unwrap();
        let v = volume(&b);
        let inside = |p: V3| (9.9..50.1).contains(&p.x) && (9.9..30.1).contains(&p.y) && p.z > 14.9;
        let r = 4.0;
        let (area, q) = fillet(r);
        // the floor's four edges, mitred
        let out = round(&b, &edges_of(&b, r, &|p| inside(p) && p.z < 15.1)).unwrap();
        let want = v + area * (120.0 - 8.0 * q);
        assert!((volume(&out) - want).abs() < 1e-9 * want, "{} vs {want}", volume(&out));
        // with the four upright ones: ball corners below, free ends flush with the top
        let all = edges_of(&b, r, &|p| inside(p) && p.z < 29.9);
        assert_eq!(all.len(), 8);
        let net = round_net(&all, 1e-7, &|_| 3, &mut || 99).unwrap();
        let out = boolean(&b, &net.body, BoolOp::Union).unwrap();
        let want = v + area * (120.0 - 8.0 * r + 4.0 * (15.0 - r)) + 4.0 * (r.powi(3) - PI * r.powi(3) / 6.0);
        assert!((volume(&out) - want).abs() < 1e-9 * want, "{} vs {want}", volume(&out));
        assert_eq!(count(&out, "Kugel"), 4);
    }

    #[test]
    fn a_ring_of_lines_and_arcs_runs_through_smoothly() {
        let t = &mut TagAllocator::default();
        let b = prim::rounded_plate(&Frame::WORLD, 60.0, 40.0, 8.0, 20.0, t, 1).unwrap();
        let v = volume(&b);
        // 5: the tube is thicker than its ring (a spindle torus)
        for r in [2.0, 4.0, 5.0, 7.5] {
            let out = round(&b, &edges_of(&b, r, &|p| p.z > 19.9)).unwrap();
            let (area, q) = fillet(r);
            let want = v - area * (2.0 * (44.0 + 24.0) + TAU * (8.0 - q));
            assert!((volume(&out) - want).abs() < 1e-7 * want, "r {r}: {} vs {want}", volume(&out));
            assert_eq!(count(&out, "Torus"), 4, "r {r}");
        }
        assert!(round(&b, &edges_of(&b, 9.0, &|p| p.z > 19.9)).is_err());
    }

    #[test]
    fn corners_at_other_angles_take_the_ball_too() {
        // a triangular prism rounded all over: Steiner's formula for the inner prism grown by r
        let t = &mut TagAllocator::default();
        let (p, h, r) = ([V2::ZERO, V2::new(50.0, 0.0), V2::new(10.0, 30.0)], 25.0, 3.0);
        let b = prim::prism(&Frame::WORLD, &p, h, t, 1).unwrap();
        let out = round(&b, &edges_of(&b, r, &|_| true)).unwrap();
        let side = |k: usize| (p[(k + 1) % 3] - p[k]).length();
        let per: f64 = (0..3).map(side).sum();
        let area = 0.5 * (p[1] - p[0]).perp_dot(p[2] - p[0]);
        // the inner triangle is the outer one shrunk towards its incircle's centre
        let k = 1.0 - r * per / (2.0 * area);
        let (pi, ai, hi) = (per * k, area * k * k, h - 2.0 * r);
        // half the edges' lengths times their outer angles: right angles round both caps, a
        // whole turn over the three uprights
        let bend = 0.5 * (2.0 * pi * PI / 2.0 + hi * TAU);
        let want = ai * hi + (2.0 * ai + pi * hi) * r + bend * r * r + 4.0 / 3.0 * PI * r.powi(3);
        assert!((volume(&out) - want).abs() < 1e-9 * want, "{} vs {want}", volume(&out));
        // the six corners together are the whole ball
        let ball: f64 = (0..out.faces.len()).filter(|&f| out.faces[f].surface.name() == "Kugel").map(|f| face_area(&out, f)).sum();
        assert!((ball - 4.0 * PI * r * r).abs() < 1e-7 * ball, "{ball}");
        // its top edges alone: mitres at sharp and blunt angles
        let out = round(&b, &edges_of(&b, r, &|p| p.z > h - 0.1)).unwrap();
        assert_eq!(count(&out, "Zylinder"), 3);
    }

    #[test]
    fn what_does_not_fit_is_refused_with_its_place() {
        let t = &mut TagAllocator::default();
        let b = prim::block(V3::ZERO, V3::new(60.0, 40.0, 30.0), t, 1).unwrap();
        let mut mixed = edges_of(&b, 4.0, &|p| p.z > 29.9);
        mixed[0].r = 5.0;
        assert!(round(&b, &mixed).unwrap_err().contains("Radien"));
        assert!(round(&b, &edges_of(&b, 15.5, &|_| true)).unwrap_err().contains("zu kurz"));
        let out = round_net(&edges_of(&b, 4.0, &|_| true), 1e-7, &|_| 4, &mut || 99);
        assert!(out.unwrap_err().contains("drei Ebenen"));
    }
}
