//! Generators producing closed polygon solids (extrude, revolve, sweep, blend, hole,
//! round/chamfer edge tools) and the planar-patch offset used by shell and draft.

use super::csg::{self, *};
use super::math::*;
use super::topology::*;
use super::triangulate::triangulate;
use crate::sketch::sketch::{ProfileLoop, ProfileRegion};
use std::collections::{HashMap, HashSet};

/// Allocates surface tags and records the owning feature.
#[derive(Default, Clone)]
pub struct TagAllocator {
    pub counter: u32,
    pub owner: HashMap<u32, u64>,
    /// the exact surface of every tag whose faces came from the B-rep builders (for exact
    /// export); polygons may have moved since (patterns, mirrors), so users check before use
    pub exact: HashMap<u32, super::brep::Surface>,
    /// the exact body of the solid being built and of the last tool the B-rep builders made,
    /// each with the fingerprint of its polygons (so a user can tell they still belong together)
    pub solid: Option<std::sync::Arc<(u64, super::brep::Body)>>,
    pub last_tool: Option<std::sync::Arc<(u64, super::brep::Body)>>,
    /// the exact tool body of each feature that had one (for patterns)
    pub tool_bodies: HashMap<u64, std::sync::Arc<(u64, super::brep::Body)>>,
    /// What made each tag inside its feature (`key_entity`, `KEY_CAP_*`): stable across
    /// regenerations as long as the sketch entity exists, so two faces of one feature that face
    /// the same way can be told apart (topological naming)
    pub key: HashMap<u32, u64>,
    /// tags of the faces to mesh finely (Feine Rundungen)
    pub fine: std::collections::HashSet<u32>,
}

/// The solid's exact body as polygons, the faces in `tags.fine` with `ROUND_SEGMENTS_FINE`
/// steps to a right angle.
pub fn solid_polygons(tags: &TagAllocator, body: &super::brep::Body) -> Vec<CPolygon> {
    let opt = super::brep::TessOptions::default();
    let fine = super::brep::TessOptions { max_angle: std::f64::consts::FRAC_PI_2 / ROUND_SEGMENTS_FINE as f64, ..opt };
    orient_outward(super::brep::tess::tessellate_fine(body, &opt, &fine, &|t| tags.fine.contains(&t)))
}

/// Generator key of the start cap of an extrusion.
pub const KEY_CAP_START: u64 = 1;
/// Generator key of the end cap of an extrusion.
pub const KEY_CAP_END: u64 = 2;
/// Generator key of the faces a sketch entity sweeps out.
pub fn key_entity(ent: i64) -> u64 {
    (1u64 << 48) | (ent as u64 & 0xFFFF_FFFF_FFFF)
}

/// Key family of the faces a round makes along an edge (identified by the edge's two faces).
pub const KEY_ROUND: u64 = 2 << 48;
/// Key family of the faces a shell offsets from a face of the part.
pub const KEY_SHELL: u64 = 3 << 48;
/// Key family of the faces a chamfer makes along an edge.
pub const KEY_CHAMFER: u64 = 4 << 48;

/// A generator key of `family` made from the generators it derives from (FNV hash, 48 bits).
pub fn key_hash(family: u64, parts: &[u64]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    family | (h & 0xFFFF_FFFF_FFFF)
}

/// A fingerprint of a polygon list (tags and every vertex), to tell whether an exact body
/// still describes it.
pub fn fingerprint(polys: &[CPolygon]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |x: u64| {
        h ^= x;
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    mix(polys.len() as u64);
    for p in polys {
        mix(p.tag as u64);
        for v in &p.v {
            mix(v.p.x.to_bits());
            mix(v.p.y.to_bits());
            mix(v.p.z.to_bits());
        }
    }
    h
}

impl TagAllocator {
    pub fn next(&mut self, feature: u64) -> u32 {
        self.counter += 1;
        self.owner.insert(self.counter, feature);
        self.counter
    }
    /// Gives every tag made after `from` (a former `counter`) the key `key` (replacing the keys
    /// the tool's own builders gave them).
    pub fn key_since(&mut self, from: u32, key: u64) {
        for t in from + 1..=self.counter {
            self.key.insert(t, key);
        }
    }
    /// A new tag with its generator key.
    pub fn next_keyed(&mut self, feature: u64, key: u64) -> u32 {
        let t = self.next(feature);
        self.key.insert(t, key);
        t
    }
}

pub fn offset_loop(pts: &[V2], d: f64) -> Vec<V2> {
    if d == 0.0 {
        return pts.to_vec();
    }
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (p0, p1, p2) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            let n0 = safe_norm2(perp_right(p1 - p0), V2::X);
            let n1 = safe_norm2(perp_right(p2 - p1), V2::X);
            let bis = safe_norm2(n0 + n1, n1);
            p1 + bis * (d / bis.dot(n1).max(0.2))
        })
        .collect()
}

pub fn simple_loop(pts: Vec<V2>) -> ProfileLoop {
    let n = pts.len();
    ProfileLoop { pts, seg_ent: vec![0; n], seg_rad: vec![None; n] }
}

/// A body from the exact kernel as polygons, if it is valid; the tags are taken over only then.
fn exact(tags: &mut TagAllocator, build: impl FnOnce(&mut TagAllocator) -> Option<super::brep::Body>) -> Option<Vec<CPolygon>> {
    // SW_NO_BREP=1 switches the exact path off (to compare against the polygon generators)
    if std::env::var("SW_NO_BREP").is_ok() {
        return None;
    }
    let mut t = tags.clone();
    let body = build(&mut t)?;
    body.validate().ok()?;
    let polys = super::brep::tess::tessellate(&body, &Default::default());
    if polys.is_empty() || signed_volume(&polys).abs() < 1e-12 {
        return None;
    }
    for f in &body.faces {
        t.exact.insert(f.tag, f.surface.clone());
    }
    let polys = orient_outward(polys);
    t.last_tool = Some(std::sync::Arc::new((fingerprint(&polys), body)));
    *tags = t;
    Some(polys)
}

/// Extrude from z0 (sketch side, original profile) to z1 (far side, tapered profile): exact
/// planes and cylinders when there is no taper, else the polygon generator.
pub fn extrude(regions: &[ProfileRegion], frame: &Frame, z0: f64, z1: f64, taper: f64, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    if taper == 0.0 {
        if let Some(p) = exact(tags, |t| super::brep::make::extrude(regions, frame, z0, z1, t, owner)) {
            return p;
        }
    }
    extrude_polygons(regions, frame, z0, z1, taper, tags, owner)
}

/// The polygon extrusion (any taper).
pub fn extrude_polygons(regions: &[ProfileRegion], frame: &Frame, z0: f64, z1: f64, taper: f64, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    let mut polys = Vec::new();
    let (lo, hi) = (z0.min(z1), z0.max(z1));
    let grow = (z1 - z0).abs() * taper.to_radians().tan();
    let cap_lo = tags.next_keyed(owner, KEY_CAP_START);
    let cap_hi = tags.next_keyed(owner, KEY_CAP_END);
    for region in regions {
        let loops: Vec<&ProfileLoop> = std::iter::once(&region.outer).chain(region.holes.iter()).collect();
        let orig: Vec<Vec<V2>> = loops.iter().map(|l| l.pts.clone()).collect();
        let far: Vec<Vec<V2>> = loops.iter().map(|l| offset_loop(&l.pts, grow)).collect();
        let (lo_l, hi_l) = if z0 <= z1 { (&orig, &far) } else { (&far, &orig) };
        let tri = |ls: &Vec<Vec<V2>>| (triangulate(&ls[0], &ls[1..]), ls.concat());
        let (t_lo, f_lo) = tri(lo_l);
        let (t_hi, f_hi) = if grow == 0.0 { (t_lo.clone(), f_lo.clone()) } else { tri(hi_l) };
        for [a, b, c] in t_lo {
            if let Some(p) = CPolygon::flat(&[frame.to_world_h(f_lo[a], lo), frame.to_world_h(f_lo[c], lo), frame.to_world_h(f_lo[b], lo)], cap_lo) {
                polys.push(p);
            }
        }
        for [a, b, c] in t_hi {
            if let Some(p) = CPolygon::flat(&[frame.to_world_h(f_hi[a], hi), frame.to_world_h(f_hi[b], hi), frame.to_world_h(f_hi[c], hi)], cap_hi) {
                polys.push(p);
            }
        }
        for (li, lp) in loops.iter().enumerate() {
            let n = lp.pts.len();
            let mut ent_tag: HashMap<i64, u32> = HashMap::new();
            for i in 0..n {
                let curve = lp.seg_rad[i].is_some();
                let key = key_entity(lp.seg_ent[i]);
                let tag = if curve { *ent_tag.entry(lp.seg_ent[i]).or_insert_with(|| tags.next_keyed(owner, key)) } else { tags.next_keyed(owner, key) };
                let (a, b) = (lo_l[li][i], lo_l[li][(i + 1) % n]);
                let (ta, tb) = (hi_l[li][i], hi_l[li][(i + 1) % n]);
                let (na, nb) = lp.normals(i);
                let (na, nb) = (frame.dir_to_world(na), frame.dir_to_world(nb));
                polys.extend(csg::quad(
                    CVertex { p: frame.to_world_h(a, lo), n: na },
                    CVertex { p: frame.to_world_h(b, lo), n: nb },
                    CVertex { p: frame.to_world_h(tb, hi), n: nb },
                    CVertex { p: frame.to_world_h(ta, hi), n: na },
                    tag,
                ));
            }
        }
    }
    orient_outward(polys)
}

