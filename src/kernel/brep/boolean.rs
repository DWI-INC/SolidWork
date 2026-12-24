//! Booleans of exact bodies: union, subtraction and intersection computed on the faces' true
//! surfaces, giving a new exact body.
//!
//! 1. Every face of each body becomes a trimmed face (`ssi::TrimmedFace`, from its
//!    tessellation), and each face pair whose boxes meet is intersected (`ssi::face_face`):
//!    exact curves clipped to both faces, with their ends put on the edges they reach. Face
//!    pairs on the same surface (coincident faces) are noted instead.
//! 2. Each face is split by the curves that lie on it: its own edges, its intersection curves,
//!    and the edges of coincident faces of the other body. The curves are cut where they cross
//!    or end on each other (`ssi::split_at_crossings`), joined at their ends, and the regions
//!    they bound are traced in the face's (u, v) (always turning to the next edge clockwise, so
//!    each bounded region is walked counter-clockwise), with loops that touch nothing assigned
//!    as holes to the region around them.
//! 3. Each region is classified by a point inside it: inside or outside the other body, or on
//!    a coincident face of it (with the same or the opposite outward direction).
//! 4. The regions the operation keeps (those of the second body turned inside out for a
//!    subtraction) are sewn: equal end points become one vertex, equal pieces one edge with
//!    two coedges, and each region a face on its original surface with its original tag.
//!
//! The result is checked (`Body::validate`); any failure returns an error so the caller can
//! fall back to the polygon kernel.

use super::geom::{Curve, Surface, TessOptions};
use super::lumps::by_lumps;
use super::query::BodyTree;
use crate::kernel::bvh::TriangleTree;
use crate::kernel::csg::CPolygon;
use super::tess::face_polygons;
use super::topo::{project_run, Body};
use crate::kernel::math::*;
use crate::kernel::ssi::{analytic, build_graph, face_face, split_at_crossings, split_at_points, Analytic, EdgeGeom, FaceCurve, Field, GCurve, TrimmedFace};
use crate::kernel::triangulate::triangulate;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolOp {
    Union,
    Subtract,
    Intersect,
}

/// One body prepared for the boolean: its faces as trimmed faces, their boxes, the faces on
/// either side of each edge, and a containment tree.
struct Side<'a> {
    body: &'a Body,
    faces: Vec<Option<TrimmedFace>>,
    boxes: Vec<BBox>,
    /// the whole body's box and the largest chord sag of its faces
    bbox: BBox,
    slack: f64,
    edge_faces: Vec<Vec<usize>>,
    /// for each of them, whether the face runs along the edge's direction
    edge_ways: Vec<Vec<bool>>,
    /// the boxes of the edges' sample points
    edge_boxes: Vec<BBox>,
    /// how far each face's part of the mesh in `coarse` may lie from it
    sag: Vec<f64>,
    /// the faces meshed again with smaller steps (`refine_near`)
    fine_faces: Vec<bool>,
    /// containment: the face meshes, and a finer tessellation for points close to them
    coarse: TriangleTree,
    tri_face: Vec<u32>,
    fine: std::sync::OnceLock<BodyTree>,
    rel: f64,
}

fn bits(p: V3) -> (u64, u64, u64) {
    (p.x.to_bits(), p.y.to_bits(), p.z.to_bits())
}

/// The sample parameters of an edge, in its own direction (t0 → t1).
fn edge_params(b: &Body, e: usize, opt: &TessOptions) -> Vec<f64> {
    let ed = &b.edges[e];
    let mut s = ed.curve.samples(ed.t0, ed.t1, opt);
    if s.first() != Some(&ed.t0) && s.last() == Some(&ed.t0) {
        s.reverse();
    }
    s
}

/// The faces `ids` of a body, each as a trimmed face on its mesh with steps of `opt`, with the
/// mesh's box and polygons (in parallel).
fn mesh_faces(body: &Body, edge_faces: &[Vec<usize>], ids: &[usize], opt: &TessOptions) -> Vec<(Option<TrimmedFace>, BBox, Vec<CPolygon>)> {
    // which edges each sample point lies on (bit-identical with the tessellation)
    let mut on_edges: HashMap<(u64, u64, u64), Vec<usize>> = HashMap::new();
    let mut near = vec![false; body.faces.len()];
    ids.iter().for_each(|&f| near[f] = true);
    for e in 0..body.edges.len() {
        if !edge_faces[e].iter().any(|&f| near[f]) {
            continue;
        }
        for t in edge_params(body, e, opt) {
            let p = body.edge_point(e, t);
            let v = on_edges.entry(bits(p)).or_default();
            if !v.contains(&e) {
                v.push(e);
            }
        }
    }
    let build_face = |fi: usize| {
        let polys = face_polygons(body, fi, opt);
        let mut idx: HashMap<(u64, u64, u64), u32> = HashMap::new();
        let mut verts: Vec<V3> = vec![];
        let mut tris: Vec<[u32; 3]> = vec![];
        let mut bb = BBox::default();
        for p in &polys {
            let ids: Vec<u32> = p
                .v
                .iter()
                .map(|v| {
                    bb.add(v.p);
                    *idx.entry(bits(v.p)).or_insert_with(|| {
                        verts.push(v.p);
                        (verts.len() - 1) as u32
                    })
                })
                .collect();
            for k in 1..ids.len().saturating_sub(1) {
                if ids[0] != ids[k] && ids[k] != ids[k + 1] && ids[0] != ids[k + 1] {
                    tris.push([ids[0], ids[k], ids[k + 1]]);
                }
            }
        }
        let neighbor = |a: V3, b: V3| -> Option<Surface> {
            let (ea, eb) = (on_edges.get(&bits(a))?, on_edges.get(&bits(b))?);
            let e = *ea.iter().find(|e| eb.contains(e))?;
            let other = *edge_faces[e].iter().find(|&&g| g != fi).unwrap_or(&fi);
            Some(body.faces[other].surface.clone())
        };
        (TrimmedFace::new(body.faces[fi].surface.clone(), verts, tris, &neighbor), bb, polys)
    };
    crate::kernel::par_map(ids, |&fi| build_face(fi))
}

