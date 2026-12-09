//! Bodies built straight from sketch profiles: extrusions (planes and cylinders on the sides,
//! the profile as caps) and revolutions (cylinders, cones, spheres, tori and planes, split
//! into slices of at most half a turn, with the profile as caps when not closed).
//!
//! Tags follow the polygon builders exactly (same order, same sharing), so faces keep the
//! identity references to them depend on.

use super::geom::*;
use super::profile::{exact_loop, ExactLoop, Seg2};
use super::topo::*;
use crate::kernel::builders::TagAllocator;
use crate::kernel::math::*;
use crate::sketch::sketch::{ProfileLoop, ProfileRegion};
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

/// A profile piece in the sketch plane as a 3D curve (h along the plane normal).
fn lift(seg: &Seg2, frame: &Frame, h: f64) -> (Curve, f64, f64) {
    let w = |p: V2| frame.to_world_h(p, h);
    match seg {
        Seg2::Line(a, b) => {
            let (pa, pb) = (w(*a), w(*b));
            ((Curve::Line { p: pa, d: safe_norm(pb - pa, frame.x) }), 0.0, (pb - pa).length())
        }
        Seg2::Arc { c, r, a0, sweep } => (Curve::Circle { c: w(*c), x: frame.x, y: frame.y, r: *r }, *a0, a0 + sweep),
        Seg2::Poly(p) => (Curve::Poly { pts: p.iter().map(|q| w(*q)).collect() }, 0.0, (p.len() - 1) as f64),
    }
}

/// +1 when the right-hand side of the loop's direction is outside the material.
fn out_sign(is_outer: bool, area: f64) -> f64 {
    if is_outer == (area > 0.0) {
        1.0
    } else {
        -1.0
    }
}

/// The exact loops of a region (outer first) and each piece's tag. `per_entity_lines` gives
/// straight segments of one entity a common tag (as revolve does); extrude gives each its own.
fn region_loops(region: &ProfileRegion, tags: &mut TagAllocator, owner: u64, per_entity_lines: bool) -> Option<Vec<(ExactLoop, Vec<u32>)>> {
    let loops: Vec<&ProfileLoop> = std::iter::once(&region.outer).chain(region.holes.iter()).collect();
    let mut out = vec![];
    for lp in loops {
        // tags exactly as the polygon builders hand them out
        let mut ent_tag: HashMap<i64, u32> = HashMap::new();
        let seg_tags: Vec<u32> = (0..lp.pts.len())
            .map(|i| {
                if per_entity_lines || lp.seg_rad[i].is_some() {
                    *ent_tag.entry(lp.seg_ent[i]).or_insert_with(|| tags.next(owner))
                } else {
                    tags.next(owner)
                }
            })
            .collect();
        let ex = exact_loop(lp)?;
        let t: Vec<u32> = ex.first_seg.iter().map(|&s| seg_tags[s]).collect();
        out.push((ex, t));
    }
    Some(out)
}