/// Revolve about the sketch axis from a0 to a1: exact cylinders, cones, spheres, tori and planes
/// where the profile allows, else the polygon generator.
pub fn revolve(regions: &[ProfileRegion], frame: &Frame, axis_p: V2, axis_d: V2, a0: f64, a1: f64, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    if let Some(p) = exact(tags, |t| super::brep::make::revolve(regions, frame, axis_p, axis_d, a0, a1, t, owner)) {
        return p;
    }
    revolve_polygons(regions, frame, axis_p, axis_d, a0, a1, tags, owner)
}

/// The polygon revolution.
pub fn revolve_polygons(regions: &[ProfileRegion], frame: &Frame, axis_p: V2, axis_d: V2, a0: f64, a1: f64, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    let a = frame.to_world(axis_p);
    let u = safe_norm(frame.dir_to_world(axis_d), V3::Y);
    let sweep = a1 - a0;
    let full = (sweep.abs() - std::f64::consts::TAU).abs() < 1e-9;
    let steps = ((sweep.abs() / std::f64::consts::TAU * 64.0).ceil() as usize).max(4);
    let rot = |p: V3, t: f64| rotate_point(p, a, u, t);
    let rotv = |v: V3, t: f64| rotate_vec(v, u, t);
    let mut polys = Vec::new();
    for region in regions {
        let loops: Vec<&ProfileLoop> = std::iter::once(&region.outer).chain(region.holes.iter()).collect();
        for lp in &loops {
            let n = lp.pts.len();
            let mut ent_tag: HashMap<i64, u32> = HashMap::new();
            for i in 0..n {
                let key = key_entity(lp.seg_ent[i]);
                let tag = *ent_tag.entry(lp.seg_ent[i]).or_insert_with(|| tags.next_keyed(owner, key));
                let (pa, pb) = (frame.to_world(lp.pts[i]), frame.to_world(lp.pts[(i + 1) % n]));
                let (na2, nb2) = lp.normals(i);
                let (na, nb) = (frame.dir_to_world(na2), frame.dir_to_world(nb2));
                for k in 0..steps {
                    let t0 = a0 + sweep * k as f64 / steps as f64;
                    let t1 = a0 + sweep * (k + 1) as f64 / steps as f64;
                    let v = [
                        CVertex { p: rot(pa, t0), n: rotv(na, t0) },
                        CVertex { p: rot(pb, t0), n: rotv(nb, t0) },
                        CVertex { p: rot(pb, t1), n: rotv(nb, t1) },
                        CVertex { p: rot(pa, t1), n: rotv(na, t1) },
                    ];
                    let d = dedupe(v.to_vec());
                    if d.len() == 4 {
                        polys.extend(csg::quad(v[0], v[1], v[2], v[3], tag));
                    } else if d.len() == 3 {
                        if let Some(p) = CPolygon::new(d, tag) {
                            polys.push(p);
                        }
                    }
                }
            }
        }
        if !full {
            let holes: Vec<Vec<V2>> = region.holes.iter().map(|h| h.pts.clone()).collect();
            let tri = triangulate(&region.outer.pts, &holes);
            let flat: Vec<V2> = loops.iter().flat_map(|l| l.pts.iter().copied()).collect();
            let (c0, c1) = (tags.next(owner), tags.next(owner));
            for [x, y, z] in tri {
                let p = [frame.to_world(flat[x]), frame.to_world(flat[y]), frame.to_world(flat[z])];
                if let Some(q) = CPolygon::flat(&[rot(p[0], a0), rot(p[2], a0), rot(p[1], a0)], c0) {
                    polys.push(q);
                }
                if let Some(q) = CPolygon::flat(&[rot(p[0], a1), rot(p[1], a1), rot(p[2], a1)], c1) {
                    polys.push(q);
                }
            }
        }
    }
    if let Some(first) = regions.first().and_then(|r| r.outer.pts.first()) {
        let p = frame.to_world(*first);
        let s = u.cross(p - a).dot(frame.z()) * if sweep >= 0.0 { 1.0 } else { -1.0 };
        if s < 0.0 {
            polys = polys.into_iter().map(|p| p.flipped()).collect();
        }
    }
    orient_outward(polys)
}

/// Rotation-minimising frames per path segment with mitered rings at vertices.
pub fn sweep_rings(path: &[V3], closed: bool, initial: &Frame) -> Vec<Box<dyn Fn(V2) -> V3>> {
    let n = path.len();
    let s = if closed { n } else { n - 1 };
    let dseg: Vec<V3> = (0..s).map(|j| safe_norm(path[(j + 1) % n] - path[j], V3::Z)).collect();
    let mut xseg = Vec::with_capacity(s);
    let mut x = safe_norm(initial.x - dseg[0] * initial.x.dot(dseg[0]), V3::X);
    xseg.push(x);
    for j in 1..s {
        let (a, b) = (dseg[j - 1], dseg[j]);
        let ax = a.cross(b);
        let sl = ax.length();
        if sl > 1e-12 {
            x = rotate_vec(x, ax / sl, sl.atan2(a.dot(b)));
        }
        x = safe_norm(x - b * x.dot(b), x);
        xseg.push(x);
    }
    let mut rings: Vec<Box<dyn Fn(V2) -> V3>> = Vec::new();
    for k in 0..n {
        let seg_in = if closed {
            Some((k + s - 1) % s)
        } else if k > 0 {
            Some(k - 1)
        } else {
            None
        };
        let seg_out = if closed {
            Some(k % s)
        } else if k < s {
            Some(k)
        } else {
            None
        };
        let base = seg_in.or(seg_out).unwrap();
        let (d, xx) = (dseg[base], xseg[base]);
        let yy = d.cross(xx);
        let origin = path[k];
        let miter = match (seg_in, seg_out) {
            (Some(i), Some(o)) => Some(safe_norm(dseg[i] + dseg[o], dseg[o])),
            _ => None,
        };
        rings.push(Box::new(move |q: V2| {
            let p = origin + xx * q.x + yy * q.y;
            match miter {
                Some(m) => {
                    let den = d.dot(m);
                    if den.abs() < 1e-6 {
                        p
                    } else {
                        p + d * (-(p - origin).dot(m) / den)
                    }
                }
                None => p,
            }
        }));
    }
    rings
}

pub fn sweep(regions: &[ProfileRegion], path: &[V3], closed: bool, section_frame: &Frame, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    if path.len() < 2 {
        return vec![];
    }
    let rings = sweep_rings(path, closed, section_frame);
    loft(regions, &rings, closed, tags, owner)
}

/// Solid through a sequence of section placements: `rings[k]` maps a section point to its
/// position at station k. Open lofts are capped at both ends.
pub fn loft(regions: &[ProfileRegion], rings: &[Box<dyn Fn(V2) -> V3>], closed: bool, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    let n = rings.len();
    if n < 2 {
        return vec![];
    }
    let mut polys = Vec::new();
    for region in regions {
        let loops: Vec<&ProfileLoop> = std::iter::once(&region.outer).chain(region.holes.iter()).collect();
        for lp in &loops {
            let m = lp.pts.len();
            let tag = tags.next(owner);
            let vert = |k: usize, i: usize| -> CVertex {
                let (na, _) = lp.normals(i);
                let p = rings[k](lp.pts[i]);
                CVertex { p, n: safe_norm(rings[k](lp.pts[i] + na) - p, V3::Z) }
            };
            let ring_count = if closed { n } else { n - 1 };
            for k in 0..ring_count {
                let k2 = (k + 1) % n;
                for i in 0..m {
                    let i2 = (i + 1) % m;
                    polys.extend(csg::quad(vert(k, i), vert(k, i2), vert(k2, i2), vert(k2, i), tag));
                }
            }
        }
        if !closed {
            let holes: Vec<Vec<V2>> = region.holes.iter().map(|h| h.pts.clone()).collect();
            let tri = triangulate(&region.outer.pts, &holes);
            let flat: Vec<V2> = loops.iter().flat_map(|l| l.pts.iter().copied()).collect();
            let (c0, c1) = (tags.next(owner), tags.next(owner));
            let (r0, r1) = (&rings[0], &rings[n - 1]);
            for [a, b, c] in tri {
                if let Some(q) = CPolygon::flat(&[r0(flat[a]), r0(flat[c]), r0(flat[b])], c0) {
                    polys.push(q);
                }
                if let Some(q) = CPolygon::flat(&[r1(flat[a]), r1(flat[b]), r1(flat[c])], c1) {
                    polys.push(q);
                }
            }
        }
    }
    orient_outward(polys)
}