impl<'a> Side<'a> {
    fn new(body: &'a Body, opt: &TessOptions, rel: f64) -> Result<Side<'a>, String> {
        let mut edge_faces = vec![vec![]; body.edges.len()];
        let mut edge_ways = vec![vec![]; body.edges.len()];
        for (fi, f) in body.faces.iter().enumerate() {
            for &l in &f.loops {
                for &c in &body.loops[l].coedges {
                    edge_faces[body.coedges[c].edge].push(fi);
                    edge_ways[body.coedges[c].edge].push(body.coedges[c].fwd);
                }
            }
        }
        if edge_faces.iter().any(|v| v.len() != 2) {
            return Err("Körper ist nicht geschlossen".into());
        }
        let edge_boxes = (0..body.edges.len())
            .map(|e| {
                let mut bb = BBox::default();
                edge_params(body, e, opt).iter().for_each(|&t| bb.add(body.edge_point(e, t)));
                bb
            })
            .collect();
        let ids: Vec<usize> = (0..body.faces.len()).collect();
        let built = mesh_faces(body, &edge_faces, &ids, opt);
        // the face meshes together are a closed mesh of the body (neighbours sample their
        // shared edges alike): the coarse containment test
        let all: Vec<CPolygon> = built.iter().flat_map(|b| b.2.iter().cloned()).collect();
        let coarse = TriangleTree::from_polygons(&all);
        // the face of each of its triangles (fanned in polygon order)
        let tri_face: Vec<u32> = built.iter().enumerate().flat_map(|(fi, b)| b.2.iter().flat_map(move |p| std::iter::repeat_n(fi as u32, p.v.len().saturating_sub(2)))).collect();
        let (faces, boxes): (Vec<Option<TrimmedFace>>, Vec<BBox>) = built.into_iter().map(|b| (b.0, b.1)).unzip();
        let mut bbox = BBox::default();
        boxes.iter().filter(|b| !b.is_empty()).for_each(|b| {
            bbox.add(b.min);
            bbox.add(b.max);
        });
        let sag: Vec<f64> = faces.iter().map(|t| t.as_ref().map_or(0.0, |t| t.slack)).collect();
        let slack = sag.iter().copied().fold(0.0, f64::max);
        let fine_faces = vec![false; body.faces.len()];
        Ok(Side { body, faces, boxes, bbox, slack, edge_faces, edge_ways, edge_boxes, sag, fine_faces, coarse, tri_face, fine: std::sync::OnceLock::new(), rel })
    }

    /// Meshes the faces close to the box with the smaller steps of `opt`. The mesh for the
    /// containment test stays as it is.
    fn refine_near(&mut self, near: &BBox, opt: &TessOptions) {
        let ids: Vec<usize> = (0..self.faces.len()).filter(|&f| self.faces[f].is_none() || self.boxes[f].intersects(near, 2.0 * self.sag[f])).collect();
        for (&f, (face, bb, _)) in ids.iter().zip(mesh_faces(self.body, &self.edge_faces, &ids, opt)) {
            if face.is_some() {
                self.faces[f] = face;
                self.boxes[f].add(bb.min);
                self.boxes[f].add(bb.max);
                self.fine_faces[f] = true;
            }
        }
    }

    /// Whether p is inside the body: on the coarse face meshes when p is clear of them by
    /// more than their sag, else on a finer tessellation (built the first time it is needed).
    fn contains(&self, p: V3) -> bool {
        // the largest sag of the faces whose (sag-padded) box holds p: only they can lie
        // closer to p than their mesh does
        let near_sag = self
            .sag
            .iter()
            .copied()
            .zip(&self.boxes)
            .filter(|(sl, b)| b.intersects(&BBox { min: p, max: p }, 2.0 * sl))
            .map(|(sl, _)| sl)
            .fold(0.0, f64::max);
        let nearest = self.coarse.closest(p);
        let clear = near_sag == 0.0 || nearest.is_none_or(|q| q.2 > 2.0 * near_sag + 1e-9 * (1.0 + p.length()));
        if clear {
            return self.coarse.contains(p);
        }
        // close to the mesh: on the exact surface of the face nearest, when p projects inside
        // it, the side follows from its outward normal
        if let Some((_, ti, _)) = nearest {
            let f = self.tri_face.get(ti).copied().unwrap_or(u32::MAX) as usize;
            if let (Some(face), Some(Some(tf))) = (self.body.faces.get(f), self.faces.get(f)) {
                let uv = face.surface.project(p).uv;
                let q = face.surface.eval(uv.x, uv.y);
                let gap = (p - q).length();
                if gap > 1e-9 * (1.0 + p.length()) && tf.contains(q) {
                    return (p - q).dot(self.outward(f, q)) < 0.0;
                }
            }
        }
        self.fine.get_or_init(|| BodyTree::new(self.body, self.rel)).contains(p)
    }

    /// The outward normal of face f at a point of it.
    fn outward(&self, f: usize, p: V3) -> V3 {
        let face = &self.body.faces[f];
        let uv = face.surface.project(p).uv;
        face.surface.normal(uv.x, uv.y) * if face.sense { 1.0 } else { -1.0 }
    }

    /// The face across edge e from face f.
    fn across(&self, e: usize, f: usize) -> usize {
        *self.edge_faces[e].iter().find(|&&g| g != f).unwrap_or(&f)
    }
}

/// An edge of a body as a graph curve (in the edge's direction).
fn edge_curve_of(b: &Body, e: usize, opt: &TessOptions) -> GCurve {
    let ed = &b.edges[e];
    let pts: Vec<V3> = edge_params(b, e, opt).iter().map(|&t| b.edge_point(e, t)).collect();
    let (a, z) = (ed.curve.eval(ed.t0), ed.curve.eval(ed.t1));
    let geom = match &ed.curve {
        Curve::Line { .. } => Some(EdgeGeom::Line { a, b: z }),
        Curve::Circle { c, x, y, r } => Some(EdgeGeom::Circle { c: *c, x: *x, y: *y, r: *r, t0: ed.t0, t1: ed.t1 }),
        Curve::Ellipse { c, x, y, a, b } => Some(EdgeGeom::Ellipse { c: *c, x: *x, y: *y, a: *a, b: *b, t0: ed.t0, t1: ed.t1 }),
        Curve::Nurbs(n) => Some(EdgeGeom::Spline { curve: n.clone(), err: 0.0 }),
        Curve::Poly { .. } => None,
    };
    let span = match &ed.curve {
        Curve::Nurbs(n) => {
            let (d0, d1) = n.domain();
            ((ed.t0 - d0) / (d1 - d0), (ed.t1 - d0) / (d1 - d0))
        }
        _ => (0.0, 1.0),
    };
    let closed = ed.v0 == ed.v1 && pts.len() > 2;
    let mut pts = pts;
    if closed {
        let first = pts[0];
        if pts.last() != Some(&first) {
            pts.push(first);
        }
    }
    GCurve { pts, geom, span, on: None, closed }
}

/// A piece of curve as an edge curve with its parameter range, running from its first point
/// to its last (or the other way round when `reversed` comes back true).
fn to_curve(c: &GCurve, pa: V3, pb: V3) -> (Curve, f64, f64) {
    match &c.geom {
        Some(EdgeGeom::Line { .. }) => {
            let (a, b) = (pa, pb);
            let d = b - a;
            (Curve::Line { p: a, d: safe_norm(d, V3::X) }, 0.0, d.length())
        }
        Some(EdgeGeom::Circle { c: o, x, y, r, t0, t1 }) => {
            let (a, b) = (angle_at(pa, *o, *x, *y, t0 + (t1 - t0) * c.span.0), angle_at(pb, *o, *x, *y, t0 + (t1 - t0) * c.span.1));
            (Curve::Circle { c: *o, x: *x, y: *y, r: *r }, a, b)
        }
        Some(EdgeGeom::Ellipse { c: o, x, y, a: ea, b: eb, t0, t1 }) => {
            // the eccentric angle: scale the axes to a circle first
            let ecc = |p: V3, near: f64| {
                let d = p - *o;
                let t = (d.dot(*y) / eb).atan2(d.dot(*x) / ea);
                t + std::f64::consts::TAU * ((near - t) / std::f64::consts::TAU).round()
            };
            let (a, b) = (ecc(pa, t0 + (t1 - t0) * c.span.0), ecc(pb, t0 + (t1 - t0) * c.span.1));
            (Curve::Ellipse { c: *o, x: *x, y: *y, a: *ea, b: *eb }, a, b)
        }
        Some(g @ EdgeGeom::Spline { curve, .. }) => {
            let (d0, d1) = curve.domain();
            let (s0, s1) = (g.param_near(pa, c.span.0).clamp(0.0, 1.0), g.param_near(pb, c.span.1).clamp(0.0, 1.0));
            (Curve::Nurbs(curve.clone()), d0 + (d1 - d0) * s0, d0 + (d1 - d0) * s1)
        }
        None => {
            let mut pts = c.pts.clone();
            pts[0] = pa;
            *pts.last_mut().unwrap() = pb;
            (Curve::Poly { pts }, 0.0, (c.pts.len() - 1) as f64)
        }
    }
}

/// The angle of p about a circle's centre, in the turn nearest `near`.
fn angle_at(p: V3, o: V3, x: V3, y: V3, near: f64) -> f64 {
    let d = p - o;
    let t = d.dot(y).atan2(d.dot(x));
    t + std::f64::consts::TAU * ((near - t) / std::f64::consts::TAU).round()
}

/// The second surface through an edge on `own`: `across`, unless that is the same surface (a
/// seam, or a coincident face's edge lying on this face), which pins nothing down; then the
/// plane through the edge holding the surface normal (a line) or the edge's own plane (a
/// circle or ellipse).
fn seam_safe(own: &Surface, across: &Surface, c: &GCurve) -> Surface {
    if !matches!(analytic(&Field::of(own), &Field::of(across)), Analytic::Coincident) {
        return across.clone();
    }
    match &c.geom {
        Some(EdgeGeom::Line { a, b }) => {
            let m = (*a + *b) * 0.5;
            let uv = own.project(m).uv;
            let n = own.normal(uv.x, uv.y);
            let d = safe_norm(*b - *a, V3::X);
            Surface::Plane { o: m, x: d, y: safe_norm(n - d * n.dot(d), V3::Z) }
        }
        Some(EdgeGeom::Circle { c: o, x, y, .. }) | Some(EdgeGeom::Ellipse { c: o, x, y, .. }) => Surface::Plane { o: *o, x: safe_norm(*x, V3::X), y: safe_norm(*y, V3::Y) },
        _ => across.clone(),
    }
}

/// The distance from p to a curve piece: to its exact geometry over its span when it has one.
fn dist_to(c: &GCurve, p: V3) -> f64 {
    let poly = c.pts.windows(2).map(|w| closest_on_segment(p, w[0], w[1]).0.distance(p)).fold(f64::INFINITY, f64::min);
    let Some(g) = &c.geom else { return poly };
    // start from the nearest sample's place along the span
    let n = c.pts.len();
    let k = (0..n).min_by(|&a, &b| c.pts[a].distance(p).total_cmp(&c.pts[b].distance(p))).unwrap_or(0);
    let f = k as f64 / (n - 1).max(1) as f64;
    let (s0, s1) = c.span;
    let s = g.param_near(p, s0 + (s1 - s0) * f);
    if (s - s0) * (s - s1) > 1e-12 {
        return poly; // beyond the piece's ends
    }
    g.at(s).distance(p).min(poly)
}

/// Where a region of a face lies against the other body.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Where {
    In,
    Out,
    /// on a coincident face of the other body; true when the outward directions agree
    On(bool),
}

/// A region of a split face: its loops as (piece, forward), the outer loop first.
struct Region {
    loops: Vec<Vec<(usize, bool)>>,
    inside: V3,
    at: Where,
}

pub(super) fn shoelace(p: &[V2]) -> f64 {
    let n = p.len();
    (0..n).map(|i| p[i].perp_dot(p[(i + 1) % n])).sum::<f64>() * 0.5
}

pub(super) fn point_in(p: V2, poly: &[V2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y) {
            inside = !inside;
        }
    }
    inside
}

/// Everything a face is split with, and the pieces it splits into.
struct FaceWork {
    curves: Vec<GCurve>,
    surfs: Vec<Surface>,
    /// how many of `curves` are the face's own edges (the rest follow)
    own: usize,
    /// index where the other body's edges lying on the face start
    foreign: usize,
}

struct Ctx<'a> {
    sides: [Side<'a>; 2],
    opt: TessOptions,
    /// the steps of the faces meshed again
    fine: TessOptions,
    tol: f64,
    vtol: f64,
    curves: Vec<(usize, usize, FaceCurve)>,
    coincident: Vec<(usize, usize)>,
}

impl<'a> Ctx<'a> {
    /// The steps face f of side s is meshed with.
    fn steps(&self, s: usize, f: usize) -> &TessOptions {
        if self.sides[s].fine_faces[f] {
            &self.fine
        } else {
            &self.opt
        }
    }

