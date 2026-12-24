//! Tessellation of a body into the polygon model the rest of the program works on.
//!
//! Edges are sampled once and both faces at an edge use the same points, so the result is
//! watertight. Planar faces are triangulated from their boundary; curved faces whose domains
//! are rectangles in (u, v) become a grid whose border points are the edges' own samples and
//! whose inner points lie exactly on the surface. Curved faces trimmed any other way (as a
//! boolean leaves them) get the points of such a grid that lie inside, triangulated together
//! with the boundary samples (constrained Delaunay in (u, v) scaled to the grid steps).

use super::geom::*;
use super::topo::*;
use crate::kernel::csg::{self, CPolygon, CVertex};
use crate::kernel::math::*;
use crate::kernel::triangulate::triangulate;

/// The polygons of one face (as `tessellate` makes them).
pub fn face_polygons(b: &Body, f: usize, opt: &TessOptions) -> Vec<CPolygon> {
    let mut out = vec![];
    face_polys(b, f, opt, &|_| *opt, &mut out);
    out
}

/// All faces as polygons tagged with their face tag; normals point outward.
pub fn tessellate(b: &Body, opt: &TessOptions) -> Vec<CPolygon> {
    let mut out = vec![];
    for f in 0..b.faces.len() {
        face_polys(b, f, opt, &|_| *opt, &mut out);
    }
    out
}

/// `tessellate`, the faces whose tag `is_fine` accepts and the edges round them under `fine`.
pub fn tessellate_fine(b: &Body, opt: &TessOptions, fine: &TessOptions, is_fine: &dyn Fn(u32) -> bool) -> Vec<CPolygon> {
    let faces: Vec<bool> = b.faces.iter().map(|f| is_fine(f.tag)).collect();
    // both faces at an edge take the same samples
    let mut edges = vec![false; b.edges.len()];
    for (f, _) in b.faces.iter().zip(&faces).filter(|(_, fine)| **fine) {
        f.loops.iter().flat_map(|&l| &b.loops[l].coedges).for_each(|&c| edges[b.coedges[c].edge] = true);
    }
    let pick = |yes: bool| if yes { *fine } else { *opt };
    let mut out = vec![];
    for f in 0..b.faces.len() {
        face_polys(b, f, &pick(faces[f]), &|e| pick(edges[e]), &mut out);
    }
    out
}