/// Blend sections resampled to a common point count, each starting at the point at the
/// smallest polar angle about its centroid so corresponding points line up.
fn blend_sections(sections: &[Vec<V2>]) -> Vec<Vec<V2>> {
    let count = sections.iter().map(|s| s.len()).max().unwrap_or(48).max(48);
    sections
        .iter()
        .map(|s| {
            let mut pts = s.clone();
            if polygon_area2(&pts) < 0.0 {
                pts.reverse();
            }
            let mut res = simple_loop(pts).resampled(count);
            let c = res.iter().fold(V2::ZERO, |a, b| a + *b) / res.len() as f64;
            let mut best = 0;
            let mut best_a = f64::INFINITY;
            for (i, p) in res.iter().enumerate() {
                let mut a = (p.y - c.y).atan2(p.x - c.x);
                if a < 0.0 {
                    a += std::f64::consts::TAU;
                }
                if a < best_a {
                    best_a = a;
                    best = i;
                }
            }
            res.rotate_left(best);
            res
        })
        .collect()
}

pub fn blend(sections: &[Vec<V2>], frames: &[Frame], tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    if sections.len() < 2 {
        return vec![];
    }
    let flat = blend_sections(sections);
    let rings: Vec<Vec<V3>> = flat.iter().zip(frames).map(|(s, f)| s.iter().map(|p| f.to_world(*p)).collect()).collect();
    ruled(&rings, &flat, tags, owner)
}

/// Rotational blend: section k lies in `frames[k]`, the sketch plane turned by `angles[k]`
/// (radians) about the axis `axis_p` + t `axis_d`. Sections are interpolated every few
/// degrees so the walls follow the rotation instead of cutting across it.
pub fn rotational_blend(sections: &[Vec<V2>], base: &Frame, axis_p: V3, axis_d: V3, angles: &[f64], tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    if sections.len() < 2 || angles.len() != sections.len() {
        return vec![];
    }
    let flat = blend_sections(sections);
    let mut rings: Vec<Vec<V3>> = Vec::new();
    let mut flat_all: Vec<Vec<V2>> = Vec::new();
    for k in 0..flat.len() - 1 {
        let (a0, a1) = (angles[k], angles[k + 1]);
        let steps = (((a1 - a0).abs() / 5f64.to_radians()).ceil() as usize).max(1);
        let last = if k == flat.len() - 2 { steps } else { steps - 1 };
        for j in 0..=last {
            let t = j as f64 / steps as f64;
            let ang = a0 + (a1 - a0) * t;
            let pts: Vec<V2> = flat[k].iter().zip(&flat[k + 1]).map(|(p, q)| *p + (*q - *p) * t).collect();
            let rot = |v: V3| rotate_vec(v, axis_d, ang);
            let f = Frame { origin: axis_p + rot(base.origin - axis_p), x: rot(base.x), y: rot(base.y) };
            rings.push(pts.iter().map(|p| f.to_world(*p)).collect());
            flat_all.push(pts);
        }
    }
    ruled(&rings, &flat_all, tags, owner)
}

/// Ruled walls between consecutive rings of equal length, capped with the first and last
/// sections (`flat` are the same rings in their section planes).
fn ruled(rings: &[Vec<V3>], flat: &[Vec<V2>], tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    let count = rings[0].len();
    let mut polys = Vec::new();
    let wall = tags.next(owner);
    for k in 0..rings.len() - 1 {
        for i in 0..count {
            let i2 = (i + 1) % count;
            let (a, b, c, d) = (rings[k][i], rings[k][i2], rings[k + 1][i2], rings[k + 1][i]);
            let nrm = safe_norm((b - a).cross(d - a), V3::Z);
            let v = |p: V3| CVertex { p, n: nrm };
            polys.extend(csg::quad(v(a), v(b), v(c), v(d), wall));
        }
    }
    let (c0, c1) = (tags.next(owner), tags.next(owner));
    for [a, b, c] in triangulate(&flat[0], &[]) {
        if let Some(q) = CPolygon::flat(&[rings[0][a], rings[0][c], rings[0][b]], c0) {
            polys.push(q);
        }
    }
    let l = rings.len() - 1;
    for [a, b, c] in triangulate(&flat[l], &[]) {
        if let Some(q) = CPolygon::flat(&[rings[l][a], rings[l][b], rings[l][c]], c1) {
            polys.push(q);
        }
    }
    orient_outward(polys)
}

/// Revolved hole tool; `prof` is (radius, depth-into-material) pairs around the axis.
pub fn hole_tool(prof: &[V2], center: V3, dir: V3, frame_x: V3, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    let d = safe_norm(dir, V3::Z);
    let radial = safe_norm(frame_x - d * frame_x.dot(d), Frame::from_normal(V3::ZERO, d).x);
    let pf = Frame { origin: center, x: radial, y: -d };
    let mut pts: Vec<V2> = prof.iter().map(|p| V2::new(p.x, -p.y)).collect();
    if polygon_area2(&pts) < 0.0 {
        pts.reverse();
    }
    let region = ProfileRegion { outer: simple_loop(pts), holes: vec![] };
    revolve(&[region], &pf, V2::ZERO, V2::Y, 0.0, std::f64::consts::TAU, tags, owner)
}

/// Section builder: (point, nA, nB, fA, fB, fraction along the edge 0..1) -> ring of
/// (point, surface normal). A zero normal marks a sharp ring vertex: the walls next to it are
/// flat. Between two vertices with normals the wall is shaded smoothly; the normals' sign does
/// not matter (they are turned to the wall's outside).
pub type Section = Box<dyn Fn(V3, V3, V3, V3, V3, f64) -> Vec<(V3, V3)>>;

/// Swept cutter/filler along an edge chain built from per-vertex sections (point, nA, nB, fA, fB).
pub fn edge_tool(chain: &EdgeChain, section: &Section, extend: f64, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    edge_tool_ends(chain, section, [extend, extend], tags, owner)
}

/// As `edge_tool`, with its own overshoot past each end of an open chain (first, last point):
/// see `Topology::tool_end_reach`.
pub fn edge_tool_ends(chain: &EdgeChain, section: &Section, extend: [f64; 2], tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    edge_sweep(chain, section, extend, tags, owner, false)
}

/// Only the swept surface of a round or chamfer (the ring without its corner point), as an open
/// quilt: Optionen ▸ Anhängen ▸ Fläche.
pub fn edge_surface(chain: &EdgeChain, section: &Section, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    edge_sweep(chain, section, [0.0, 0.0], tags, owner, true)
}

fn edge_sweep(chain: &EdgeChain, section: &Section, extend: [f64; 2], tags: &mut TagAllocator, owner: u64, surface_only: bool) -> Vec<CPolygon> {
    let mut pts = chain.points.clone();
    let (mut na, mut nb, mut fa, mut fb) = (chain.n_a.clone(), chain.n_b.clone(), chain.f_a.clone(), chain.f_b.clone());
    if !chain.closed && pts.len() >= 2 {
        let l = pts.len();
        let d0 = safe_norm(pts[0] - pts[1], V3::X);
        let d1 = safe_norm(pts[l - 1] - pts[l - 2], V3::X);
        pts[0] += d0 * extend[0];
        pts[l - 1] += d1 * extend[1];
    }
    if chain.closed {
        pts.push(pts[0]);
        na.push(na[0]);
        nb.push(nb[0]);
        fa.push(fa[0]);
        fb.push(fb[0]);
    }
    let mut acc = vec![0.0];
    for i in 1..pts.len() {
        let l = acc[i - 1] + (pts[i] - pts[i - 1]).length();
        acc.push(l);
    }
    let total = acc.last().copied().unwrap_or(1.0).max(1e-12);
    let sections: Vec<Vec<(V3, V3)>> = (0..pts.len()).map(|i| section(pts[i], na[i], nb[i], fa[i], fb[i], acc[i] / total)).collect();
    let rings: Vec<Vec<V3>> = sections.iter().map(|r| r.iter().map(|q| q.0).collect()).collect();
    let tag = tags.next(owner);
    let m = rings[0].len();
    let mut polys = Vec::new();
    for k in 0..rings.len() - 1 {
        for i in 0..m {
            let i2 = (i + 1) % m;
            // the surface alone runs from the first to the last point after the corner
            if surface_only && (i == 0 || i2 == 0) {
                continue;
            }
            let (a, b, c, d) = (rings[k][i], rings[k][i2], rings[k + 1][i2], rings[k + 1][i]);
            let nrm = safe_norm((b - a).cross(d - a), safe_norm((c - a).cross(d - b), V3::Z));
            let hints = [sections[k][i].1, sections[k][i2].1, sections[k + 1][i2].1, sections[k + 1][i].1];
            let smooth = hints.iter().all(|h| h.length() > 0.5);
            let n_at = |j: usize| if smooth { if hints[j].dot(nrm) < 0.0 { -hints[j] } else { hints[j] } } else { nrm };
            let v = |p: V3, j: usize| CVertex { p, n: n_at(j) };
            polys.extend(csg::quad(v(a, 0), v(b, 1), v(c, 2), v(d, 3), tag));
        }
    }
    if surface_only {
        return polys;
    }
    if !chain.closed {
        let last = rings.len() - 1;
        for (ring, rev) in [(&rings[0], true), (&rings[last], false)] {
            for i in 1..m - 1 {
                let tri = if rev { [ring[0], ring[i + 1], ring[i]] } else { [ring[0], ring[i], ring[i + 1]] };
                if let Some(q) = CPolygon::flat(&tri, tag) {
                    polys.push(q);
                }
            }
        }
    }
    orient_outward(polys)
}