    /// The curves lying on face f of side s.
    fn work(&self, s: usize, f: usize) -> FaceWork {
        let side = &self.sides[s];
        let other = &self.sides[1 - s];
        let face = &side.body.faces[f];
        let opt = self.steps(s, f);
        let mut surfs = vec![face.surface.clone()];
        let mut curves = vec![];
        let mut seen = vec![];
        for &l in &face.loops {
            for &c in &side.body.loops[l].coedges {
                let e = side.body.coedges[c].edge;
                if seen.contains(&e) {
                    continue; // a seam edge used twice by the face
                }
                seen.push(e);
                let mut g = edge_curve_of(side.body, e, opt);
                surfs.push(seam_safe(&face.surface, &side.body.faces[side.across(e, f)].surface, &g));
                g.on = Some([0, surfs.len() - 1]);
                curves.push(g);
            }
        }
        let own = curves.len();
        for (i, j, fc) in &self.curves {
            let (mine, theirs) = if s == 0 { (*i, *j) } else { (*j, *i) };
            if mine != f || fc.pts.len() < 2 {
                continue;
            }
            surfs.push(other.body.faces[theirs].surface.clone());
            curves.push(GCurve { pts: fc.pts.clone(), geom: fc.geom.clone(), span: (0.0, 1.0), on: Some([0, surfs.len() - 1]), closed: fc.closed });
        }
        let foreign = curves.len();
        // an edge between two faces of the other body that both lie on this face (a seam of a
        // revolved face, say) comes once
        let mut theirs_seen: Vec<usize> = vec![];
        for &(i, j) in &self.coincident {
            let (mine, theirs) = if s == 0 { (i, j) } else { (j, i) };
            if mine != f {
                continue;
            }
            let ob = other.body;
            for &l in &ob.faces[theirs].loops {
                for &c in &ob.loops[l].coedges {
                    let e = ob.coedges[c].edge;
                    if theirs_seen.contains(&e) {
                        continue;
                    }
                    theirs_seen.push(e);
                    let mut g = edge_curve_of(ob, e, opt);
                    surfs.push(seam_safe(&face.surface, &ob.faces[other.across(e, theirs)].surface, &g));
                    g.on = Some([0, surfs.len() - 1]);
                    curves.push(g);
                }
            }
        }
        for (e, across) in self.edges_through(s, f) {
            let g = edge_curve_of(other.body, e, opt);
            surfs.push(across);
            curves.push(GCurve { on: Some([0, surfs.len() - 1]), ..g });
        }
        FaceWork { curves, surfs, own, foreign }
    }

    /// The edges of the other body that lie on the surface of face f of side s with their two
    /// faces going off to either side of it, each with the surface of the steeper of the two.
    /// There the other body's boundary passes through f along the rim of its faces, which
    /// `face_face` leaves out as a mere touch (a hole centred on the edge of a plate, say: the
    /// seams of its wall lie in the plate's side).
    fn edges_through(&self, s: usize, f: usize) -> Vec<(usize, Surface)> {
        let (side, other) = (&self.sides[s], &self.sides[1 - s]);
        let (Some(tf), fbox) = (&side.faces[f], &side.boxes[f]) else { return vec![] };
        let reach = tf.slack + self.tol;
        if !other.bbox.intersects(fbox, reach + other.slack) {
            return vec![];
        }
        let lies_on = |j: usize| self.coincident.contains(&if s == 0 { (f, j) } else { (j, f) });
        let mut out = vec![];
        for (e, ed) in other.body.edges.iter().enumerate() {
            if !other.edge_boxes[e].intersects(fbox, reach) {
                continue;
            }
            let at = |k: f64| ed.curve.eval(ed.t0 + (ed.t1 - ed.t0) * k);
            if [0.0, 1.0, 0.5, 0.25, 0.75].iter().any(|&k| tf.field.value(at(k)).abs() > self.tol) || other.edge_faces[e].iter().any(|&j| lies_on(j)) {
                continue;
            }
            // how steeply each of the edge's faces leaves the surface, and to which side
            let (m, t) = (at(0.5), safe_norm(at(0.5 + 1e-4) - at(0.5 - 1e-4), V3::X));
            let n = side.outward(f, m);
            let rise: Vec<f64> = other.edge_faces[e].iter().zip(&other.edge_ways[e]).map(|(&j, &fwd)| other.outward(j, m).cross(if fwd { t } else { -t }).dot(n)).collect();
            if rise.len() == 2 && rise[0] * rise[1] < -1e-9 {
                let j = other.edge_faces[e][usize::from(rise[1].abs() > rise[0].abs())];
                out.push((e, other.body.faces[j].surface.clone()));
            }
        }
        out
    }