/// The profile extruded along the frame normal from height z0 to z1 (no taper).
pub fn extrude(regions: &[ProfileRegion], frame: &Frame, z0: f64, z1: f64, tags: &mut TagAllocator, owner: u64) -> Option<Body> {
    let (lo, hi) = (z0.min(z1), z0.max(z1));
    if hi - lo < 1e-9 {
        return None;
    }
    let z = frame.z();
    let cap_lo = tags.next(owner);
    let cap_hi = tags.next(owner);
    let mut b = Body::default();
    let mut lo_loops: Vec<Vec<(usize, bool)>> = vec![];
    let mut hi_loops: Vec<Vec<(usize, bool)>> = vec![];
    let mut cap_faces: Vec<(Vec<Vec<(usize, bool)>>, Vec<Vec<(usize, bool)>>, V2)> = vec![];
    for region in regions {
        let loops = region_loops(region, tags, owner, false)?;
        lo_loops.clear();
        hi_loops.clear();
        for (li, (lp, ptags)) in loops.iter().enumerate() {
            let k = lp.segs.len();
            let vb: Vec<usize> = lp.segs.iter().map(|s| b.add_vertex(frame.to_world_h(s.start(), lo))).collect();
            let vt: Vec<usize> = lp.segs.iter().map(|s| b.add_vertex(frame.to_world_h(s.start(), hi))).collect();
            let mut eb = vec![];
            let mut et = vec![];
            for (j, s) in lp.segs.iter().enumerate() {
                let (c, t0, t1) = lift(s, frame, lo);
                eb.push(b.add_edge(c, t0, t1, vb[j], vb[(j + 1) % k]));
                let (c, t0, t1) = lift(s, frame, hi);
                et.push(b.add_edge(c, t0, t1, vt[j], vt[(j + 1) % k]));
            }
            let ev: Vec<usize> = (0..k)
                .map(|j| {
                    let p = b.vertices[vb[j]].p;
                    b.add_edge(Curve::Line { p, d: z }, 0.0, hi - lo, vb[j], vt[j])
                })
                .collect();
            let sign = out_sign(li == 0, lp.area);
            for (j, s) in lp.segs.iter().enumerate() {
                let surf = match s {
                    Seg2::Line(a, bb) => Surface::Plane { o: frame.to_world_h(*a, lo), x: safe_norm(frame.dir_to_world(*bb - *a), frame.x), y: z },
                    Seg2::Arc { c, r, .. } => Surface::Cylinder { o: frame.to_world_h(*c, lo), x: frame.x, y: frame.y, z, r: *r },
                    Seg2::Poly(p) => Surface::Extruded { base: p.iter().map(|q| frame.to_world_h(*q, lo)).collect(), d: z },
                };
                let inside = frame.to_world_h(s.at(0.5), (lo + hi) / 2.0);
                let outward = frame.dir_to_world(perp_right(s.tangent(0.5))) * sign;
                b.add_face(surf, inside, outward, ptags[j], vec![vec![(eb[j], true), (ev[(j + 1) % k], true), (et[j], false), (ev[j], false)]]);
            }
            lo_loops.push(eb.iter().map(|&e| (e, true)).collect());
            hi_loops.push(et.iter().map(|&e| (e, true)).collect());
        }
        cap_faces.push((lo_loops.clone(), hi_loops.clone(), loops[0].0.segs[0].start()));
    }
    for (l, h, p) in cap_faces {
        b.add_face(Surface::Plane { o: frame.origin + z * lo, x: frame.x, y: frame.y }, frame.to_world_h(p, lo), -z, cap_lo, l);
        b.add_face(Surface::Plane { o: frame.origin + z * hi, x: frame.x, y: frame.y }, frame.to_world_h(p, hi), z, cap_hi, h);
    }
    Some(b)
}