fn slerp_arc(c: V3, u1: V3, u2: V3, r: f64, segments: usize) -> Vec<V3> {
    let ang = u1.dot(u2).clamp(-1.0, 1.0).acos();
    (1..segments)
        .map(|s| {
            let t = s as f64 / segments as f64;
            let v = (((1.0 - t) * ang).sin() * u1 + (t * ang).sin() * u2) / ang.sin().max(1e-9);
            c + v * r
        })
        .collect()
}

/// Arc steps of a round section: about 6° each on a right-angled edge, so the outline of the
/// round stays smooth. Fixed, as every ring of one swept tool needs the same vertex count.
pub const ROUND_SEGMENTS: usize = 15;
/// Segments of a quarter round with Feine Rundungen.
pub const ROUND_SEGMENTS_FINE: usize = 48;

/// Round cutter/filler section; the radius varies linearly from `r0` to `r1` along the edge.
/// The arc carries its exact surface normals, so the round shades smoothly and runs into both
/// faces without a visible seam.
pub fn round_section(r0: f64, r1: f64, convex: bool) -> Section {
    round_section_n(r0, r1, convex, ROUND_SEGMENTS)
}

/// `round_section` with `segments` facets along the arc.
pub fn round_section_n(r0: f64, r1: f64, convex: bool, segments: usize) -> Section {
    Box::new(move |p, n1, n2, _, _, frac| {
        let r = r0 + (r1 - r0) * frac;
        let k = n1.dot(n2).clamp(-0.999, 0.999);
        let s = if convex { -1.0 } else { 1.0 };
        let c = p + (n1 + n2) * (s * r / (1.0 + k));
        let (t1, t2) = (c - s * n1 * r, c - s * n2 * r);
        let corner = p - s * safe_norm(n1 + n2, n1) * r * 0.05;
        let mut ring = vec![(corner, V3::ZERO), (t1, n1)];
        ring.extend(slerp_arc(c, -s * n1, -s * n2, r, segments).into_iter().map(|q| (q, (c - q) / r * s)));
        ring.push((t2, n2));
        ring
    })
}

/// The part of `tool` on the side of the plane through `o` that `n` points to (a mitre cut).
/// The cut face gets `tag`.
pub fn clip_halfspace(tool: &[CPolygon], o: V3, n: V3, tag: u32) -> Vec<CPolygon> {
    let bb = super::csg::bbox(tool);
    let l = bb.diagonal() * 2.0 + (bb.center() - o).length() * 2.0 + 1.0;
    let z = safe_norm(n, V3::Z);
    let x = safe_norm(z.any_orthonormal_vector(), V3::X);
    let y = z.cross(x);
    let at = |u: f64, v: f64, w: f64| o + x * u + y * v + z * w;
    let quad = |a: V3, b: V3, c: V3, d: V3| {
        let nn = (b - a).cross(c - a).normalize();
        CPolygon::new([a, b, c, d].iter().map(|p| CVertex { p: *p, n: nn }).collect(), tag)
    };
    let (lo, hi) = (-l, l);
    let boxp: Vec<CPolygon> = [
        quad(at(lo, lo, 0.0), at(lo, hi, 0.0), at(hi, hi, 0.0), at(hi, lo, 0.0)),
        quad(at(lo, lo, l), at(hi, lo, l), at(hi, hi, l), at(lo, hi, l)),
        quad(at(lo, lo, 0.0), at(hi, lo, 0.0), at(hi, lo, l), at(lo, lo, l)),
        quad(at(hi, lo, 0.0), at(hi, hi, 0.0), at(hi, hi, l), at(hi, lo, l)),
        quad(at(hi, hi, 0.0), at(lo, hi, 0.0), at(lo, hi, l), at(hi, hi, l)),
        quad(at(lo, hi, 0.0), at(lo, lo, 0.0), at(lo, lo, l), at(lo, hi, l)),
    ]
    .into_iter()
    .flatten()
    .collect();
    super::csg::intersect(tool, &boxp)
}

/// Variable round made by a rolling ball (Abrollkugel): the ball's radius changes along the
/// edge, so each section of the envelope is the ball's characteristic circle, tilted against
/// the plane normal to the edge by the radius slope and slightly smaller. `path` is the edge,
/// first to last point, along which the radius runs from `r0` to `r1`.
pub fn round_section_rolling(r0: f64, r1: f64, convex: bool, path: Vec<V3>) -> Section {
    let length: f64 = path.windows(2).map(|w| (w[1] - w[0]).length()).sum::<f64>().max(1e-9);
    let slope = (r1 - r0) / length;
    Box::new(move |p, n1, n2, f1, f2, frac| {
        let r = r0 + (r1 - r0) * frac;
        let mut ring = round_section(r, r, convex)(p, n1, n2, f1, f2, frac);
        let s = if convex { -1.0 } else { 1.0 };
        let kk = n1.dot(n2).clamp(-0.999, 0.999);
        let c = p + (n1 + n2) * (s * r / (1.0 + kk));
        // how the ball centre moves (in this section's plane) as the radius grows
        let g = (n1 + n2) * (s / (1.0 + kk));
        let m = ring.len();
        // the kept side is the union of all balls along the edge: in this plane, each
        // direction u from the centre reaches as far as the farthest ball covers it
        for q in ring.iter_mut().take(m - 1).skip(2) {
            let u = safe_norm(q.0 - c, q.0 - c);
            let ug = u.dot(g);
            let mut rho = r;
            for k in -40..=40 {
                let delta = r * 1.5 * k as f64 / 40.0;
                let dr = slope * delta;
                let rr = r + dr;
                if rr <= 0.0 {
                    continue;
                }
                let disc = (ug * dr).powi(2) - g.length_squared() * dr * dr - delta * delta + rr * rr;
                if disc >= 0.0 {
                    rho = rho.max(ug * dr + disc.sqrt());
                }
            }
            q.0 = c + u * rho;
            q.1 = -u * s;
        }
        ring
    })
}

/// A chord is the distance between tangent points, 2 r sin(half the normal angle).
/// Recompute the radius at each section so a changing dihedral angle keeps the chosen chord.
pub fn round_section_chord(c0: f64, c1: f64, convex: bool, shape: super::corner::CornerShape) -> Section {
    Box::new(move |p, n1, n2, f1, f2, frac| {
        let chord = c0 + (c1 - c0) * frac;
        let radius = chord / (2.0 * (0.5 * n1.dot(n2).clamp(-0.999, 0.999).acos()).sin()).max(1e-6);
        let section = if shape == super::corner::CornerShape::Circular {
            round_section(radius, radius, convex)
        } else {
            round_section_shape(radius, radius, convex, shape)
        };
        section(p, n1, n2, f1, f2, frac)
    })
}

/// Round section with a curvature-continuous corner shape instead of the arc.
pub fn round_section_shape(r0: f64, r1: f64, convex: bool, shape: super::corner::CornerShape) -> Section {
    Box::new(move |p, n1, n2, _, _, frac| {
        let r = r0 + (r1 - r0) * frac;
        let k = n1.dot(n2).clamp(-0.999, 0.999);
        let s = if convex { -1.0 } else { 1.0 };
        let c = p + (n1 + n2) * (s * r / (1.0 + k));
        // from the edge to the tangent points of the circular round
        let (v1, v2) = (c - s * n1 * r - p, c - s * n2 * r - p);
        let half = safe_norm(v1, n1).dot(safe_norm(v2, n2)).clamp(-1.0, 1.0).acos() / 2.0;
        let corner = p - s * safe_norm(n1 + n2, n1) * r * 0.05;
        let curve: Vec<V3> = shape.points(half, 24).into_iter().map(|(a, b)| p + v1 * a + v2 * b).collect();
        // normals: the faces' own at both ends (the curve leaves them tangentially), across the
        // curve's chord in between; edge_tool turns them to the outside
        let along = safe_norm(n1.cross(n2), V3::Z);
        let l = curve.len();
        let mut ring = vec![(corner, V3::ZERO)];
        for i in 0..l {
            let n = if i == 0 {
                n1
            } else if i == l - 1 {
                n2
            } else {
                safe_norm(along.cross(curve[i + 1] - curve[i - 1]), n1)
            };
            ring.push((curve[i], n));
        }
        ring
    })
}