    /// Splits face f of side s into regions; their pieces go into `pieces`.
    fn regions(&self, s: usize, f: usize, pieces: &mut Vec<GCurve>) -> Result<Vec<Region>, String> {
        let side = &self.sides[s];
        let other = &self.sides[1 - s];
        let face = &side.body.faces[f];
        let w = self.work(s, f);
        // a face nothing crosses or lies on, away from the other body, is outside it whole
        // (against the other body's whole box: a face can lie inside it far from its faces)
        let far = w.curves.len() == w.own && !other.bbox.intersects(&side.boxes[f], other.slack + self.tol);
        // tag each curve with its origin so pieces of the other face's edges that lie along
        // this face's own edges can be dropped
        // edges of coincident faces that run along this face's own edges add nothing: drop
        // them before splitting (measured on the exact curves, not their chords)
        let own: Vec<GCurve> = w.curves[..w.own].to_vec();
        let near_own = |p: V3| own.iter().any(|c| dist_to(c, p) <= self.tol * 10.0);
        let along_own = |c: &GCurve| [0.0, 0.25, 0.5, 0.75, 1.0].iter().all(|&t| near_own(c.at(t)));
        let mut curves = vec![];
        let mut kind: Vec<u8> = vec![];
        // … and those partly along them are cut at this face's vertices on them first, so
        // that no part of them overlaps an own edge (overlapping curves cross everywhere)
        let own_ends: Vec<V3> = own.iter().flat_map(|c| [c.first(), c.last()]).collect();
        for (k, c) in w.curves.iter().enumerate() {
            let o = if k < w.own { 0 } else if k < w.foreign { 1 } else { 2 };
            if o == 2 {
                if along_own(c) {
                    continue;
                }
                let on_own = |t: f64| near_own(c.at(t));
                if [0.0, 0.25, 0.5, 0.75, 1.0].iter().any(|&t| on_own(t)) {
                    let near: Vec<V3> = own_ends.iter().copied().filter(|&p| dist_to(c, p) <= self.tol * 10.0).collect();
                    for piece in split_at_points(c, &near, self.tol * 10.0) {
                        if !along_own(&piece) {
                            curves.push(piece);
                            kind.push(o);
                        }
                    }
                    continue;
                }
            }
            curves.push(c.clone());
            kind.push(o);
        }
        let mut tagged: Vec<GCurve> = vec![];
        let mut origin: Vec<u8> = vec![];
        if curves.len() == w.own {
            tagged = curves;
            origin = vec![0; tagged.len()];
        } else {
            // split, remembering which group each piece came from by its surfaces
            let marks: Vec<[usize; 2]> = curves.iter().map(|c| c.on.unwrap()).collect();
            for p in split_at_crossings(curves, &w.surfs, self.tol) {
                let k = marks.iter().position(|m| Some(*m) == p.on).unwrap_or(0);
                origin.push(kind[k]);
                tagged.push(p);
            }
        }
        // pieces of coincident faces' edges that run partly along this face's own edges
        let mut keep: Vec<GCurve> = vec![];
        for (c, o) in tagged.into_iter().zip(origin) {
            if c.pts.len() < 2 || (!c.closed && c.first().distance(c.last()) <= self.vtol && c.pts.len() <= 2) {
                continue;
            }
            if o == 2 && near_own(c.mid()) {
                continue;
            }
            keep.push(c);
        }
        let mut g = build_graph(keep, self.vtol);
        // pieces shorter than the tolerance (a cut a hair from a corner) join their ends
        let mut root: Vec<usize> = (0..g.verts.len()).collect();
        fn find(r: &mut [usize], mut x: usize) -> usize {
            while r[x] != x {
                r[x] = r[r[x]];
                x = r[x];
            }
            x
        }
        let tiny = |c: &GCurve| !c.closed && c.pts.windows(2).map(|w| w[0].distance(w[1])).sum::<f64>() <= self.tol * 10.0;
        let mut merged = false;
        for (a, b, c) in &g.edges {
            if a != b && tiny(c) {
                let (ra, rb) = (find(&mut root, *a), find(&mut root, *b));
                if ra != rb {
                    root[rb] = ra;
                    merged = true;
                }
            }
        }
        if merged {
            let edges = std::mem::take(&mut g.edges);
            for (a, b, c) in edges {
                let (ra, rb) = (find(&mut root, a), find(&mut root, b));
                if ra == rb && tiny(&c) {
                    continue;
                }
                g.edges.push((ra, rb, c));
            }
        }
        // prune dangling pieces
        loop {
            let mut deg = vec![0usize; g.verts.len()];
            for (a, b, _) in &g.edges {
                deg[*a] += 1;
                deg[*b] += 1;
            }
            let before = g.edges.len();
            g.edges.retain(|(a, b, _)| deg[*a] > 1 && deg[*b] > 1);
            if g.edges.len() == before {
                break;
            }
        }
        if g.edges.is_empty() {
            return Err(format!("Fläche {f} hat keine Begrenzung mehr"));
        }
        // the pieces in (u, v)
        let surf = &face.surface;
        let uv: Vec<Vec<V2>> = g.edges.iter().map(|(_, _, c)| project_run(surf, &c.pts, face.hint)).collect();
        let base = pieces.len();
        for (_, _, c) in &g.edges {
            pieces.push(c.clone());
        }
        // half-edges: 2k runs along piece k, 2k + 1 against it
        let nh = 2 * g.edges.len();
        let start = |h: usize| if h % 2 == 0 { g.edges[h / 2].0 } else { g.edges[h / 2].1 };
        let end = |h: usize| if h % 2 == 0 { g.edges[h / 2].1 } else { g.edges[h / 2].0 };
        let dir = |h: usize| -> f64 {
            let p = &uv[h / 2];
            let (a, b) = if h % 2 == 0 {
                (p[0], *p.iter().skip(1).find(|q| (**q - p[0]).length() > 1e-12).unwrap_or(&p[p.len() - 1]))
            } else {
                let l = p[p.len() - 1];
                (l, *p.iter().rev().skip(1).find(|q| (**q - l).length() > 1e-12).unwrap_or(&p[0]))
            };
            (b - a).y.atan2((b - a).x)
        };
        let mut around: HashMap<usize, Vec<(f64, usize)>> = HashMap::new();
        for h in 0..nh {
            around.entry(start(h)).or_default().push((dir(h), h));
        }
        for v in around.values_mut() {
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        let next = |h: usize| -> usize {
            let tw = h ^ 1;
            let list = &around[&end(h)];
            let i = list.iter().position(|x| x.1 == tw).expect("twin");
            list[(i + list.len() - 1) % list.len()].1
        };
        let mut used = vec![false; nh];
        let mut cycles: Vec<(Vec<usize>, Vec<V2>, f64)> = vec![];
        for h0 in 0..nh {
            if used[h0] {
                continue;
            }
            let mut cyc = vec![];
            let mut h = h0;
            let mut guard = 0;
            while !used[h] {
                used[h] = true;
                cyc.push(h);
                h = next(h);
                guard += 1;
                if guard > nh + 1 {
                    return Err("Umlauf schließt nicht".into());
                }
            }
            if h != h0 {
                return Err("Umlauf schließt nicht".into());
            }
            let mut poly: Vec<V2> = vec![];
            for &h in &cyc {
                let p = &uv[h / 2];
                if h % 2 == 0 {
                    poly.extend(&p[..p.len() - 1]);
                } else {
                    poly.extend(p.iter().rev().take(p.len() - 1));
                }
            }
            let a = shoelace(&poly);
            cycles.push((cyc, poly, a));
        }
        // the face's own domain, to drop regions outside it
        let dom: Vec<Vec<V2>> = face.loops.iter().map(|&l| side.body.loop_uv(f, l, self.steps(s, f)).into_iter().map(|q| q.0).collect()).collect();
        let in_domain = |p: V2| {
            let mut k = 0;
            for l in &dom {
                if point_in(p, l) {
                    k += 1;
                }
            }
            k % 2 == 1
        };
        let pos: Vec<usize> = (0..cycles.len()).filter(|&i| cycles[i].2 > 0.0).collect();
        let neg: Vec<usize> = (0..cycles.len()).filter(|&i| cycles[i].2 <= 0.0).collect();
        // holes: negative cycles inside a positive one that shares no vertex with them
        let mut holes: HashMap<usize, Vec<usize>> = HashMap::new();
        for &n in &neg {
            let verts: Vec<usize> = cycles[n].0.iter().map(|&h| start(h)).collect();
            let probe = {
                let p = &cycles[n].1;
                (p[0] + p[1 % p.len()]) * 0.5
            };
            let mut best: Option<(f64, usize)> = None;
            for &q in &pos {
                if cycles[q].0.iter().any(|&h| verts.contains(&start(h))) {
                    continue;
                }
                if point_in(probe, &cycles[q].1) && best.is_none_or(|b| cycles[q].2 < b.0) {
                    best = Some((cycles[q].2, q));
                }
            }
            if let Some((_, q)) = best {
                holes.entry(q).or_default().push(n);
            }
        }
        let fields: Vec<(usize, &TrimmedFace)> = self
            .coincident
            .iter()
            .filter_map(|&(i, j)| {
                let (mine, theirs) = if s == 0 { (i, j) } else { (j, i) };
                (mine == f).then_some(theirs).and_then(|t| other.faces[t].as_ref().map(|tf| (t, tf)))
            })
            .collect();
        let mut out = vec![];
        let to_loop = |cyc: &[usize]| cyc.iter().map(|&h| (base + h / 2, h % 2 == 0)).collect::<Vec<_>>();
        if far && pos.len() == 1 {
            let q = pos[0];
            let mut loops = vec![to_loop(&cycles[q].0)];
            for &n in holes.get(&q).into_iter().flatten() {
                loops.push(to_loop(&cycles[n].0));
            }
            return Ok(vec![Region { loops, inside: surf.eval(face.hint.x, face.hint.y), at: Where::Out }]);
        }
        for &q in &pos {
            let hs = holes.get(&q).cloned().unwrap_or_default();
            let outer = &cycles[q].1;
            let hole_polys: Vec<Vec<V2>> = hs.iter().map(|&n| cycles[n].1.clone()).collect();
            let Some(c) = interior_point(outer, &hole_polys) else {
                continue;
            };
            if !in_domain(c) {
                continue;
            }
            let p = surf.eval(c.x, c.y);
            let n_mine = side.outward(f, p);
            let at = match fields.iter().find(|(_, tf)| tf.contains(p)) {
                Some((t, _)) => Where::On(other.outward(*t, p).dot(n_mine) > 0.0),
                None => {
                    if other.contains(p) {
                        Where::In
                    } else {
                        Where::Out
                    }
                }
            };
            let mut loops = vec![to_loop(&cycles[q].0)];
            for &n in &hs {
                loops.push(to_loop(&cycles[n].0));
            }
            out.push(Region { loops, inside: p, at });
        }
        Ok(out)
    }
}

/// A point well inside the polygon with holes: the middle of the widest inside stretch of a
/// few horizontal scanlines (crossings sorted, inside between each odd and even one), the
/// centroid of its largest triangle when no scanline finds one. Linear in the points where
/// triangulating a face with many holes is not.
pub(super) fn interior_point(outer: &[V2], holes: &[Vec<V2>]) -> Option<V2> {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    outer.iter().for_each(|p| {
        lo = lo.min(p.y);
        hi = hi.max(p.y);
    });
    if lo < hi {
        let mut best: Option<(f64, V2)> = None;
        let mut xs: Vec<f64> = vec![];
        // fractions off the simple ones, so a scanline rarely meets a vertex exactly
        for frac in [0.5013, 0.2511, 0.7509, 0.1257, 0.3761, 0.6263, 0.8759] {
            let y = lo + (hi - lo) * frac;
            xs.clear();
            for ring in std::iter::once(outer).chain(holes.iter().map(|h| h.as_slice())) {
                for i in 0..ring.len() {
                    let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                    if (a.y <= y) != (b.y <= y) {
                        xs.push(a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x));
                    }
                }
            }
            if xs.len() % 2 == 1 {
                continue;
            }
            xs.sort_by(f64::total_cmp);
            for k in (0..xs.len()).step_by(2) {
                let w = xs[k + 1] - xs[k];
                if best.is_none_or(|b| w > b.0) {
                    best = Some((w, V2::new(0.5 * (xs[k] + xs[k + 1]), y)));
                }
            }
        }
        if let Some((w, p)) = best {
            if w > 1e-9 * (hi - lo) {
                return Some(p);
            }
        }
    }
    let all: Vec<V2> = outer.iter().chain(holes.iter().flatten()).copied().collect();
    let tris = triangulate(outer, holes);
    let best = tris.iter().max_by(|a, b| {
        let ar = |t: &&[usize; 3]| (all[t[1]] - all[t[0]]).perp_dot(all[t[2]] - all[t[0]]).abs();
        ar(a).total_cmp(&ar(b))
    })?;
    Some((all[best[0]] + all[best[1]] + all[best[2]]) / 3.0)
}

/// Whether the operation keeps a region of side s, and whether it is turned inside out.
fn keeps(op: BoolOp, s: usize, at: Where) -> Option<bool> {
    match (op, s, at) {
        (BoolOp::Union, _, Where::Out) => Some(false),
        (BoolOp::Union, 0, Where::On(true)) => Some(false),
        (BoolOp::Intersect, _, Where::In) => Some(false),
        (BoolOp::Intersect, 0, Where::On(true)) => Some(false),
        (BoolOp::Subtract, 0, Where::Out) => Some(false),
        (BoolOp::Subtract, 0, Where::On(false)) => Some(false),
        (BoolOp::Subtract, 1, Where::In) => Some(true),
        _ => None,
    }
}

/// The boolean `a op b` of two closed bodies. Solids of a body that touch or lie in one another
/// are treated one by one and stay solids of their own (`brep::lumps`).
pub fn boolean(a: &Body, b: &Body, op: BoolOp) -> Result<Body, String> {
    a.validate()?;
    b.validate()?;
    let out = match by_lumps(a, b, op)? {
        Some(out) => out,
        None => simple(a, b, op)?,
    };
    if out.faces.is_empty() {
        return Err("Ergebnis ist leer".into());
    }
    Ok(out)
}

/// The boolean of two valid bodies whose solids are apart from one another; empty when nothing
/// is left.
pub(super) fn simple(a: &Body, b: &Body, op: BoolOp) -> Result<Body, String> {
    // the scale of the tolerances: vertices and edge samples are close enough (faces bulging
    // past their edges change it by little; `query::bbox` samples every face at 1° instead)
    let rough = |b: &Body| {
        let mut bb = BBox::default();
        b.vertices.iter().for_each(|v| bb.add(v.p));
        for e in &b.edges {
            for t in e.curve.samples(e.t0, e.t1, &TessOptions::default()) {
                bb.add(e.curve.eval(t));
            }
        }
        bb
    };
    let (ba, bb) = (rough(a), rough(b));
    let mut both = ba;
    both.add(bb.min);
    both.add(bb.max);
    let scale = both.diagonal().max(1e-9);
    let steps = |n: f64| TessOptions::with_chord(2e-3 * scale, std::f64::consts::TAU / n);
    let (opt, fine) = (steps(48.0), steps(192.0));
    let sides = [Side::new(a, &opt, 1e-4)?, Side::new(b, &opt, 1e-4)?];
    let tol = 1e-6 * (1.0 + scale);
    let mut ctx = Ctx { sides, opt, tol, fine, vtol: 1e-7 * (1.0 + scale), curves: vec![], coincident: vec![] };
    // curve ends are looked for within the chord error of the faces' meshes: too far where a
    // wall is no higher than that (copper let 0.01 mm into a board), so such a pair is refused
    // and done again with a sixteenth of the error on the faces where the bodies meet
    combine(&mut ctx, op).or_else(|e| {
        let boxes = [ctx.sides[0].bbox, ctx.sides[1].bbox];
        let reach = ctx.sides[0].slack.max(ctx.sides[1].slack) + tol;
        for s in 0..2 {
            let o = boxes[1 - s];
            let pad = V3::splat(reach);
            ctx.sides[s].refine_near(&BBox { min: o.min - pad, max: o.max + pad }, &fine);
        }
        combine(&mut ctx, op).map_err(|_| e)
    })
}

