//! Tessellation of a body into the polygon model the rest of the program works on.
//!
//! Edges are sampled once and both faces at an edge use the same points, so the result is
//! watertight. Planar faces are triangulated from their boundary; curved faces (whose domains
//! are rectangles in (u, v) for every body the builders make) become a grid whose border
//! points are the edges' own samples and whose inner points lie exactly on the surface.

use super::geom::*;
use super::topo::*;
use crate::kernel::csg::{self, CPolygon, CVertex};
use crate::kernel::math::*;
use crate::kernel::triangulate::triangulate;

/// All faces as polygons tagged with their face tag; normals point outward.
pub fn tessellate(b: &Body, opt: &TessOptions) -> Vec<CPolygon> {
    let mut out = vec![];
    for f in 0..b.faces.len() {
        face_polys(b, f, opt, &mut out);
    }
    out
}

fn face_polys(b: &Body, f: usize, opt: &TessOptions, out: &mut Vec<CPolygon>) {
    let face = &b.faces[f];
    let sg = if face.sense { 1.0 } else { -1.0 };
    let loops: Vec<Vec<(V2, V3)>> = face.loops.iter().map(|&l| b.loop_uv(f, l, opt)).collect();
    if loops.is_empty() || loops[0].len() < 2 {
        return;
    }
    if !face.surface.is_planar() && loops.len() == 1 {
        if let Some(polys) = grid(face, &loops[0], opt, sg) {
            out.extend(polys);
            return;
        }
    }
    // planar faces (and anything else): triangles over the boundary points
    let outer: Vec<V2> = loops[0].iter().map(|q| q.0).collect();
    let holes: Vec<Vec<V2>> = loops[1..].iter().map(|l| l.iter().map(|q| q.0).collect()).collect();
    let all: Vec<(V2, V3)> = loops.concat();
    for [i, j, k] in triangulate(&outer, &holes) {
        let vs: Vec<CVertex> = [i, j, k]
            .iter()
            .map(|&m| {
                let (uv, p) = all[m];
                CVertex { p, n: face.surface.normal(uv.x, uv.y) * sg }
            })
            .collect();
        push_oriented(vs, face.surface.normal(all[i].0.x, all[i].0.y) * sg, face.tag, out);
    }
}

/// A polygon turned so its plane normal agrees with `outward`.
fn push_oriented(vs: Vec<CVertex>, outward: V3, tag: u32, out: &mut Vec<CPolygon>) {
    let vs = csg::dedupe(vs);
    if vs.len() < 3 {
        return;
    }
    if let Some(p) = CPolygon::new(vs, tag) {
        out.push(if p.plane.n.dot(outward) < 0.0 { p.flipped() } else { p });
    }
}

/// Sorted distinct values (closer than eps count as one).
fn distinct(mut v: Vec<f64>, eps: f64) -> Vec<f64> {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut out: Vec<f64> = vec![];
    for x in v {
        if out.last().map_or(true, |l| x - l > eps) {
            out.push(x);
        }
    }
    out
}

/// Even steps across [a, b] for a periodic direction (angle), or None for a straight one.
fn even(a: f64, b: f64, periodic: bool, opt: &TessOptions) -> Vec<f64> {
    let n = if periodic { arc_steps(b - a, opt) } else { 1 };
    (0..=n).map(|k| a + (b - a) * k as f64 / n as f64).collect()
}

/// Grid tessellation of a face whose boundary runs only along u and v iso-lines. None when the
/// boundary is not such a rectangle.
fn grid(face: &Face, bnd: &[(V2, V3)], opt: &TessOptions, sg: f64) -> Option<Vec<CPolygon>> {
    let s = &face.surface;
    let n = bnd.len();
    let (mut lo, mut hi) = (V2::splat(f64::INFINITY), V2::splat(f64::NEG_INFINITY));
    for q in bnd {
        lo = lo.min(q.0);
        hi = hi.max(q.0);
    }
    let span = hi - lo;
    if span.x <= 0.0 || span.y <= 0.0 {
        return None;
    }
    let (eu, ev) = (span.x * 1e-9, span.y * 1e-9);
    let mut us = vec![lo.x, hi.x];
    let mut vs = vec![lo.y, hi.y];
    for i in 0..n {
        let (a, b) = (bnd[i].0, bnd[(i + 1) % n].0);
        let du = (b.x - a.x).abs() > eu;
        let dv = (b.y - a.y).abs() > ev;
        if du && dv {
            return None;
        }
        // samples along a side of constant v give the u steps, and the other way round
        if du {
            us.push(a.x);
            us.push(b.x);
        }
        if dv {
            vs.push(a.y);
            vs.push(b.y);
        }
    }
    // every boundary point lies on the rectangle's border
    if bnd.iter().any(|q| (q.0.x - lo.x).abs() > eu && (q.0.x - hi.x).abs() > eu && (q.0.y - lo.y).abs() > ev && (q.0.y - hi.y).abs() > ev) {
        return None;
    }
    let mut us = distinct(us, eu);
    let mut vs = distinct(vs, ev);
    if us.len() < 3 && s.curved_u() {
        us = even(lo.x, hi.x, s.periodic_u(), opt);
    }
    if vs.len() < 3 && s.curved_v() {
        vs = even(lo.y, hi.y, s.periodic_v() || matches!(s, Surface::Sphere { .. }), opt);
    }
    // a point of the border: an edge sample, or on the chord between two of them (so it matches
    // the neighbouring face exactly)
    let on_border = |uv: V2| -> Option<V3> {
        for i in 0..n {
            let (a, b) = (bnd[i], bnd[(i + 1) % n]);
            if (uv.x - a.0.x).abs() <= eu && (uv.y - a.0.y).abs() <= ev {
                return Some(a.1);
            }
            let d = b.0 - a.0;
            let (along, f) = if d.x.abs() > eu {
                ((uv.y - a.0.y).abs() <= ev, (uv.x - a.0.x) / d.x)
            } else if d.y.abs() > ev {
                ((uv.x - a.0.x).abs() <= eu, (uv.y - a.0.y) / d.y)
            } else {
                (false, 0.0)
            };
            if along && f > 0.0 && f < 1.0 {
                return Some(a.1 + (b.1 - a.1) * f);
            }
        }
        None
    };
    let (nu, nv) = (us.len(), vs.len());
    let mut pts = vec![CVertex { p: V3::ZERO, n: V3::Z }; nu * nv];
    for j in 0..nv {
        for i in 0..nu {
            let uv = V2::new(us[i], vs[j]);
            let edge = i == 0 || j == 0 || i == nu - 1 || j == nv - 1;
            let p = if edge { on_border(uv)? } else { s.eval(uv.x, uv.y) };
            pts[j * nu + i] = CVertex { p, n: s.normal(uv.x, uv.y) * sg };
        }
    }
    let mut out = vec![];
    for j in 0..nv - 1 {
        for i in 0..nu - 1 {
            let mut q = vec![pts[j * nu + i], pts[j * nu + i + 1], pts[(j + 1) * nu + i + 1], pts[(j + 1) * nu + i]];
            if sg < 0.0 {
                q.reverse();
            }
            let d = csg::dedupe(q.clone());
            let outward = s.normal((us[i] + us[i + 1]) / 2.0, (vs[j] + vs[j + 1]) / 2.0) * sg;
            if d.len() == 4 {
                for p in csg::quad(q[0], q[1], q[2], q[3], face.tag) {
                    out.push(if p.plane.n.dot(outward) < 0.0 { p.flipped() } else { p });
                }
            } else {
                push_oriented(d, outward, face.tag, &mut out);
            }
        }
    }
    Some(out)
}