/// Shape of a Creo round section between its two tangent points: a conic (rational quadratic
/// through the edge's corner, rho 0.5 = parabola) or a curvature-continuous (C2) quintic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SectionCurve {
    Conic(f64),
    C2(f64),
}

/// Tangent distance of a circular round of radius `r` from the edge: r tan(θ/2), θ the angle
/// between the face normals.
pub fn round_tangent_distance(r: f64, n1: V3, n2: V3) -> f64 {
    r * (0.5 * n1.dot(n2).clamp(-0.999, 0.999).acos()).tan()
}

/// Round section whose ends lie `dist(p, n1, n2, frac)` = (d1, d2) from the edge on the two
/// surfaces, joined by `curve` (tangent to both surfaces at its ends).
pub fn round_section_curve(dist: Box<dyn Fn(V3, V3, V3, f64) -> (f64, f64)>, convex: bool, curve: SectionCurve) -> Section {
    Box::new(move |p, n1, n2, f1, f2, frac| {
        let (d1, d2) = dist(p, n1, n2, frac);
        let (t1, t2) = (p + f1 * d1, p + f2 * d2);
        let s = if convex { -1.0 } else { 1.0 };
        let corner = p - s * safe_norm(n1 + n2, n1) * d1.max(d2) * 0.05;
        let n = ROUND_SEGMENTS + 1;
        let (pts, ders): (Vec<V3>, Vec<V3>) = (0..=n)
            .map(|i| {
                let u = i as f64 / n as f64;
                match curve {
                    SectionCurve::Conic(rho) => {
                        let rho = rho.clamp(0.05, 0.95);
                        let w = rho / (1.0 - rho);
                        let (b0, b1, b2) = ((1.0 - u) * (1.0 - u), 2.0 * u * (1.0 - u), u * u);
                        let den = b0 + w * b1 + b2;
                        let num = t1 * b0 + p * (w * b1) + t2 * b2;
                        // derivative of num/den
                        let (db0, db1, db2) = (-2.0 * (1.0 - u), 2.0 - 4.0 * u, 2.0 * u);
                        let dnum = t1 * db0 + p * (w * db1) + t2 * db2;
                        let dden = db0 + w * db1 + db2;
                        (num / den, (dnum * den - num * dden) / (den * den))
                    }
                    SectionCurve::C2(rho) => {
                        let rho = rho.clamp(0.05, 0.95);
                        let cp = [t1, t1 + (p - t1) * (rho * 0.5), t1 + (p - t1) * rho, t2 + (p - t2) * rho, t2 + (p - t2) * (rho * 0.5), t2];
                        super::spline::bezier(&cp, u).expect("round section has control points")
                    }
                }
            })
            .unzip();
        let along = safe_norm(n1.cross(n2), safe_norm(f1.cross(f2), V3::Z));
        let mut ring = vec![(corner, V3::ZERO)];
        for i in 0..pts.len() {
            let nrm = if i == 0 {
                n1
            } else if i == pts.len() - 1 {
                n2
            } else {
                safe_norm(along.cross(ders[i]), n1)
            };
            ring.push((pts[i], nrm));
        }
        ring
    })
}

/// Circular round whose radius is computed per section: `radius(p, n1, n2, frac)`.
pub fn round_section_by(radius: Box<dyn Fn(V3, V3, V3, f64) -> f64>, convex: bool) -> Section {
    Box::new(move |p, n1, n2, f1, f2, frac| {
        let r = radius(p, n1, n2, frac).max(1e-6);
        round_section(r, r, convex)(p, n1, n2, f1, f2, frac)
    })
}

/// Chamfer with distances computed per section: `dist(n1, n2, f1, f2)` = (d1, d2).
pub fn chamfer_section_by(dist: Box<dyn Fn(V3, V3, V3, V3) -> (f64, f64)>, convex: bool) -> Section {
    Box::new(move |p, n1, n2, f1, f2, frac| {
        let (d1, d2) = dist(n1, n2, f1, f2);
        chamfer_section(d1, d2, convex)(p, n1, n2, f1, f2, frac)
    })
}

/// Vertex blend where three rounds meet in a corner: the material to take off (convex corner)
/// or to add (concave corner, `normals` negated) so the corner becomes one smooth patch that
/// runs tangentially into all three rounds.
///
/// `normals` are the outward normals of the three faces on the side the tool fills, `radii[k]`
/// the radius of the round along the edge between the two faces other than `k`. With equal
/// radii the patch is the exact sphere octant touching all three faces; with unequal radii each
/// face's distance runs smoothly from one round's radius to the other's (a setback blend) and
/// the patch still meets every round along its arc with the round's own normal.
///
/// The patch is built on the same arc steps as the round sections (`ROUND_SEGMENTS`), so its
/// border vertices lie exactly on the rounds' facet lines: no slivers, no seam lines.
pub fn vertex_blend_tool(corner: V3, normals: [V3; 3], radii: [f64; 3], tags: &mut TagAllocator, owner: u64) -> Option<Vec<CPolygon>> {
    let [n0, n1, n2] = normals;
    let det = n0.dot(n1.cross(n2));
    if det.abs() < 1e-6 || radii.iter().any(|r| !(*r > 0.0)) {
        return None;
    }
    // the point at distance d[i] from face i (inside the faces' corner)
    let solve = |d: [f64; 3]| -> V3 {
        let rhs = [n0.dot(corner) - d[0], n1.dot(corner) - d[1], n2.dot(corner) - d[2]];
        (n1.cross(n2) * rhs[0] + n2.cross(n0) * rhs[1] + n0.cross(n1) * rhs[2]) / det
    };
    let nn = ROUND_SEGMENTS;
    let slerp = |a: V3, b: V3, t: f64| -> V3 {
        let ang = a.dot(b).clamp(-1.0, 1.0).acos();
        if ang < 1e-9 {
            return a;
        }
        (((1.0 - t) * ang).sin() * a + (t * ang).sin() * b) / ang.sin()
    };
    // direction on the spherical triangle n0 n1 n2 at grid point (i0, i1, i2), sum nn: exactly
    // the round sections' slerp on the border
    let dir = |i: [usize; 3]| -> V3 {
        for k in 0..3 {
            if i[k] == 0 {
                let (a, b) = ((k + 1) % 3, (k + 2) % 3);
                return safe_norm(slerp(normals[a], normals[b], i[b] as f64 / nn as f64), normals[a]);
            }
        }
        let w = |x: usize| (std::f64::consts::FRAC_PI_2 * x as f64 / nn as f64).sin();
        safe_norm(n0 * w(i[0]) + n1 * w(i[1]) + n2 * w(i[2]), n0)
    };
    // distance of the patch from face k: runs from one round's radius to the other's
    let reach = |b: [f64; 3], k: usize| -> f64 {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        // near the border b[j] = 0 (round j, between faces k and i) it is radii[j], and so on
        let (wi, wj) = (b[j] * b[j], b[i] * b[i]);
        if wi + wj < 1e-12 {
            0.5 * (radii[i] + radii[j])
        } else {
            (wi * radii[i] + wj * radii[j]) / (wi + wj)
        }
    };
    let point = |u: V3, b: [f64; 3]| -> V3 { solve([0, 1, 2].map(|k| reach(b, k) * (1.0 - u.dot(normals[k])))) };
    let equal = (radii[0] - radii[1]).abs() < 1e-9 && (radii[0] - radii[2]).abs() < 1e-9;
    // grid of the patch: index (i0, i1), i2 = nn - i0 - i1
    let mut verts: Vec<Vec<CVertex>> = vec![];
    for i0 in 0..=nn {
        let mut row = vec![];
        for i1 in 0..=nn - i0 {
            let ii = [i0, i1, nn - i0 - i1];
            let u = dir(ii);
            let b = ii.map(|x| x as f64 / nn as f64);
            let p = point(u, b);
            // the surface normal: the direction itself on a sphere and on the border (where the
            // patch takes over each round's own normal), else across the parametric tangents
            let n = if equal || ii.contains(&0) {
                u
            } else {
                let h = 1e-4;
                let at = |db: [f64; 3]| {
                    let bb = [b[0] + db[0], b[1] + db[1], b[2] + db[2]];
                    let w = |x: f64| (std::f64::consts::FRAC_PI_2 * x).sin();
                    let uu = safe_norm(n0 * w(bb[0]) + n1 * w(bb[1]) + n2 * w(bb[2]), n0);
                    point(uu, bb)
                };
                let (ta, tb) = (at([h, 0.0, -h]) - at([-h, 0.0, h]), at([0.0, h, -h]) - at([0.0, -h, h]));
                let c = ta.cross(tb);
                safe_norm(if c.dot(u) < 0.0 { -c } else { c }, u)
            };
            // the tool's outside faces the material: its normals point against the patch's
            row.push(CVertex { p, n: -n });
        }
        verts.push(row);
    }
    let tag = tags.next(owner);
    let mut polys = vec![];
    let tri = |a: CVertex, b: CVertex, c: CVertex, polys: &mut Vec<CPolygon>| {
        if let Some(mut q) = CPolygon::new(vec![a, b, c], tag) {
            // away from the material, along the tool's normals
            if q.plane.n.dot(a.n + b.n + c.n) < 0.0 {
                q.flip();
                for v in &mut q.v {
                    v.n = -v.n;
                }
            }
            polys.push(q);
        }
    };
    for i0 in 0..nn {
        for i1 in 0..nn - i0 {
            tri(verts[i0][i1], verts[i0 + 1][i1], verts[i0][i1 + 1], &mut polys);
            if i1 + 1 < nn - i0 {
                tri(verts[i0 + 1][i1], verts[i0 + 1][i1 + 1], verts[i0][i1 + 1], &mut polys);
            }
        }
    }
    // the patch's border, once round: (n0 -> n1) where i2 = 0, (n1 -> n2) where i0 = 0, (n2 -> n0) where i1 = 0
    let mut border: Vec<(V3, V3)> = vec![];
    for i1 in 0..nn {
        border.push((verts[nn - i1][i1].p, -verts[nn - i1][i1].n));
    }
    for i2 in 0..nn {
        border.push((verts[0][nn - i2].p, -verts[0][nn - i2].n));
    }
    for i0 in 0..nn {
        border.push((verts[i0][0].p, -verts[i0][0].n));
    }
    // skirts: from the border straight out along the rounds' normals, past the faces; a cap
    // far outside closes the tool
    let reach_out = radii.iter().cloned().fold(0.0, f64::max);
    let out: Vec<V3> = border.iter().map(|(p, n)| *p + *n * reach_out).collect();
    let far = corner + safe_norm(n0 + n1 + n2, n0) * reach_out;
    let tag2 = tags.next(owner);
    let m = border.len();
    let flat = |pts: [V3; 3], polys: &mut Vec<CPolygon>| {
        if let Some(mut q) = CPolygon::flat(&pts, tag2) {
            let c = (pts[0] + pts[1] + pts[2]) / 3.0;
            if q.plane.n.dot(c - corner) < 0.0 {
                q.flip();
            }
            polys.push(q);
        }
    };
    for a in 0..m {
        let b = (a + 1) % m;
        flat([border[a].0, border[b].0, out[b]], &mut polys);
        flat([border[a].0, out[b], out[a]], &mut polys);
        flat([far, out[a], out[b]], &mut polys);
    }
    Some(orient_outward(polys))
}