/// The boolean of the two bodies prepared in `ctx`.
fn combine(ctx: &mut Ctx, op: BoolOp) -> Result<Body, String> {
    ctx.curves.clear();
    ctx.coincident.clear();
    let (a, b, tol) = (ctx.sides[0].body, ctx.sides[1].body, ctx.tol);
    for side in &ctx.sides {
        if let Some(f) = side.faces.iter().position(|f| f.is_none()) {
            return Err(format!("Fläche {f} ohne Netz"));
        }
    }
    // the face pairs whose boxes meet, then their curves (in parallel, in pair order)
    let mut pairs = vec![];
    for i in 0..a.faces.len() {
        let fa = ctx.sides[0].faces[i].as_ref().unwrap();
        for j in 0..b.faces.len() {
            let fb = ctx.sides[1].faces[j].as_ref().unwrap();
            if !ctx.sides[0].boxes[i].intersects(&ctx.sides[1].boxes[j], fa.slack + fb.slack + tol) {
                continue;
            }
            match analytic(&Field::of(&a.faces[i].surface), &Field::of(&b.faces[j].surface)) {
                Analytic::Empty => continue,
                Analytic::Coincident => {
                    ctx.coincident.push((i, j));
                    continue;
                }
                _ => {}
            }
            pairs.push((i, j));
        }
    }
    let found: Vec<Vec<_>> = {
        let s = &ctx.sides;
        crate::kernel::par_map(&pairs, |&(i, j)| face_face(s[0].faces[i].as_ref().unwrap(), s[1].faces[j].as_ref().unwrap(), tol))
    };
    for (&(i, j), cs) in pairs.iter().zip(found) {
        for c in cs {
            ctx.curves.push((i, j, c));
        }
    }
    // split, classify and choose
    // each face on its own (in parallel), with its own pieces; joined in face order after
    let mut pieces: Vec<GCurve> = vec![];
    let mut chosen: Vec<(usize, usize, Region, bool)> = vec![];
    let jobs: Vec<(usize, usize)> = (0..2).flat_map(|s| (0..ctx.sides[s].body.faces.len()).map(move |f| (s, f))).collect();
    let done = crate::kernel::par_map(&jobs, |&(s, f)| {
        let mut own = vec![];
        ctx.regions(s, f, &mut own).map(|rs| (rs, own))
    });
    for (&(s, f), res) in jobs.iter().zip(done) {
        let (rs, own) = res?;
        let base = pieces.len();
        pieces.extend(own);
        for mut r in rs {
            if let Some(flip) = keeps(op, s, r.at) {
                for lp in &mut r.loops {
                    lp.iter_mut().for_each(|x| x.0 += base);
                }
                chosen.push((s, f, r, flip));
            }
        }
    }
    // a piece one face keeps whole may be cut on the face across it (where that face's own
    // edges meet it): cut every kept piece at the ends of the others lying on it, so both
    // faces share the same edges
    {
        let used: Vec<usize> = {
            let mut u: Vec<usize> = chosen.iter().flat_map(|(_, _, r, _)| r.loops.iter().flatten().map(|x| x.0)).collect();
            u.sort_unstable();
            u.dedup();
            u
        };
        let ends: Vec<V3> = used.iter().flat_map(|&k| [pieces[k].first(), pieces[k].last()]).collect();
        let mut grid: HashMap<(i64, i64, i64), Vec<V3>> = HashMap::new();
        let cell = ctx.tol * 1e3;
        let key = |p: V3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
        for &p in &ends {
            grid.entry(key(p)).or_default().push(p);
        }
        let mut split: HashMap<usize, Vec<usize>> = HashMap::new();
        for &k in &used {
            let c = &pieces[k];
            // candidates: ends near the piece's samples (a cell is far larger than the sag
            // between samples for short pieces; long ones are checked against every end)
            let mut near: Vec<V3> = vec![];
            let long = c.pts.windows(2).any(|w| w[0].distance(w[1]) > cell * 0.5);
            if long {
                let mut bb = BBox::default();
                c.pts.iter().for_each(|p| bb.add(*p));
                near = ends.iter().copied().filter(|p| bb.intersects(&BBox { min: *p, max: *p }, cell)).collect();
            } else {
                for q in &c.pts {
                    let (x, y, z) = key(*q);
                    for d in [(-1, 0, 0), (1, 0, 0), (0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1), (0, 0, 0)] {
                        near.extend(grid.get(&(x + d.0, y + d.1, z + d.2)).into_iter().flatten());
                    }
                }
            }
            near.retain(|p| p.distance(c.first()) > ctx.vtol * 10.0 && p.distance(c.last()) > ctx.vtol * 10.0 && dist_to(c, *p) <= ctx.vtol * 10.0);
            if near.is_empty() {
                continue;
            }
            let parts = split_at_points(c, &near, ctx.vtol * 10.0);
            if parts.len() > 1 {
                let base = pieces.len();
                let n = parts.len();
                pieces.extend(parts);
                split.insert(k, (base..base + n).collect());
            }
        }
        if !split.is_empty() {
            for (_, _, r, _) in &mut chosen {
                for lp in &mut r.loops {
                    let mut out = vec![];
                    for &(k, along) in lp.iter() {
                        match split.get(&k) {
                            Some(parts) if along => out.extend(parts.iter().map(|&p| (p, true))),
                            Some(parts) => out.extend(parts.iter().rev().map(|&p| (p, false))),
                            None => out.push((k, along)),
                        }
                    }
                    *lp = out;
                }
            }
        }
    }
    // sew
    let mut out = Body::default();
    let mut vgrid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    let vtol = ctx.vtol;
    let cell = vtol * 8.0;
    let mut vertex = |p: V3, out: &mut Body| -> usize {
        let k = |x: f64| (x / cell).floor() as i64;
        let (x, y, z) = (k(p.x), k(p.y), k(p.z));
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for &v in vgrid.get(&(x + dx, y + dy, z + dz)).into_iter().flatten() {
                        if out.vertices[v].p.distance(p) <= vtol {
                            return v;
                        }
                    }
                }
            }
        }
        let v = out.add_vertex(p);
        vgrid.entry((x, y, z)).or_default().push(v);
        v
    };
    // the vertices of the pieces used, and the surfaces of the faces meeting at each
    let mut piece_ends: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut at_vertex: HashMap<usize, Vec<Surface>> = HashMap::new();
    for (s, f, r, _) in &chosen {
        let surf = &ctx.sides[*s].body.faces[*f].surface;
        for &(k, _) in r.loops.iter().flatten() {
            let ends = *piece_ends.entry(k).or_insert_with(|| (vertex(pieces[k].first(), &mut out), vertex(pieces[k].last(), &mut out)));
            // the planes of a straight or circular piece also hold its ends (a seam between
            // two faces on one surface gives no third surface)
            let mut extra: Vec<Surface> = vec![surf.clone()];
            match &pieces[k].geom {
                Some(EdgeGeom::Line { a, b }) => {
                    let d = safe_norm(*b - *a, V3::X);
                    let u = d.any_orthonormal_vector();
                    extra.push(Surface::Plane { o: *a, x: d, y: u });
                    extra.push(Surface::Plane { o: *a, x: d, y: d.cross(u) });
                }
                Some(EdgeGeom::Circle { c, x, y, .. }) | Some(EdgeGeom::Ellipse { c, x, y, .. }) => extra.push(Surface::Plane { o: *c, x: *x, y: *y }),
                _ => {}
            }
            for v in [ends.0, ends.1] {
                let l = at_vertex.entry(v).or_default();
                for e in &extra {
                    if !l.contains(e) {
                        l.push(e.clone());
                    }
                }
            }
        }
    }
    // put each vertex exactly on three of its surfaces (the three most independent there)
    for (v, surfs) in &at_vertex {
        let p = out.vertices[*v].p;
        let fields: Vec<Field> = surfs.iter().map(Field::of).collect();
        let normals: Vec<V3> = fields.iter().map(|f| safe_norm(f.eval(p).1, V3::ZERO)).collect();
        let mut best: Option<(f64, [usize; 3])> = None;
        for i in 0..fields.len() {
            for j in i + 1..fields.len() {
                for k in j + 1..fields.len() {
                    let d = normals[i].cross(normals[j]).dot(normals[k]).abs();
                    if best.is_none_or(|b| d > b.0) {
                        best = Some((d, [i, j, k]));
                    }
                }
            }
        }
        if let Some((d, [i, j, k])) = best {
            if d > 1e-3 {
                if let Some(q) = crate::kernel::ssi::refine_all(&[&fields[i], &fields[j], &fields[k]], p, 1e-14 * (1.0 + p.length())) {
                    if q.distance(p) <= 100.0 * vtol {
                        out.vertices[*v].p = q;
                    }
                }
            }
        }
    }
    // piece → (edge, piece runs along the edge)
    let mut piece_edge: HashMap<usize, (usize, bool)> = HashMap::new();
    let mut by_ends: HashMap<(usize, usize), Vec<(V3, usize)>> = HashMap::new();
    let mut edge_of = |k: usize, out: &mut Body| -> (usize, bool) {
        if let Some(e) = piece_edge.get(&k) {
            return *e;
        }
        let c = &pieces[k];
        let (va, vb) = piece_ends[&k];
        let mid = c.mid();
        let key = (va.min(vb), va.max(vb));
        if let Some((_, e)) = by_ends.get(&key).and_then(|l| l.iter().find(|(m, _)| m.distance(mid) <= 100.0 * vtol).copied()) {
            let fwd = out.edges[e].v0 == va && (va != vb || {
                // a closed edge: compare directions near the start
                let (cv, t0, _) = (&out.edges[e].curve, out.edges[e].t0, out.edges[e].t1);
                (cv.eval(t0 + 1e-3 * (out.edges[e].t1 - t0)) - c.first()).dot(c.at(1e-3) - c.first()) > 0.0
            });
            piece_edge.insert(k, (e, fwd));
            return (e, fwd);
        }
        let (pa, pb) = (out.vertices[va].p, out.vertices[vb].p);
        let (curve, t0, t1) = to_curve(c, pa, pb);
        // Nurbs samples run up the parameter: keep t0 < t1 by running the edge backwards
        let (e, fwd) = if matches!(curve, Curve::Nurbs(_)) && t1 < t0 { (out.add_edge(curve, t1, t0, vb, va), false) } else { (out.add_edge(curve, t0, t1, va, vb), true) };
        by_ends.entry(key).or_default().push((mid, e));
        piece_edge.insert(k, (e, fwd));
        (e, fwd)
    };
    for (s, f, r, flip) in &chosen {
        let face = &ctx.sides[*s].body.faces[*f];
        let mut loops = vec![];
        for lp in &r.loops {
            let mut l = vec![];
            for &(k, along) in lp {
                let (e, fwd) = edge_of(k, &mut out);
                l.push((e, fwd == along));
            }
            loops.push(l);
        }
        let n = ctx.sides[*s].outward(*f, r.inside);
        out.add_face(face.surface.clone(), r.inside, if *flip { -n } else { n }, face.tag, loops);
    }
    split_shared_edges(&mut out);
    out.validate()?;
    Ok(out)
}