fn face_polys(b: &Body, f: usize, opt: &TessOptions, at_edge: &dyn Fn(usize) -> TessOptions, out: &mut Vec<CPolygon>) {
    let face = &b.faces[f];
    let sg = if face.sense { 1.0 } else { -1.0 };
    let loops: Vec<Vec<(V2, V3)>> = face.loops.iter().map(|&l| b.loop_uv_by(f, l, at_edge)).collect();
    if loops.is_empty() || loops[0].len() < 2 {
        return;
    }
    if !face.surface.is_planar() && loops.len() == 1 {
        if let Some(polys) = grid(face, &loops[0], opt, sg) {
            out.extend(polys);
            return;
        }
    }
    if loops.len() == 1 {
        if let Some(polys) = ruled(face, &loops[0], sg) {
            out.extend(polys);
            return;
        }
    }
    if !face.surface.is_planar() {
        if let Some(polys) = trimmed(face, &loops, opt, sg) {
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
        if out.last().is_none_or(|l| x - l > eps) {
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

/// Facets along the straight lines of a cylinder or cone between two border curves sampled at
/// the same u, whatever their shape (a round between two mitres). None for any other border.
fn ruled(face: &Face, bnd: &[(V2, V3)], sg: f64) -> Option<Vec<CPolygon>> {
    let s = &face.surface;
    if !matches!(s, Surface::Cylinder { .. } | Surface::Cone { .. }) {
        return None;
    }
    let n = bnd.len();
    let (lo, hi) = bnd.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), q| (a.min(q.0.x), b.max(q.0.x)));
    let eu = (hi - lo) * 1e-7;
    // each side of the border runs up or down in u, or along a straight line
    let way = |i: usize| {
        let d = bnd[(i + 1) % n].0.x - bnd[i % n].0.x;
        if d.abs() <= eu { 0 } else { d.signum() as i32 }
    };
    let start = (0..n).find(|&i| way(i) == 1 && way(i + n - 1) != 1)?;
    let mut i = start;
    let mut run = |dir: i32| -> Vec<(V2, V3)> {
        let from = i;
        while way(i) == dir && i < start + n {
            i += 1;
        }
        (from..=i).map(|k| bnd[k % n]).collect()
    };
    let there = run(1);
    let end = run(0).len();
    let mut back = run(-1);
    let begin = run(0).len();
    // once round, with at most one line at either end
    if i != start + n || end > 2 || begin > 2 || there.len() != back.len() {
        return None;
    }
    back.reverse();
    if there.iter().zip(&back).any(|(a, b)| (a.0.x - b.0.x).abs() > eu) {
        return None;
    }
    let side = |k: usize| back[k].0.y - there[k].0.y;
    let mid = side(there.len() / 2).signum();
    if (0..there.len()).any(|k| side(k) * mid < 0.0) {
        return None;
    }
    let at = |q: &(V2, V3)| CVertex { p: q.1, n: s.normal(q.0.x, q.0.y) * sg };
    let mut out = vec![];
    for k in 0..there.len() - 1 {
        let q = [at(&there[k]), at(&there[k + 1]), at(&back[k + 1]), at(&back[k])];
        let c = (there[k].0 + there[k + 1].0 + back[k].0 + back[k + 1].0) * 0.25;
        let outward = s.normal(c.x, c.y) * sg;
        if csg::dedupe(q.to_vec()).len() == 4 {
            out.extend(csg::quad(q[0], q[1], q[2], q[3], face.tag).into_iter().map(|p| if p.plane.n.dot(outward) < 0.0 { p.flipped() } else { p }));
        } else {
            push_oriented(csg::dedupe(q.to_vec()), outward, face.tag, &mut out);
        }
    }
    Some(out)
}

/// The arc length between samples along each parameter direction near uv: from the normal
/// curvature of the iso-lines (infinite along a straight one).
fn steps_at(s: &Surface, uv: V2, opt: &TessOptions) -> (f64, f64) {
    let h = 1e-4;
    let n = s.normal(uv.x, uv.y);
    let (su, sv) = s.derivs(uv.x, uv.y);
    let p = s.eval(uv.x, uv.y);
    let k = |d: V2, len: f64| -> f64 {
        if len < 1e-12 {
            return f64::INFINITY;
        }
        let dd = (s.eval(uv.x + d.x * h, uv.y + d.y * h) - p * 2.0 + s.eval(uv.x - d.x * h, uv.y - d.y * h)) / (h * h);
        let kappa = dd.dot(n).abs() / (len * len);
        if kappa < 1e-9 {
            f64::INFINITY
        } else {
            opt.angle_for_radius(1.0 / kappa) / kappa
        }
    };
    (k(V2::X, su.length()), k(V2::Y, sv.length()))
}

fn inside_loops(p: V2, loops: &[Vec<V2>]) -> bool {
    let mut wn = 0i32;
    for l in loops {
        let n = l.len();
        for i in 0..n {
            let (a, b) = (l[i], l[(i + 1) % n]);
            if a.y <= p.y {
                if b.y > p.y && (b - a).perp_dot(p - a) > 0.0 {
                    wn += 1;
                }
            } else if b.y <= p.y && (b - a).perp_dot(p - a) < 0.0 {
                wn -= 1;
            }
        }
    }
    wn != 0
}

/// Triangles of a curved face over any boundary (see the module notes). None when the face
/// needs no inner points or the triangulator cannot keep the boundary as it is.
fn trimmed(face: &Face, loops: &[Vec<(V2, V3)>], opt: &TessOptions, sg: f64) -> Option<Vec<CPolygon>> {
    use crate::kernel::cdt::Cdt;
    let s = &face.surface;
    let uvl: Vec<Vec<V2>> = loops.iter().map(|l| l.iter().map(|q| q.0).collect()).collect();
    let (mut lo, mut hi) = (V2::splat(f64::INFINITY), V2::splat(f64::NEG_INFINITY));
    for p in uvl.iter().flatten() {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let span = hi - lo;
    if !(span.x > 0.0 && span.y > 0.0) {
        return None;
    }
    // finest steps over the domain (centre and corners), in parameter units
    let (mut du, mut dv) = (f64::INFINITY, f64::INFINITY);
    for q in [lo, hi, V2::new(lo.x, hi.y), V2::new(hi.x, lo.y), (lo + hi) * 0.5] {
        let (lu, lv) = steps_at(s, q, opt);
        let (su, sv) = s.derivs(q.x, q.y);
        // keep cells within 4:1 in space
        let cap = 4.0 * lu.min(lv);
        let (lu, lv) = (lu.min(cap), lv.min(cap));
        if su.length() > 1e-12 && lu.is_finite() {
            du = du.min(lu / su.length());
        }
        if sv.length() > 1e-12 && lv.is_finite() {
            dv = dv.min(lv / sv.length());
        }
    }
    if !du.is_finite() && !dv.is_finite() {
        return None;
    }
    let nu = if du.is_finite() { (span.x / du - 1e-6).ceil().clamp(1.0, 400.0) as usize } else { 1 };
    let nv = if dv.is_finite() { (span.y / dv - 1e-6).ceil().clamp(1.0, 400.0) as usize } else { 1 };
    // (the steps come from differences: their noise must not add a row)
    let (du, dv) = (span.x / nu as f64, span.y / nv as f64);
    // work in grid units so the Delaunay criterion sees cells as squares
    let to = |p: V2| V2::new((p.x - lo.x) / du, (p.y - lo.y) / dv);
    let gl: Vec<Vec<V2>> = uvl.iter().map(|l| l.iter().map(|p| to(*p)).collect()).collect();
    let near_boundary = |g: V2| -> bool {
        gl.iter().any(|l| (0..l.len()).any(|i| {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            let d = b - a;
            let t = if d.length_squared() > 0.0 { ((g - a).dot(d) / d.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            (a + d * t - g).length() < 0.45
        }))
    };
    let mut inner: Vec<V2> = vec![];
    for j in 1..nv {
        for i in 1..nu {
            let g = V2::new(i as f64, j as f64);
            if inside_loops(g, &gl) && !near_boundary(g) {
                inner.push(g);
            }
        }
    }
    let all: Vec<V2> = gl.iter().flatten().copied().chain(inner.iter().copied()).collect();
    let (mut glo, mut ghi) = (V2::splat(f64::INFINITY), V2::splat(f64::NEG_INFINITY));
    for p in &all {
        glo = glo.min(*p);
        ghi = ghi.max(*p);
    }
    let mut cdt = Cdt::new(glo, ghi);
    let ids: Vec<usize> = all.iter().map(|p| cdt.insert_point(*p)).collect();
    let mut base = 0;
    for l in &gl {
        for k in 0..l.len() {
            let (a, b) = (ids[base + k], ids[base + (k + 1) % l.len()]);
            if a != b {
                cdt.add_constraint(a, b);
            }
        }
        base += l.len();
    }
    cdt.classify();
    let mut back = vec![usize::MAX; cdt.points().len()];
    for (i, &id) in ids.iter().enumerate() {
        if back[id] == usize::MAX {
            back[id] = i;
        }
    }
    let nb: usize = gl.iter().map(|l| l.len()).sum();
    let flat: Vec<(V2, V3)> = loops.concat();
    let point = |i: usize| -> (V2, V3) {
        if i < nb {
            flat[i]
        } else {
            let g = inner[i - nb];
            let uv = V2::new(lo.x + g.x * du, lo.y + g.y * dv);
            (uv, s.eval(uv.x, uv.y))
        }
    };
    let mut out = vec![];
    for t in cdt.inside_triangles() {
        if t.iter().any(|&v| back[v] == usize::MAX) {
            return None;
        }
        let q: Vec<(V2, V3)> = t.iter().map(|&v| point(back[v])).collect();
        let vs: Vec<CVertex> = q.iter().map(|(uv, p)| CVertex { p: *p, n: s.normal(uv.x, uv.y) * sg }).collect();
        let c = (q[0].0 + q[1].0 + q[2].0) / 3.0;
        push_oriented(vs, s.normal(c.x, c.y) * sg, face.tag, &mut out);
    }
    if out.is_empty() {
        return None;
    }
    Some(out)
}