pub fn chamfer_section(d1: f64, d2: f64, convex: bool) -> Section {
    Box::new(move |p, n1, n2, f1, f2, _| {
        let s = if convex { 1.0 } else { -1.0 };
        let corner = p + s * safe_norm(n1 + n2, n1) * d1.max(d2) * 0.05;
        vec![(corner, V3::ZERO), (p + f1 * d1, V3::ZERO), (p + f2 * d2, V3::ZERO)]
    })
}

/// Moves each planar patch onto a target plane and rebuilds it from its boundary loops.
/// `target(face, normal, offset)` returns the patch's new (normal, offset).
pub fn move_planes(topo: &Topology, target: &dyn Fn(usize, V3, f64) -> (V3, f64)) -> Vec<CPolygon> {
    move_planes_inner(topo, target).0
}

/// As [`move_planes`], but refuses when some vertex cannot sit on all its moved planes at once
/// (e.g. two coincident faces with opposite normals meeting at a corner, which a pure plane
/// offset cannot separate): the result would hold polygons off their own planes.
pub fn move_planes_checked(topo: &Topology, target: &dyn Fn(usize, V3, f64) -> (V3, f64)) -> Result<Vec<CPolygon>, V3> {
    let (out, worst) = move_planes_inner(topo, target);
    match worst {
        Some(p) => Err(p),
        None => Ok(out),
    }
}

fn move_planes_inner(topo: &Topology, target: &dyn Fn(usize, V3, f64) -> (V3, f64)) -> (Vec<CPolygon>, Option<V3>) {
    let polys = &topo.polys;
    let pos = &topo.positions;
    let mut edge_polys: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (pi, p) in polys.iter().enumerate() {
        for i in 0..p.len() {
            let (u, v) = (p[i], p[(i + 1) % p.len()]);
            edge_polys.entry((u.min(v), u.max(v))).or_default().push(pi);
        }
    }
    let mut parent: Vec<usize> = (0..polys.len()).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for ps in edge_polys.values() {
        if ps.len() != 2 {
            continue;
        }
        let (a, b) = (topo.planes[ps[0]], topo.planes[ps[1]]);
        if a.n.dot(b.n) > 1.0 - 1e-9 && (a.w - b.w).abs() < 1e-6 {
            let (ra, rb) = (find(&mut parent, ps[0]), find(&mut parent, ps[1]));
            if ra != rb {
                parent[ra] = rb;
            }
        }
    }
    let mut patches: HashMap<usize, Vec<usize>> = HashMap::new();
    for pi in 0..polys.len() {
        let r = find(&mut parent, pi);
        patches.entry(r).or_default().push(pi);
    }

    let mut rows_at: Vec<Vec<(V3, f64)>> = vec![Vec::new(); pos.len()];
    let mut patch_target: HashMap<usize, (V3, f64)> = HashMap::new();
    for (&root, members) in &patches {
        let pl = topo.planes[members[0]];
        let tgt = target(topo.poly_face[members[0]], pl.n, pl.w);
        patch_target.insert(root, tgt);
        let verts: HashSet<usize> = members.iter().flat_map(|&pi| polys[pi].iter().copied()).collect();
        for v in verts {
            if !rows_at[v].iter().any(|r| r.0.dot(pl.n) > 0.99999) {
                rows_at[v].push(tgt);
            }
        }
    }
    let mut new_pos = pos.clone();
    let mut bad_vertex: Option<V3> = None;
    for vi in 0..pos.len() {
        let rows = &rows_at[vi];
        let k = rows.len();
        if k == 0 {
            continue;
        }
        let p = pos[vi];
        let mut m = vec![0.0; k * k];
        let mut rhs = vec![0.0; k];
        for i in 0..k {
            rhs[i] = rows[i].1 - rows[i].0.dot(p);
            for j in 0..k {
                m[i * k + j] = rows[i].0.dot(rows[j].0) + if i == j { 1e-9 } else { 0.0 };
            }
        }
        if let Some(lam) = solve_dense(&m, &rhs, k) {
            let d = (0..k).fold(V3::ZERO, |s, i| s + rows[i].0 * lam[i]);
            if d.is_finite() {
                new_pos[vi] = p + d;
            }
        }
        // every moved plane through this vertex must still pass through it
        let tol = 1e-6 * (1.0 + p.length());
        if bad_vertex.is_none() && rows.iter().any(|r| (r.0.dot(new_pos[vi]) - r.1).abs() > tol.max(1e-5)) {
            bad_vertex = Some(p);
        }
    }
    let mut out = Vec::new();
    for (root, members) in &patches {
        let member_set: HashSet<usize> = members.iter().copied().collect();
        let mut vnorm: HashMap<usize, V3> = HashMap::new();
        let mut next: HashMap<usize, Vec<usize>> = HashMap::new();
        for &pi in members {
            let p = &polys[pi];
            for i in 0..p.len() {
                vnorm.insert(p[i], topo.vnormals[pi][i]);
                let (u, v) = (p[i], p[(i + 1) % p.len()]);
                let others = edge_polys.get(&(u.min(v), u.max(v))).cloned().unwrap_or_default();
                if others.len() < 2 || others.iter().any(|o| !member_set.contains(o)) {
                    next.entry(u).or_default().push(v);
                }
            }
        }
        let mut loops: Vec<Vec<usize>> = Vec::new();
        let mut guard = 0;
        while let Some(start) = next.iter().find(|(_, v)| !v.is_empty()).map(|(k, _)| *k) {
            let mut lp = vec![start];
            let mut cur = start;
            while guard < 200000 {
                guard += 1;
                let Some(list) = next.get_mut(&cur) else { break };
                let Some(nx) = list.pop() else { break };
                if nx == start {
                    break;
                }
                lp.push(nx);
                cur = nx;
            }
            if lp.len() >= 3 {
                loops.push(lp);
            }
            if guard >= 200000 {
                break;
            }
        }
        let tgt = patch_target[root];
        let fr = Frame::from_normal(new_pos[loops.first().map(|l| l[0]).unwrap_or(0)], tgt.0);
        let (mut outers, mut holes): (Vec<Vec<usize>>, Vec<Vec<usize>>) = (vec![], vec![]);
        for l in loops {
            let n = l.len();
            let simp: Vec<usize> = (0..n)
                .filter(|&i| {
                    let (a, b, c) = (pos[l[(i + n - 1) % n]], pos[l[i]], pos[l[(i + 1) % n]]);
                    safe_norm(b - a, V3::X).cross(safe_norm(c - b, V3::X)).length() > 1e-9
                })
                .map(|i| l[i])
                .collect();
            if simp.len() < 3 {
                continue;
            }
            let pts2: Vec<V2> = simp.iter().map(|&v| fr.to_local(new_pos[v])).collect();
            if polygon_area2(&pts2) > 0.0 {
                outers.push(simp)
            } else {
                holes.push(simp)
            }
        }
        let tag = topo.tags[members[0]];
        let single = outers.len() == 1;
        for o in &outers {
            let o2: Vec<V2> = o.iter().map(|&v| fr.to_local(new_pos[v])).collect();
            let hs: Vec<&Vec<usize>> = holes.iter().filter(|h| single || point_in_polygon2(fr.to_local(new_pos[h[0]]), &o2)).collect();
            let all: Vec<usize> = o.iter().copied().chain(hs.iter().flat_map(|h| h.iter().copied())).collect();
            let h2: Vec<Vec<V2>> = hs.iter().map(|h| h.iter().map(|&v| fr.to_local(new_pos[v])).collect()).collect();
            let pl = CPlane { n: tgt.0, w: tgt.1 };
            for [a, b, c] in triangulate(&o2, &h2) {
                let v: Vec<CVertex> = [all[a], all[b], all[c]].iter().map(|&i| CVertex { p: new_pos[i], n: *vnorm.get(&i).unwrap_or(&tgt.0) }).collect();
                out.push(CPolygon { v, plane: pl, tag });
            }
        }
    }
    (out, bad_vertex)
}