/// Bodies that touch only along an edge leave four faces on it (two solids meeting in a line).
/// Each such edge is split into one edge per solid wedge: the faces are sorted by angle around
/// the edge, and each face is paired with its neighbour across the material behind it. The
/// result is two closed shells that touch, each valid on its own.
fn split_shared_edges(out: &mut Body) {
    let mut uses: HashMap<usize, Vec<(usize, usize)>> = HashMap::new(); // edge → (coedge, face)
    for (fi, f) in out.faces.iter().enumerate() {
        for &l in &f.loops {
            for &c in &out.loops[l].coedges {
                uses.entry(out.coedges[c].edge).or_default().push((c, fi));
            }
        }
    }
    let mut crowded: Vec<(usize, Vec<(usize, usize)>)> = uses.into_iter().filter(|(_, v)| v.len() > 2 && v.len() % 2 == 0).collect();
    crowded.sort_by_key(|x| x.0);
    for (e, cs) in crowded {
        let ed = out.edges[e].clone();
        let tm = 0.5 * (ed.t0 + ed.t1);
        let p = ed.curve.eval(tm);
        let h = 1e-6 * (ed.t1 - ed.t0);
        let t = safe_norm(ed.curve.eval(tm + h) - ed.curve.eval(tm - h), V3::X);
        // per use: the direction into its face (left of the coedge, seen from outside), the
        // face's outward normal
        let mut around: Vec<(f64, usize, V3)> = vec![];
        let ax = safe_norm(t.cross(if t.x.abs() < 0.9 { V3::X } else { V3::Y }), V3::Y);
        let ay = t.cross(ax);
        for &(c, fi) in &cs {
            let f = &out.faces[fi];
            let uv = f.surface.project(p).uv;
            let n = f.surface.normal(uv.x, uv.y) * if f.sense { 1.0 } else { -1.0 };
            let tc = if out.coedges[c].fwd { t } else { -t };
            let d = n.cross(tc);
            around.push((d.dot(ay).atan2(d.dot(ax)), c, n));
        }
        around.sort_by(|a, b| a.0.total_cmp(&b.0));
        let k = around.len();
        // the wedge from use i turning (around t) to use i + 1 is solid when it lies behind i
        let start = (0..k).find(|&i| {
            let d = around[i].2.cross(if out.coedges[around[i].1].fwd { t } else { -t });
            t.cross(d).dot(-around[i].2) > 0.0
        });
        let Some(start) = start else { continue };
        for w in 0..k / 2 {
            let (i, j) = ((start + 2 * w) % k, (start + 2 * w + 1) % k);
            let (ci, cj) = (around[i].1, around[j].1);
            if out.coedges[ci].fwd == out.coedges[cj].fwd {
                return; // not a clean pair: leave it for validate to refuse
            }
            if w > 0 {
                out.edges.push(ed.clone());
                let ne = out.edges.len() - 1;
                out.coedges[ci].edge = ne;
                out.coedges[cj].edge = ne;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::brep::make;
    use crate::kernel::brep::query::volume;
    use crate::kernel::builders::{simple_loop, TagAllocator};
    use crate::sketch::sketch::{ProfileLoop, ProfileRegion};
    use std::f64::consts::{PI, TAU};

    fn circle_region(c: V2, r: f64) -> ProfileRegion {
        let n = 64;
        let pts: Vec<V2> = (0..n).map(|k| c + V2::new((TAU * k as f64 / n as f64).cos(), (TAU * k as f64 / n as f64).sin()) * r).collect();
        let rad = (0..n).map(|k| Some((safe_norm2(pts[k] - c, V2::X), safe_norm2(pts[(k + 1) % n] - c, V2::X)))).collect();
        ProfileRegion { outer: ProfileLoop { pts, seg_ent: vec![7; n], seg_rad: rad }, holes: vec![] }
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> ProfileRegion {
        ProfileRegion { outer: simple_loop(vec![V2::new(x0, y0), V2::new(x1, y0), V2::new(x1, y1), V2::new(x0, y1)]), holes: vec![] }
    }

    fn block(x0: f64, y0: f64, x1: f64, y1: f64, z0: f64, z1: f64, tags: &mut TagAllocator) -> Body {
        make::extrude(&[rect(x0, y0, x1, y1)], &Frame::WORLD, z0, z1, tags, 1).expect("block")
    }

    fn rod(cx: f64, cy: f64, r: f64, z0: f64, z1: f64, tags: &mut TagAllocator) -> Body {
        let circle = circle_region(V2::new(cx, cy), r);
        make::extrude(&[circle], &Frame::WORLD, z0, z1, tags, 2).expect("rod")
    }

    /// Slots cut right through a plate with a round boss and a bore: the slot's sides cross
    /// plane faces with a round outer and a round inner boundary, where the faces' triangles
    /// stop short of the circle or run past it. A side that only touches a cylinder, or grazes
    /// it by a tenth, may be refused (the polygon kernel cuts then), but never comes out wrong.
    /// Holes centred on the side and on the corner of a plate: the seams of the hole's wall lie
    /// in the planes of the sides, so the sides are cut along edges of the drill.
    #[test]
    fn a_hole_centred_on_an_edge_or_a_corner() {
        use super::super::primitives as prim;
        let t = &mut TagAllocator::default();
        let plate = prim::block(V3::ZERO, V3::new(24.0, 18.0, 1.0), t, 1).unwrap();
        let disc = PI * 0.4 * 0.4;
        for (x, y, part) in [(12.0, 18.0, 0.5), (12.0, 0.0, 0.5), (0.0, 9.0, 0.5), (24.0, 9.0, 0.5), (24.0, 18.0, 0.25), (0.0, 0.0, 0.25)] {
            let drill = prim::cylinder(&Frame { origin: V3::new(x, y, -1.0), ..Frame::WORLD }, 0.4, 3.0, t, 3).unwrap();
            for (op, want) in [(BoolOp::Subtract, 432.0 - part * disc), (BoolOp::Intersect, part * disc), (BoolOp::Union, 432.0 + (3.0 - part) * disc)] {
                let r = boolean(&plate, &drill, op).unwrap_or_else(|e| panic!("({x}, {y}) {op:?}: {e}"));
                r.validate().unwrap();
                assert!((volume(&r) - want).abs() < 1e-7 * (1.0 + want), "({x}, {y}) {op:?}: {} vs {want}", volume(&r));
            }
        }
    }

    /// A board with copper let in 0.01 mm deep, drilled across the edge of the copper: the wall
    /// cut is hardly higher than the chord error of the meshes the curves are looked for on.
    #[test]
    fn a_drill_across_a_wall_of_a_hundredth() {
        use super::super::primitives as prim;
        let t = &mut TagAllocator::default();
        let at = |x: f64, y: f64, z: f64| Frame { origin: V3::new(x, y, z), ..Frame::WORLD };
        let (r, deep) = (0.4, 0.01);
        let board = prim::block(V3::ZERO, V3::new(24.0, 18.0, 1.0), t, 1).unwrap();
        // a pad with round corners: x from 9 to 15, y from 8.24 to 9.76
        let pad = prim::rounded_plate(&at(12.0, 9.0, 1.0 - deep), 6.0, 1.52, 0.7, 1.0, t, 2).unwrap();
        let board = boolean(&board, &pad, BoolOp::Subtract).unwrap();
        let v = volume(&board);
        for (x, y) in [(12.0, 9.76), (11.3, 9.5), (12.4, 8.1), (12.0, 9.0), (14.8, 9.3), (9.2, 8.7), (15.0, 9.0), (4.0, 4.0)] {
            let drill = prim::cylinder(&at(x, y, -1.0), r, 3.0, t, 3).unwrap();
            let left = boolean(&board, &drill, BoolOp::Subtract).unwrap_or_else(|e| panic!("({x}, {y}): {e}"));
            let out = boolean(&board, &drill, BoolOp::Intersect).unwrap_or_else(|e| panic!("({x}, {y}): {e}"));
            assert!((volume(&left) + volume(&out) - v).abs() < 1e-7 * v, "({x}, {y})");
            // over a straight side: the disc less its segment of the pad's depth
            if (10.1..=13.9).contains(&x) {
                let d = (y - 9.0).abs() - 0.76;
                let seg = if d <= -r { PI * r * r } else { r * r * (d / r).acos() - d * (r * r - d * d).sqrt() };
                let want = PI * r * r - deep * seg;
                assert!((volume(&out) - want).abs() < 1e-6 * want, "({x}, {y}): {} vs {want}", volume(&out));
            }
        }
    }

    #[test]
    fn slots_across_plane_faces_with_round_boundaries() {
        let mut tags = TagAllocator::default();
        let plate = block(-60.0, -40.0, 60.0, 40.0, 0.0, 20.0, &mut tags);
        let part = boolean(&plate, &rod(0.0, 0.0, 18.0, 20.0, 50.0, &mut tags), BoolOp::Union).unwrap();
        let part = boolean(&part, &rod(0.0, 0.0, 8.0, -1.0, 51.0, &mut tags), BoolOp::Subtract).unwrap();
        // the area of a disc of radius r left of x
        let left = |x: f64, r: f64| {
            let x = x.clamp(-r, r);
            x * (r * r - x * x).sqrt() + r * r * ((x / r).asin() + PI / 2.0)
        };
        let whole = 120.0 * 80.0 * 20.0 + PI * (18.0 * 18.0 * 30.0 - 8.0 * 8.0 * 50.0);
        let crossing = [(-1.5, 1.5), (3.0, 6.0), (10.0, 12.0), (7.9, 8.1), (-3.3, 9.7), (0.0, 61.0)].map(|x| (x, true));
        let touching = [(-8.0, 8.0), (-18.0, 18.0), (17.9, 20.0), (17.999, 30.0)].map(|x| (x, false));
        for ((x0, x1), must) in crossing.into_iter().chain(touching) {
            let slot = block(x0, -45.0, x1, 45.0, -20.0, 70.0, &mut tags);
            let strip = |r: f64| left(x1, r) - left(x0, r);
            let cut = (x1.min(60.0) - x0) * 80.0 * 20.0 + 30.0 * strip(18.0) - 50.0 * strip(8.0);
            let r = match boolean(&part, &slot, BoolOp::Subtract) {
                Ok(r) => r,
                Err(e) if must => panic!("{x0}..{x1}: {e}"),
                Err(_) => continue,
            };
            assert!((volume(&r) - (whole - cut)).abs() < 1e-8 * whole, "{x0}..{x1}: {} statt {}", volume(&r), whole - cut);
            check_mesh(&r);
        }
    }

    /// The tessellation is closed (every directed edge has its opposite) and its volume is
    /// the exact one up to the chords.
    fn check_mesh(b: &Body) {
        use crate::kernel::brep::tess::tessellate;
        let polys = tessellate(b, &TessOptions::default());
        let key = |p: V3| (p.x.to_bits(), p.y.to_bits(), p.z.to_bits());
        let mut dir: HashMap<_, i32> = HashMap::new();
        for p in &polys {
            let n = p.v.len();
            for k in 0..n {
                let (a, b) = (key(p.v[k].p), key(p.v[(k + 1) % n].p));
                *dir.entry((a, b)).or_insert(0) += 1;
                *dir.entry((b, a)).or_insert(0) -= 1;
            }
        }
        // edges without an opposite must be covered by opposite ones along the same line
        // (T-junctions, where one face has an extra point on the other's chord)
        let pt = |k: (u64, u64, u64)| V3::new(f64::from_bits(k.0), f64::from_bits(k.1), f64::from_bits(k.2));
        let open: Vec<(V3, V3)> = dir.iter().filter(|(_, v)| **v > 0).map(|((a, b), _)| (pt(*a), pt(*b))).collect();
        for &(a, b) in &open {
            let d = b - a;
            let l = d.length();
            let covered: f64 = open
                .iter()
                .filter(|(p, q)| {
                    let on = |x: V3| closest_on_segment(x, a, b).0.distance(x) < 1e-9 * (1.0 + l);
                    on(*p) && on(*q) && (*q - *p).dot(d) < 0.0
                })
                .map(|(p, q)| (*q - *p).length())
                .sum();
            // or it is a piece of a longer opposite edge
            let inside = open.iter().any(|(p, q)| {
                let on = |x: V3| closest_on_segment(x, *p, *q).0.distance(x) < 1e-9 * (1.0 + l);
                on(a) && on(b) && (*q - *p).dot(d) < 0.0
            });
            assert!(inside || (covered - l).abs() < 1e-9 * (1.0 + l), "open edge {a:?} → {b:?} (covered {covered} of {l})");
        }
        let vm = crate::kernel::csg::signed_volume(&polys);
        let ve = volume(b);
        assert!((vm - ve).abs() < 0.01 * ve.abs(), "mesh {vm} vs exact {ve}");
    }

    #[test]
    fn plain_bodies_tessellate_closed() {
        let mut t = TagAllocator::default();
        check_mesh(&rod(0.0, 0.0, 4.0, -5.0, 15.0, &mut t));
        check_mesh(&block(0.0, 0.0, 1.0, 1.0, 0.0, 1.0, &mut t));
    }

    #[test]
    fn overlapping_blocks() {
        let mut t = TagAllocator::default();
        let a = block(0.0, 0.0, 10.0, 10.0, 0.0, 10.0, &mut t);
        let b = block(5.0, 5.0, 15.0, 15.0, 5.0, 15.0, &mut t);
        for (op, want) in [(BoolOp::Union, 1875.0), (BoolOp::Subtract, 875.0), (BoolOp::Intersect, 125.0)] {
            let r = boolean(&a, &b, op).unwrap_or_else(|e| panic!("{op:?}: {e}"));
            assert!((volume(&r) - want).abs() < 1e-6, "{op:?}: {}", volume(&r));
            check_mesh(&r);
        }
    }

    #[test]
    fn a_hole_through_a_block() {
        let mut t = TagAllocator::default();
        let a = block(-10.0, -10.0, 10.0, 10.0, 0.0, 10.0, &mut t);
        let b = rod(0.0, 0.0, 4.0, -5.0, 15.0, &mut t);
        let r = boolean(&a, &b, BoolOp::Subtract).expect("hole");
        assert!((volume(&r) - (4000.0 - 160.0 * PI)).abs() < 1e-6, "{}", volume(&r));
        assert!(r.faces.iter().any(|f| matches!(f.surface, Surface::Cylinder { .. })));
        check_mesh(&r);
    }

    #[test]
    fn a_blind_hole_from_the_top_face() {
        // the tool's top cap lies on the block's top face (coincident faces)
        let mut t = TagAllocator::default();
        let a = block(-10.0, -10.0, 10.0, 10.0, 0.0, 10.0, &mut t);
        let b = rod(0.0, 0.0, 4.0, 4.0, 10.0, &mut t);
        let r = boolean(&a, &b, BoolOp::Subtract).expect("blind hole");
        assert!((volume(&r) - (4000.0 - 96.0 * PI)).abs() < 1e-6, "{}", volume(&r));
        check_mesh(&r);
    }

    #[test]
    fn stacked_blocks_merge_through_their_touching_faces() {
        let mut t = TagAllocator::default();
        let a = block(0.0, 0.0, 10.0, 10.0, 0.0, 10.0, &mut t);
        let b = block(2.0, 2.0, 8.0, 8.0, 10.0, 14.0, &mut t);
        let r = boolean(&a, &b, BoolOp::Union).expect("stacked");
        assert!((volume(&r) - (1000.0 + 144.0)).abs() < 1e-6, "{}", volume(&r));
    }

    #[test]
    fn crossing_rods_meet_in_exact_curves() {
        let mut t = TagAllocator::default();
        let a = rod(0.0, 0.0, 5.0, -20.0, 20.0, &mut t);
        // a rod along x: the same profile in a frame turned onto the x axis
        let fr = Frame { origin: V3::ZERO, x: V3::Y, y: V3::Z };
        let c = circle_region(V2::ZERO, 3.0);
        let b = make::extrude(&[c], &fr, -20.0, 20.0, &mut t, 3).expect("rod x");
        let r = boolean(&a, &b, BoolOp::Union).expect("cross");
        // V = V1 + V2 − V(Steinmetz-like intersection of r=5 and r=3 cylinders)
        let i = boolean(&a, &b, BoolOp::Intersect).expect("intersection");
        assert!((volume(&r) + volume(&i) - (1000.0 * PI + 360.0 * PI)).abs() < 1e-3, "{} {}", volume(&r), volume(&i));
        assert!(r.edges.iter().any(|e| matches!(e.curve, Curve::Nurbs(_))), "saddle curves");
        check_mesh(&r);
        check_mesh(&i);
        // the saddle curves' tessellation points lie on both cylinders
        for e in r.edges.iter().filter(|e| matches!(e.curve, Curve::Nurbs(_))) {
            for k in 0..=20 {
                let p = e.curve.eval(e.t0 + (e.t1 - e.t0) * k as f64 / 20.0);
                assert!(((p.x * p.x + p.y * p.y).sqrt() - 5.0).abs() < 1e-4 && ((p.y * p.y + p.z * p.z).sqrt() - 3.0).abs() < 1e-4, "{p:?}");
            }
        }
    }

    #[test]
    fn apart_bodies() {
        let mut t = TagAllocator::default();
        let a = block(0.0, 0.0, 1.0, 1.0, 0.0, 1.0, &mut t);
        let b = block(3.0, 0.0, 4.0, 1.0, 0.0, 1.0, &mut t);
        assert!((volume(&boolean(&a, &b, BoolOp::Union).unwrap()) - 2.0).abs() < 1e-9);
        assert!((volume(&boolean(&a, &b, BoolOp::Subtract).unwrap()) - 1.0).abs() < 1e-9);
        assert!(boolean(&a, &b, BoolOp::Intersect).is_err());
    }

    /// Either the right volume or a refusal (the caller then falls back): never a wrong body.
    fn right_or_refused(a: &Body, b: &Body, op: BoolOp, want: f64) -> bool {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| boolean(a, b, op))) {
            Err(_) => panic!("{op:?} panicked"),
            Ok(Err(_)) => false,
            Ok(Ok(r)) => {
                assert!((volume(&r) - want).abs() < 1e-6 * (1.0 + want), "{op:?}: {} instead of {want}", volume(&r));
                check_mesh(&r);
                true
            }
        }
    }

    #[test]
    fn blocks_side_by_side_sharing_a_whole_face() {
        let mut t = TagAllocator::default();
        let a = block(0.0, 0.0, 10.0, 10.0, 0.0, 10.0, &mut t);
        let b = block(10.0, 0.0, 20.0, 10.0, 0.0, 10.0, &mut t);
        assert!(right_or_refused(&a, &b, BoolOp::Union, 2000.0), "a shared face is a common case");
        assert!(right_or_refused(&a, &b, BoolOp::Subtract, 1000.0));
    }

    #[test]
    fn a_cut_flush_with_three_faces() {
        // a slot through the whole block, open at the top: its faces lie on the block's
        // top, front and back faces
        let mut t = TagAllocator::default();
        let a = block(0.0, 0.0, 30.0, 10.0, 0.0, 10.0, &mut t);
        let b = block(10.0, 0.0, 20.0, 10.0, 5.0, 10.0, &mut t);
        assert!(right_or_refused(&a, &b, BoolOp::Subtract, 3000.0 - 500.0), "a flush slot is a common case");
    }

    #[test]
    fn blocks_touching_along_an_edge_only() {
        let mut t = TagAllocator::default();
        let a = block(0.0, 0.0, 10.0, 10.0, 0.0, 10.0, &mut t);
        let b = block(10.0, 10.0, 20.0, 20.0, 0.0, 10.0, &mut t);
        assert!(right_or_refused(&a, &b, BoolOp::Union, 2000.0), "two blocks meeting in a line unite");
        assert!(right_or_refused(&a, &b, BoolOp::Subtract, 1000.0));
        assert!(right_or_refused(&b, &a, BoolOp::Union, 2000.0));
    }

    #[test]
    fn a_rod_lying_on_a_plate_touches_along_a_line() {
        let mut t = TagAllocator::default();
        let a = block(-10.0, -10.0, 10.0, 10.0, -5.0, 0.0, &mut t);
        let fr = Frame { origin: V3::new(0.0, 0.0, 3.0), x: V3::Y, y: V3::Z };
        let b = make::extrude(&[circle_region(V2::ZERO, 3.0)], &fr, -5.0, 5.0, &mut t, 3).expect("rod");
        assert!(right_or_refused(&a, &b, BoolOp::Union, 2000.0 + 90.0 * PI), "rod on plate union");
        assert!(right_or_refused(&a, &b, BoolOp::Subtract, 2000.0), "rod on plate subtract");
    }

    #[test]
    fn a_pin_filling_its_hole_exactly() {
        // coincident cylinders: the hole's wall and the pin's side are the same surface
        let mut t = TagAllocator::default();
        let plate = block(-10.0, -10.0, 10.0, 10.0, 0.0, 10.0, &mut t);
        let hole = rod(0.0, 0.0, 4.0, -5.0, 15.0, &mut t);
        let holed = boolean(&plate, &hole, BoolOp::Subtract).expect("hole");
        let pin = rod(0.0, 0.0, 4.0, 0.0, 20.0, &mut t);
        right_or_refused(&holed, &pin, BoolOp::Union, 4000.0 + 160.0 * PI);
    }

    #[test]
    fn two_holes_side_by_side_and_one_through_the_other() {
        let mut t = TagAllocator::default();
        let mut a = block(-20.0, -10.0, 20.0, 10.0, 0.0, 10.0, &mut t);
        for x in [-10.0, 10.0] {
            a = boolean(&a, &rod(x, 0.0, 3.0, -1.0, 11.0, &mut t), BoolOp::Subtract).expect("hole");
        }
        assert!((volume(&a) - (8000.0 - 2.0 * 90.0 * PI)).abs() < 1e-6);
        // a cross hole along x through both
        let fr = Frame { origin: V3::new(0.0, 0.0, 5.0), x: V3::Y, y: V3::Z };
        let cross = make::extrude(&[circle_region(V2::ZERO, 2.0)], &fr, -25.0, 25.0, &mut t, 9).expect("cross");
        let r = boolean(&a, &cross, BoolOp::Subtract).expect("cross hole");
        check_mesh(&r);
        // the cross hole removes 40·4π less the two pieces already gone inside the holes
        let v = volume(&r);
        assert!(v < volume(&a) - 100.0 && v > volume(&a) - 160.0 * PI, "{v}");
    }

    #[test]
    fn apart_tools_merged_into_one_body_cut_like_one_at_a_time() {
        // what a pattern does: instances that do not touch go in one boolean
        let mut t = TagAllocator::default();
        let a = block(-20.0, -10.0, 20.0, 10.0, 0.0, 10.0, &mut t);
        let mut tool = rod(-10.0, 0.0, 3.0, -1.0, 11.0, &mut t);
        tool.append(&rod(10.0, 0.0, 3.0, -1.0, 11.0, &mut t));
        tool.append(&rod(0.0, 5.0, 2.0, 4.0, 11.0, &mut t));
        tool.validate().expect("merged tool");
        let r = boolean(&a, &tool, BoolOp::Subtract).expect("merged cut");
        check_mesh(&r);
        let want = 8000.0 - 2.0 * 90.0 * PI - 6.0 * 4.0 * PI;
        assert!((volume(&r) - want).abs() < 1e-6 * want, "{} instead of {want}", volume(&r));
    }

    #[test]
    fn a_mirrored_body_is_valid_and_cuts_like_the_original() {
        use crate::kernel::brep::query::mirrored;
        use crate::kernel::math::Xform;
        let mut t = TagAllocator::default();
        // a counterbored hole off the plane x = 0, mirrored onto the other side
        let hole = boolean(&rod(6.0, 0.0, 3.0, -1.0, 11.0, &mut t), &rod(6.0, 0.0, 5.0, 7.0, 11.0, &mut t), BoolOp::Union).expect("counterbore");
        let x = Xform::mirror(&Frame { origin: V3::ZERO, x: V3::Y, y: V3::Z });
        let m = mirrored(&hole, x.m, x.t).expect("mirror");
        m.validate().expect("mirrored body valid");
        assert!((volume(&m) - volume(&hole)).abs() < 1e-9 * volume(&hole), "{} vs {}", volume(&m), volume(&hole));
        check_mesh(&m);
        let plate = block(-15.0, -10.0, 15.0, 10.0, 0.0, 10.0, &mut t);
        let r = boolean(&boolean(&plate, &hole, BoolOp::Subtract).unwrap(), &m, BoolOp::Subtract).expect("both cuts");
        check_mesh(&r);
        let want = 6000.0 - 2.0 * (volume(&boolean(&plate, &hole, BoolOp::Intersect).unwrap()));
        assert!((volume(&r) - want).abs() < 1e-6 * want, "{} instead of {want}", volume(&r));
    }

    #[test]
    fn rounds_and_chamfers_on_a_rod_and_a_block() {
        use crate::kernel::brep::blend::{edge_tool, EdgeFaces, EdgePath, EdgeSection};
        let mut t = TagAllocator::default();
        // the top rim of a rod of radius 9, rounded with r = 2
        let rodb = rod(0.0, 0.0, 9.0, 0.0, 10.0, &mut t);
        let faces = EdgeFaces { n1: V3::Z, n2: V3::X, f1: -V3::X, f2: -V3::Z, convex: true };
        let path = EdgePath::Circle { c: V3::new(0.0, 0.0, 10.0), axis: V3::Z, start: V3::new(9.0, 0.0, 10.0), sweep: TAU };
        let tool = edge_tool(path, faces, EdgeSection::Round { r: 2.0 }, [0.0, 0.0], &mut t, 5).expect("tool");
        let r = boolean(&rodb, &tool, BoolOp::Subtract).expect("rounded rim");
        check_mesh(&r);
        assert!((volume(&r) - (volume(&rodb) - volume(&tool))).abs() < 1e-6 * volume(&rodb));
        // the top front edge of a block, chamfered 3 × 2
        let blk = block(0.0, 0.0, 20.0, 10.0, 0.0, 10.0, &mut t);
        let faces = EdgeFaces { n1: V3::Z, n2: -V3::Y, f1: V3::Y, f2: -V3::Z, convex: true };
        let tool = edge_tool(EdgePath::Line { a: V3::new(0.0, 0.0, 10.0), b: V3::new(20.0, 0.0, 10.0) }, faces, EdgeSection::Chamfer { d1: 3.0, d2: 2.0 }, [0.0, 0.0], &mut t, 6).expect("chamfer");
        let r = boolean(&blk, &tool, BoolOp::Subtract).expect("chamfered");
        check_mesh(&r);
        assert!((volume(&r) - (2000.0 - 60.0)).abs() < 1e-9, "{}", volume(&r));
    }

    #[test]
    fn an_inside_point_of_a_plate_full_of_holes_misses_every_hole() {
        // a 100×60 plate with a 10×6 grid of holes of radius 4.9 (the scanlines through the
        // middles of the rows meet only holes): the point must be in the plate, out of each hole
        let outer = vec![V2::new(0.0, 0.0), V2::new(100.0, 0.0), V2::new(100.0, 60.0), V2::new(0.0, 60.0)];
        let mut holes = vec![];
        for i in 0..10 {
            for j in 0..6 {
                let c = V2::new(5.0 + 10.0 * i as f64, 5.0 + 10.0 * j as f64);
                holes.push((0..64).rev().map(|k| c + V2::new((k as f64 * std::f64::consts::TAU / 64.0).cos(), (k as f64 * std::f64::consts::TAU / 64.0).sin()) * 4.9).collect::<Vec<V2>>());
            }
        }
        let p = interior_point(&outer, &holes).expect("a point");
        assert!(p.x > 0.0 && p.x < 100.0 && p.y > 0.0 && p.y < 60.0, "{p:?}");
        for i in 0..10 {
            for j in 0..6 {
                let c = V2::new(5.0 + 10.0 * i as f64, 5.0 + 10.0 * j as f64);
                assert!((p - c).length() > 4.9, "{p:?} in the hole at {c:?}");
            }
        }
        // a sliver too thin for any scanline still gets a point, from the triangles
        let thin = vec![V2::new(0.0, 0.0), V2::new(1.0, 0.0), V2::new(1.0, 1e-12)];
        assert!(interior_point(&thin, &[]).is_some());
    }
}