/// The profile turned about the axis through axis_p along axis_d (sketch coordinates) from
/// angle a0 to a1.
pub fn revolve(regions: &[ProfileRegion], frame: &Frame, axis_p: V2, axis_d: V2, a0: f64, a1: f64, tags: &mut TagAllocator, owner: u64) -> Option<Body> {
    let a = frame.to_world(axis_p);
    let u = safe_norm(frame.dir_to_world(axis_d), V3::Y);
    let sweep = a1 - a0;
    if sweep.abs() < 1e-9 || sweep.abs() > TAU + 1e-9 {
        return None;
    }
    let full = (sweep.abs() - TAU).abs() < 1e-9;
    let ns = ((sweep.abs() / PI) - 1e-9).ceil().max(1.0) as usize;
    let alpha = |k: usize| a0 + sweep * k as f64 / ns as f64;
    let slice = |k: usize| if full { k % ns } else { k };
    let rot = |p: V3, t: f64| rotate_point(p, a, u, t);
    let rotv = |v: V3, t: f64| rotate_vec(v, u, t);
    // (ρ, h) of a sketch point; the radial direction X is that of the profile
    let radial = |q: V2| {
        let d = frame.to_world(q) - a;
        let h = d.dot(u);
        (d - u * h, h)
    };
    let mut xdir = None;
    for r in regions {
        for p in r.outer.pts.iter().chain(r.holes.iter().flat_map(|h| h.pts.iter())) {
            let (rv, _) = radial(*p);
            if rv.length() > 1e-7 {
                xdir = Some(rv.normalize());
                break;
            }
        }
        if xdir.is_some() {
            break;
        }
    }
    let x = xdir?;
    let y = u.cross(x);
    let rho_h = |q: V2| -> Option<V2> {
        let (rv, h) = radial(q);
        if rv.dot(y).abs() > 1e-7 * (1.0 + rv.length()) || rv.dot(x) < -1e-7 {
            return None;
        }
        Some(V2::new(rv.dot(x).max(0.0), h))
    };
    let on_axis = |q: V2| radial(q).0.length() < 1e-7;
    let sg = sweep.signum();
    let mut b = Body::default();
    for (ri, region) in regions.iter().enumerate() {
        let loops = region_loops(region, tags, owner, true)?;
        let mut verts: HashMap<(usize, usize, usize), usize> = HashMap::new();
        let mut merid: HashMap<(usize, usize, usize), usize> = HashMap::new();
        let mut cap_loops: [Vec<Vec<(usize, bool)>>; 2] = [vec![], vec![]];
        for (li, (lp, ptags)) in loops.iter().enumerate() {
            let segs = &lp.segs;
            let k = segs.len();
            for s in segs {
                for f in [0.0, 0.5, 1.0] {
                    rho_h(s.at(f))?;
                }
            }
            let axis_v: Vec<bool> = segs.iter().map(|s| on_axis(s.start())).collect();
            let axis_seg = |j: usize| matches!(segs[j], Seg2::Line(..)) && axis_v[j] && axis_v[(j + 1) % k];
            let mut vert = |b: &mut Body, j: usize, kk: usize| -> usize {
                let key = (li, j, if axis_v[j] { usize::MAX } else { slice(kk) });
                *verts.entry(key).or_insert_with(|| {
                    let p = frame.to_world(segs[j].start());
                    b.add_vertex(if axis_v[j] { p } else { rot(p, alpha(kk)) })
                })
            };
            // vertices first (the closure above borrows verts)
            let mut vid: HashMap<(usize, usize), usize> = HashMap::new();
            for j in 0..k {
                for kk in 0..=ns {
                    vid.insert((j, kk), vert(&mut b, j, kk));
                }
            }
            let mut meridian = |b: &mut Body, s: usize, kk: usize| -> usize {
                let key = (li, s, if axis_seg(s) { usize::MAX } else { slice(kk) });
                if let Some(&e) = merid.get(&key) {
                    return e;
                }
                let (c, t0, t1) = lift(&segs[s], frame, 0.0);
                let c = if axis_seg(s) { c } else { c.mapped(&|p| rot(p, alpha(kk)), &|v| rotv(v, alpha(kk))) };
                let e = b.add_edge(c, t0, t1, vid[&(s, kk)], vid[&((s + 1) % k, kk)]);
                merid.insert(key, e);
                e
            };
            let mut par: HashMap<(usize, usize), usize> = HashMap::new();
            for j in 0..k {
                if axis_v[j] {
                    continue;
                }
                let q = rho_h(segs[j].start())?;
                for kk in 0..ns {
                    let c = Curve::Circle { c: a + u * q.y, x, y, r: q.x };
                    let e = b.add_edge(c, alpha(kk), alpha(kk + 1), vid[&(j, kk)], vid[&(j, kk + 1)]);
                    par.insert((j, kk), e);
                }
            }
            let sign = out_sign(li == 0, lp.area);
            for s in 0..k {
                if axis_seg(s) {
                    continue;
                }
                let o_at = |h: f64| a + u * h;
                let surf = match &segs[s] {
                    Seg2::Line(p, q) => {
                        let (p, q) = (rho_h(*p)?, rho_h(*q)?);
                        let d = q - p;
                        let scale = 1.0 + p.length() + q.length();
                        if d.x.abs() < 1e-12 * scale {
                            Surface::Cylinder { o: a, x, y, z: u, r: p.x }
                        } else if d.y.abs() < 1e-12 * scale {
                            Surface::Plane { o: o_at(p.y), x, y }
                        } else {
                            Surface::Cone { o: o_at(p.y), x, y, z: u, r0: p.x, k: d.x / d.y }
                        }
                    }
                    Seg2::Arc { c, r, .. } => {
                        let (rv, h) = radial(*c);
                        if rv.length() < 1e-9 * (1.0 + r) {
                            Surface::Sphere { o: o_at(h), x, y, z: u, r: *r }
                        } else if rv.dot(y).abs() > 1e-7 * (1.0 + rv.length()) {
                            return None;
                        } else {
                            Surface::Torus { o: o_at(h), x, y, z: u, major: rv.dot(x), minor: *r }
                        }
                    }
                    Seg2::Poly(p) => Surface::Revolved { o: a, x, y, z: u, prof: p.iter().map(|q| rho_h(*q)).collect::<Option<Vec<_>>>()? },
                };
                if let Surface::Torus { major, .. } = surf {
                    if major < 0.0 {
                        return None;
                    }
                }
                let n = (s + 1) % k;
                for kk in 0..ns {
                    let am = (alpha(kk) + alpha(kk + 1)) / 2.0;
                    let inside = rot(frame.to_world(segs[s].at(0.5)), am);
                    let outward = rotv(frame.dir_to_world(perp_right(segs[s].tangent(0.5))) * sign, am);
                    let mut lp = vec![(meridian(&mut b, s, kk), true)];
                    if !axis_v[n] {
                        lp.push((par[&(n, kk)], true));
                    }
                    lp.push((meridian(&mut b, s, kk + 1), false));
                    if !axis_v[s] {
                        lp.push((par[&(s, kk)], false));
                    }
                    b.add_face(surf.clone(), inside, outward, ptags[s], vec![lp]);
                }
            }
            if !full {
                for (ci, kk) in [0, ns].into_iter().enumerate() {
                    cap_loops[ci].push((0..k).map(|s| (meridian(&mut b, s, kk), true)).collect());
                }
            }
        }
        if !full {
            let c0 = tags.next(owner);
            let c1 = tags.next(owner);
            let p0 = frame.to_world(loops[0].0.segs[0].start());
            for (ci, (kk, tag)) in [(0, c0), (ns, c1)].into_iter().enumerate() {
                let al = alpha(kk);
                let out = rotv(y, al) * if ci == 0 { -sg } else { sg };
                b.add_face(Surface::Plane { o: a, x: rotv(x, al), y: u }, rot(p0, al), out, tag, std::mem::take(&mut cap_loops[ci]));
            }
        }
        let _ = ri;
    }
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::builders::simple_loop;
    use crate::kernel::brep::tess::tessellate;
    use crate::kernel::csg::signed_volume;

    fn circle(c: V2, r: f64, n: usize, ent: i64) -> ProfileLoop {
        let pts: Vec<V2> = (0..n).map(|k| c + V2::new((TAU * k as f64 / n as f64).cos(), (TAU * k as f64 / n as f64).sin()) * r).collect();
        let rad = (0..n).map(|k| Some((safe_norm2(pts[k] - c, V2::X), safe_norm2(pts[(k + 1) % n] - c, V2::X)))).collect();
        ProfileLoop { pts, seg_ent: vec![ent; n], seg_rad: rad }
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> ProfileLoop {
        simple_loop(vec![V2::new(x0, y0), V2::new(x1, y0), V2::new(x1, y1), V2::new(x0, y1)])
    }

    /// Every polygon edge is matched by one running the other way.
    fn watertight(polys: &[crate::kernel::csg::CPolygon]) -> bool {
        let key = |p: V3| ((p.x * 1e6).round() as i64, (p.y * 1e6).round() as i64, (p.z * 1e6).round() as i64);
        let mut m: HashMap<((i64, i64, i64), (i64, i64, i64)), i64> = HashMap::new();
        for p in polys {
            let n = p.v.len();
            for i in 0..n {
                let (a, b) = (key(p.v[i].p), key(p.v[(i + 1) % n].p));
                if a == b {
                    continue;
                }
                *m.entry((a, b)).or_default() += 1;
                *m.entry((b, a)).or_default() -= 1;
            }
        }
        // T-junctions show as unmatched pieces; count directed pieces per undirected edge
        m.values().all(|v| *v == 0)
    }

    #[test]
    fn extruded_plate_with_hole_is_exact() {
        let region = ProfileRegion { outer: rect(0.0, 0.0, 40.0, 20.0), holes: vec![circle(V2::new(20.0, 10.0), 5.0, 64, 9).reversed()] };
        let mut tags = TagAllocator::default();
        let b = extrude(&[region], &Frame::WORLD, 0.0, 10.0, &mut tags, 1).unwrap();
        b.validate().unwrap();
        // 4 planar sides + 2 half cylinders + 2 caps
        assert_eq!(b.faces.len(), 8);
        assert_eq!(b.faces.iter().filter(|f| matches!(f.surface, Surface::Cylinder { r, .. } if (r - 5.0).abs() < 1e-12)).count(), 2);
        // both halves of the hole share the circle's tag
        let cyl: Vec<u32> = b.faces.iter().filter(|f| matches!(f.surface, Surface::Cylinder { .. })).map(|f| f.tag).collect();
        assert_eq!(cyl[0], cyl[1]);
        let polys = tessellate(&b, &TessOptions::default());
        let v = signed_volume(&polys);
        let exact = 40.0 * 20.0 * 10.0 - PI * 25.0 * 10.0;
        assert!((v - exact).abs() / exact < 2e-3, "{} vs {}", v, exact);
        assert!(watertight(&polys));
    }

    #[test]
    fn tags_match_the_polygon_builder() {
        let region = ProfileRegion { outer: rect(0.0, 0.0, 4.0, 2.0), holes: vec![circle(V2::new(2.0, 1.0), 0.5, 64, 5).reversed()] };
        let mut t1 = TagAllocator::default();
        let polys = crate::kernel::builders::extrude_polygons(&[region.clone()], &Frame::WORLD, 0.0, 3.0, 0.0, &mut t1, 1);
        let mut t2 = TagAllocator::default();
        let b = extrude(&[region], &Frame::WORLD, 0.0, 3.0, &mut t2, 1).unwrap();
        assert_eq!(t1.counter, t2.counter);
        let mut a: Vec<u32> = polys.iter().map(|p| p.tag).collect();
        let mut c: Vec<u32> = b.faces.iter().map(|f| f.tag).collect();
        a.sort();
        a.dedup();
        c.sort();
        c.dedup();
        assert_eq!(a, c);
    }

    #[test]
    fn revolved_shapes_get_their_surfaces() {
        // a rectangle beside the axis: a tube (two cylinders, two flat rings)
        let region = ProfileRegion { outer: rect(5.0, 0.0, 8.0, 10.0), holes: vec![] };
        let mut tags = TagAllocator::default();
        let b = revolve(&[region], &Frame::WORLD, V2::ZERO, V2::Y, 0.0, TAU, &mut tags, 1).unwrap();
        b.validate().unwrap();
        let kinds: Vec<&str> = b.faces.iter().map(|f| f.surface.name()).collect();
        assert_eq!(kinds.iter().filter(|k| **k == "Zylinder").count(), 4);
        assert_eq!(kinds.iter().filter(|k| **k == "Ebene").count(), 4);
        let polys = tessellate(&b, &TessOptions::default());
        let exact = PI * (64.0 - 25.0) * 10.0;
        assert!((signed_volume(&polys) - exact).abs() / exact < 3e-3);
        assert!(watertight(&polys));

        // a half disc on the axis: a sphere
        let n = 32;
        let mut pts: Vec<V2> = (0..=n).map(|k| {
            let t = -PI / 2.0 + PI * k as f64 / n as f64;
            V2::new(t.cos() * 6.0, t.sin() * 6.0)
        }).collect();
        pts[0].x = 0.0;
        pts[n].x = 0.0;
        let mut rad: Vec<Option<(V2, V2)>> = (0..n).map(|k| Some((safe_norm2(pts[k], V2::X), safe_norm2(pts[k + 1], V2::X)))).collect();
        rad.push(None);
        let mut ent = vec![3i64; n];
        ent.push(4);
        let lp = ProfileLoop { pts, seg_ent: ent, seg_rad: rad };
        let mut tags = TagAllocator::default();
        let b = revolve(&[ProfileRegion { outer: lp.clone(), holes: vec![] }], &Frame::WORLD, V2::ZERO, V2::Y, 0.0, TAU, &mut tags, 1).unwrap();
        b.validate().unwrap();
        assert!(b.faces.iter().all(|f| matches!(f.surface, Surface::Sphere { r, .. } if (r - 6.0).abs() < 1e-9)));
        let polys = tessellate(&b, &TessOptions::default());
        let exact = 4.0 / 3.0 * PI * 216.0;
        assert!((signed_volume(&polys) - exact).abs() / exact < 5e-3, "{}", signed_volume(&polys));
        assert!(watertight(&polys));

        // a quarter turn of a triangle: cone, plane, cylinder and two caps
        let tri = simple_loop(vec![V2::new(2.0, 0.0), V2::new(6.0, 0.0), V2::new(2.0, 5.0)]);
        let mut tags = TagAllocator::default();
        let b = revolve(&[ProfileRegion { outer: tri, holes: vec![] }], &Frame::WORLD, V2::ZERO, V2::Y, 0.0, PI / 2.0, &mut tags, 1).unwrap();
        b.validate().unwrap();
        assert!(b.faces.iter().any(|f| matches!(f.surface, Surface::Cone { .. })));
        let polys = tessellate(&b, &TessOptions::default());
        assert!(signed_volume(&polys) > 0.0);
        assert!(watertight(&polys));
    }
}