/// Distance from `p` to the segment a–b.
fn seg_dist(p: V3, a: V3, b: V3) -> f64 {
    let ab = b - a;
    let l = ab.length_squared();
    let t = if l > 0.0 { ((p - a).dot(ab) / l).clamp(0.0, 1.0) } else { 0.0 };
    (a + ab * t - p).length()
}

/// The convex hull of `pts` as outward polygons (None when the points span no volume).
fn hull_polys(pts: &[V3], tag: u32) -> Option<Vec<CPolygon>> {
    // merge points closer than a small fraction of the piece's size (near duplicates make the
    // incremental hull unreliable)
    let mut lo = V3::splat(f64::INFINITY);
    let mut hi = V3::splat(f64::NEG_INFINITY);
    for p in pts {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let size = (hi - lo).length();
    if !(size > 0.0) || !size.is_finite() {
        return None;
    }
    let merge = size * 1e-6;
    let mut uniq: Vec<V3> = vec![];
    for p in pts {
        if !uniq.iter().any(|q| (*q - *p).length() < merge) {
            uniq.push(*p);
        }
    }
    let h = super::hull::hull3(&uniq)?;
    // a valid piece: positive volume, closed (every edge used twice in opposite directions),
    // every input point inside
    if !(h.volume() > size * size * size * 1e-9) {
        return None;
    }
    let mut edges: HashMap<(usize, usize), i32> = HashMap::new();
    for t in &h.tris {
        for k in 0..3 {
            *edges.entry((t[k], t[(k + 1) % 3])).or_default() += 1;
        }
    }
    if edges.iter().any(|(&(a, b), &c)| c != 1 || edges.get(&(b, a)) != Some(&1)) {
        return None;
    }
    let normals = h.face_normals();
    for (t, n) in h.tris.iter().zip(&normals) {
        let a = h.points[t[0]];
        if uniq.iter().any(|q| (*q - a).dot(*n) > size * 1e-7) {
            return None;
        }
    }
    let out: Vec<CPolygon> = h.tris.iter().filter_map(|t| CPolygon::flat(&[h.points[t[0]], h.points[t[1]], h.points[t[2]]], tag)).collect();
    (out.len() == h.tris.len() && out.len() >= 4).then_some(out)
}

/// Balanced union of many bodies (keeps the BSP trees small).
fn union_all(mut parts: Vec<Vec<CPolygon>>) -> Vec<CPolygon> {
    while parts.len() > 1 {
        let mut next = Vec::with_capacity(parts.len() / 2 + 1);
        let mut it = parts.into_iter();
        while let Some(a) = it.next() {
            match it.next() {
                Some(b) => next.push(csg::union(&a, &b)),
                None => next.push(a),
            }
        }
        parts = next;
    }
    parts.pop().unwrap_or_default()
}

/// The wall region of a shell as a union of convex pieces, for parts where a pure plane offset
/// cannot work (see [`move_planes_checked`]): the region within each kept face's thickness of
/// its surface, measured like a plane offset (mitred at edges and corners). `thick(face)` gives
/// a face's thickness, None for a removed (open) face. Inward walls lie inside the part
/// (intersect them with it); outward walls lie outside (subtract the part from them).
///
/// Pieces: a column under every surface polygon; at every edge between two faces the region
/// between the surfaces and the point where both offset planes meet (or, next to an open face,
/// where the offset plane meets the open face's plane); at every vertex the hull of the vertex,
/// its offset points and these meeting points.
pub fn shell_walls(topo: &Topology, thick: &dyn Fn(usize) -> Option<f64>, outward: bool) -> Vec<CPolygon> {
    let s = if outward { -1.0 } else { 1.0 };
    let tag = topo.tags.first().copied().unwrap_or(0);
    let tol = (topo.bbox.diagonal() * 1e-7).max(1e-7);
    let n_of = |pi: usize| topo.planes[pi].n * s;
    let th_of = |pi: usize| thick(topo.poly_face[pi]);
    let mut parts: Vec<Vec<CPolygon>> = vec![];
    // columns (reaching a little past the surface so the wall shares no face with the part)
    for (pi, p) in topo.polys.iter().enumerate() {
        let Some(th) = th_of(pi) else { continue };
        let n = n_of(pi);
        let eps = th * 0.01;
        let mut pts: Vec<V3> = vec![];
        for &v in p {
            let q = topo.positions[v];
            pts.push(q + n * eps);
            pts.push(q - n * th);
        }
        if let Some(h) = hull_polys(&pts, tag) {
            parts.push(h);
        }
    }
    // meeting point of two offset planes through an edge point e (in the plane across the edge)
    let meet = |e: V3, na: V3, ta: f64, nb: V3, tb: f64| -> Option<V3> {
        let c = na.dot(nb);
        let det = 1.0 - c * c;
        if det < 1e-6 {
            return None;
        }
        let m = e - na * ((ta - c * tb) / det) - nb * ((tb - c * ta) / det);
        ((m - e).length() <= 3.0 * ta.max(tb)).then_some(m)
    };
    // where the offset plane of a (thickness ta) meets the open face plane b, across the edge d
    let reach = |e: V3, d: V3, na: V3, ta: f64, nb: V3| -> Option<V3> {
        let ua = d.cross(na);
        let k = nb.dot(ua);
        if k.abs() < 1e-6 {
            return None;
        }
        let m = e - na * ta + ua * (ta * na.dot(nb) / k);
        ((m - e).length() <= 3.0 * ta).then_some(m)
    };
    // edges: every polygon edge against every polygon of another plane that holds it
    let mut corner_pts: HashMap<usize, Vec<V3>> = HashMap::new();
    for (pi, p) in topo.polys.iter().enumerate() {
        for i in 0..p.len() {
            let (iu, iv) = (p[i], p[(i + 1) % p.len()]);
            let (u, v) = (topo.positions[iu], topo.positions[iv]);
            let d = v - u;
            if d.length() < tol {
                continue;
            }
            let d = d.normalize();
            let mid = (u + v) * 0.5;
            for (qi, q) in topo.polys.iter().enumerate() {
                if qi <= pi && th_of(qi).is_some() && th_of(pi).is_some() {
                    // both kept: each pair once
                    if qi == pi {
                        continue;
                    }
                }
                if qi == pi {
                    continue;
                }
                let (a, b) = (topo.planes[pi], topo.planes[qi]);
                if a.n.dot(b.n) > 1.0 - 1e-9 {
                    continue;
                }
                if (b.n.dot(u) - b.w).abs() > tol * 10.0 || (b.n.dot(v) - b.w).abs() > tol * 10.0 {
                    continue;
                }
                if !(0..q.len()).any(|k| seg_dist(mid, topo.positions[q[k]], topo.positions[q[(k + 1) % q.len()]]) < tol * 10.0) {
                    continue;
                }
                let (na, nb) = (n_of(pi), n_of(qi));
                let mut pts: Vec<V3> = vec![];
                let mut extra: Vec<V3> = vec![];
                match (th_of(pi), th_of(qi)) {
                    (Some(ta), Some(tb)) => {
                        if qi < pi {
                            continue;
                        }
                        for e in [u, v] {
                            pts.extend([e + (na + nb) * (ta.min(tb) * 0.01), e - na * ta, e - nb * tb]);
                            if let Some(m) = meet(e, na, ta, nb, tb) {
                                pts.push(m);
                                extra.push(m);
                            }
                        }
                    }
                    (Some(ta), None) => {
                        for e in [u, v] {
                            pts.extend([e + na * (ta * 0.01), e - na * ta]);
                            if let Some(m) = reach(e, d, na, ta, nb) {
                                pts.push(m);
                                extra.push(m);
                            }
                        }
                    }
                    _ => continue,
                }
                for (k, iw) in [iu, iv].into_iter().enumerate() {
                    let c = corner_pts.entry(iw).or_default();
                    c.extend(extra.iter().skip(k).step_by(2).copied());
                }
                if let Some(h) = hull_polys(&pts, tag) {
                    parts.push(h);
                }
            }
        }
    }
    // corners
    let mut incident: HashMap<usize, Vec<usize>> = HashMap::new();
    for (pi, p) in topo.polys.iter().enumerate() {
        for &v in p {
            incident.entry(v).or_default().push(pi);
        }
    }
    for (vi, ps) in &incident {
        let q = topo.positions[*vi];
        let mut pts = vec![q];
        let mut planes: Vec<(V3, f64)> = vec![];
        for &pi in ps {
            let Some(th) = th_of(pi) else { continue };
            let n = n_of(pi);
            if !planes.iter().any(|(m, t)| m.dot(n) > 1.0 - 1e-9 && (t - th).abs() < 1e-12) {
                planes.push((n, th));
                pts.push(q - n * th);
                pts.push(q + n * (th * 0.01));
            }
        }
        if planes.len() < 2 {
            continue;
        }
        for i in 0..planes.len() {
            for j in i + 1..planes.len() {
                if let Some(m) = meet(q, planes[i].0, planes[i].1, planes[j].0, planes[j].1) {
                    pts.push(m);
                }
                // where three offset planes meet (the mitred corner)
                for k in j + 1..planes.len() {
                    let ((n1, t1), (n2, t2), (n3, t3)) = (planes[i], planes[j], planes[k]);
                    let det = n1.dot(n2.cross(n3));
                    if det.abs() < 1e-6 {
                        continue;
                    }
                    let (b1, b2, b3) = (n1.dot(q) - t1, n2.dot(q) - t2, n3.dot(q) - t3);
                    let x = (n2.cross(n3) * b1 + n3.cross(n1) * b2 + n1.cross(n2) * b3) / det;
                    if (x - q).length() <= 3.0 * t1.max(t2).max(t3) {
                        pts.push(x);
                    }
                }
            }
        }
        if let Some(c) = corner_pts.get(vi) {
            pts.extend(c.iter().copied());
        }
        if let Some(h) = hull_polys(&pts, tag) {
            parts.push(h);
        }
    }
    union_all(parts)
}

/// Like [`loft`], but with its own section at every station (variable section sweep): station k
/// maps `sections[k]` through `rings[k]`. All sections must have the same loops with the same
/// point counts (the caller checks).
pub fn loft_varying(sections: &[Vec<ProfileRegion>], rings: &[Box<dyn Fn(V2) -> V3>], closed: bool, tags: &mut TagAllocator, owner: u64) -> Vec<CPolygon> {
    let n = rings.len();
    if n < 2 || sections.len() != n || sections[0].is_empty() {
        return vec![];
    }
    let mut polys = Vec::new();
    for (ri, region) in sections[0].iter().enumerate() {
        let loop_at = |k: usize, li: usize| -> &ProfileLoop {
            let r = &sections[k][ri];
            if li == 0 {
                &r.outer
            } else {
                &r.holes[li - 1]
            }
        };
        for li in 0..=region.holes.len() {
            let m = loop_at(0, li).pts.len();
            let tag = tags.next(owner);
            let vert = |k: usize, i: usize| -> CVertex {
                let lp = loop_at(k, li);
                let (na, _) = lp.normals(i);
                let p = rings[k](lp.pts[i]);
                CVertex { p, n: safe_norm(rings[k](lp.pts[i] + na) - p, V3::Z) }
            };
            let ring_count = if closed { n } else { n - 1 };
            for k in 0..ring_count {
                let k2 = (k + 1) % n;
                for i in 0..m {
                    let i2 = (i + 1) % m;
                    polys.extend(csg::quad(vert(k, i), vert(k, i2), vert(k2, i2), vert(k2, i), tag));
                }
            }
        }
        if !closed {
            let (c0, c1) = (tags.next(owner), tags.next(owner));
            for (k, c, flip) in [(0usize, c0, true), (n - 1, c1, false)] {
                let r = &sections[k][ri];
                let holes: Vec<Vec<V2>> = r.holes.iter().map(|h| h.pts.clone()).collect();
                let tri = triangulate(&r.outer.pts, &holes);
                let flat: Vec<V2> = std::iter::once(&r.outer).chain(r.holes.iter()).flat_map(|l| l.pts.iter().copied()).collect();
                for [a, b, cc] in tri {
                    let pts = if flip { [rings[k](flat[a]), rings[k](flat[cc]), rings[k](flat[b])] } else { [rings[k](flat[a]), rings[k](flat[b]), rings[k](flat[cc])] };
                    if let Some(q) = CPolygon::flat(&pts, c) {
                        polys.push(q);
                    }
                }
            }
        }
    }
    orient_outward(polys)
}

/// The region a convex tool passes through while it moves through `poses` (rigid motions,
/// close together): the union of the hulls of the tool at consecutive poses. `tool` are the
/// tool's vertices. Exact for the polyhedral tool when it only translates between poses; when
/// it turns, a hull differs from the true swept region by at most the chord sagitta of the
/// tool's points. None when a hull cannot be built.
pub fn convex_sweep(tool: &[V3], poses: &[Xform], tags: &mut TagAllocator, owner: u64) -> Option<Vec<CPolygon>> {
    if poses.len() < 2 || tool.len() < 4 {
        return None;
    }
    let tag = tags.next(owner);
    let placed: Vec<Vec<V3>> = poses.iter().map(|x| tool.iter().map(|p| x.point(*p)).collect()).collect();
    let mut parts = Vec::with_capacity(poses.len() - 1);
    for w in placed.windows(2) {
        let pts: Vec<V3> = w[0].iter().chain(w[1].iter()).copied().collect();
        parts.push(hull_polys(&pts, tag)?);
    }
    Some(union_all(parts))
}

/// Section placements for a sweep whose section plane at segment j is spanned by `x[j]`, `y[j]`
/// (normal n = x × y, not parallel to the segment): at a vertex the section is projected along
/// the segment's direction onto the plane bisecting the neighbouring section planes, so the
/// walls of neighbouring segments meet. For a constant section plane this is a pure translation.
pub fn sweep_rings_framed(path: &[V3], closed: bool, x: &[V3], y: &[V3]) -> Vec<Box<dyn Fn(V2) -> V3>> {
    let n = path.len();
    let s = if closed { n } else { n - 1 };
    let dseg: Vec<V3> = (0..s).map(|j| safe_norm(path[(j + 1) % n] - path[j], V3::Z)).collect();
    let nseg: Vec<V3> = (0..s).map(|j| safe_norm(x[j].cross(y[j]), dseg[j])).collect();
    let mut rings: Vec<Box<dyn Fn(V2) -> V3>> = Vec::new();
    for k in 0..n {
        let seg_in = if closed { Some((k + s - 1) % s) } else if k > 0 { Some(k - 1) } else { None };
        let seg_out = if closed { Some(k % s) } else if k < s { Some(k) } else { None };
        let base = seg_in.or(seg_out).unwrap();
        let (d, xx, yy, origin) = (dseg[base], x[base], y[base], path[k]);
        let m = match (seg_in, seg_out) {
            (Some(i), Some(o)) => {
                // orient both normals along travel before bisecting
                let (a, b) = (nseg[i] * nseg[i].dot(dseg[i]).signum(), nseg[o] * nseg[o].dot(dseg[o]).signum());
                Some(safe_norm(a + b, b))
            }
            _ => None,
        };
        rings.push(Box::new(move |q: V2| {
            let p = origin + xx * q.x + yy * q.y;
            match m {
                Some(m) => {
                    let den = d.dot(m);
                    if den.abs() < 1e-9 {
                        p
                    } else {
                        p + d * (-(p - origin).dot(m) / den)
                    }
                }
                None => p,
            }
        }));
    }
    rings
}
