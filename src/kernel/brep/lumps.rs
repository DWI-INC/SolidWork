//! The parts of a body that consists of several solids: which faces belong together, and
//! booleans that treat each solid on its own.
//!
//! A body may hold solids that touch or lie in one another (the parts of an imported assembly:
//! a chip on its board, a pin in its socket). Each is a closed set of shells of its own, with
//! its own faces where they touch. Classifying a point against all of them at once would take
//! such an inner wall for the boundary of the whole, so an operation goes through the solids
//! one by one: a cut goes through every solid it meets and leaves the walls between them, and a
//! union joins exactly the solids the added one touches.

use super::boolean::{simple, BoolOp};
use super::geom::TessOptions;
use super::tess::face_polygons;
use super::topo::{Body, Loop};
use crate::kernel::bvh::TriangleTree;
use crate::kernel::csg::{signed_volume, CPolygon};
use crate::kernel::math::*;
use std::collections::HashMap;

/// One solid of a body: an outer shell and the voids in it.
#[derive(Clone, Debug)]
pub struct Lump {
    /// its faces, in the body's order
    pub faces: Vec<usize>,
    /// a box around it (a little larger than the solid)
    pub bbox: BBox,
}

/// The faces connected by edges, each set in the body's order, the sets by their first face.
pub fn shells(b: &Body) -> Vec<Vec<usize>> {
    let mut group: Vec<usize> = (0..b.faces.len()).collect();
    fn root(g: &mut [usize], mut i: usize) -> usize {
        while g[i] != i {
            g[i] = g[g[i]];
            i = g[i];
        }
        i
    }
    let mut user: Vec<Option<usize>> = vec![None; b.edges.len()];
    for (f, face) in b.faces.iter().enumerate() {
        for &c in face.loops.iter().flat_map(|&l| &b.loops[l].coedges) {
            match user[b.coedges[c].edge] {
                Some(o) => {
                    let (x, y) = (root(&mut group, o), root(&mut group, f));
                    // the smaller index stays the root
                    group[x.max(y)] = x.min(y);
                }
                None => user[b.coedges[c].edge] = Some(f),
            }
        }
    }
    let mut out: Vec<Vec<usize>> = vec![];
    let mut at: HashMap<usize, usize> = HashMap::new();
    for f in 0..b.faces.len() {
        let r = root(&mut group, f);
        let k = *at.entry(r).or_insert_with(|| {
            out.push(vec![]);
            out.len() - 1
        });
        out[k].push(f);
    }
    out
}

/// The solids of a body, by their first face. A shell seen from inside is a void of the
/// smallest solid around it.
pub fn lumps(b: &Body) -> Result<Vec<Lump>, String> {
    // coarse, with the box padded for what the chords cut off
    let opt = TessOptions { max_angle: std::f64::consts::TAU / 24.0, ..TessOptions::default() };
    struct Shell {
        faces: Vec<usize>,
        polys: Vec<CPolygon>,
        volume: f64,
        bbox: BBox,
    }
    let mut outer: Vec<Shell> = vec![];
    let mut voids: Vec<Shell> = vec![];
    for faces in shells(b) {
        let polys: Vec<CPolygon> = crate::kernel::par_map(&faces, |&f| face_polygons(b, f, &opt)).into_iter().flatten().collect();
        let mut bbox = BBox::default();
        polys.iter().flat_map(|p| &p.v).for_each(|v| bbox.add(v.p));
        // a chord of angle a leaves r·(1 − cos(a/2)) of its circle, r at most the diagonal
        let pad = 0.01 * bbox.diagonal();
        bbox.min -= V3::splat(pad);
        bbox.max += V3::splat(pad);
        let volume = signed_volume(&polys);
        let s = Shell { faces, polys, volume, bbox };
        if volume < 0.0 { &mut voids } else { &mut outer }.push(s);
    }
    let mut out: Vec<Lump> = outer.iter().map(|s| Lump { faces: s.faces.clone(), bbox: s.bbox }).collect();
    let mut trees: HashMap<usize, TriangleTree> = HashMap::new();
    for v in &voids {
        let face = &b.faces[v.faces[0]];
        let p = face.surface.eval(face.hint.x, face.hint.y);
        // the solid that fills a void is no larger than it, so it is not taken for the one around
        let mut around: Vec<usize> = (0..outer.len()).filter(|&i| outer[i].volume > -v.volume * (1.0 + 1e-6) && outer[i].bbox.intersects(&BBox { min: p, max: p }, 0.0)).collect();
        around.sort_by(|&i, &j| outer[i].volume.total_cmp(&outer[j].volume));
        let owner = around.into_iter().find(|&i| trees.entry(i).or_insert_with(|| TriangleTree::from_polygons(&outer[i].polys)).contains(p));
        out[owner.ok_or("ein Hohlraum liegt in keinem Körper")?].faces.extend(&v.faces);
    }
    out.iter_mut().for_each(|l| l.faces.sort_unstable());
    out.sort_by_key(|l| l.faces[0]);
    Ok(out)
}

/// The given faces of a body with their edges and vertices, as a body of its own.
pub fn extract(b: &Body, faces: &[usize]) -> Body {
    let mut out = Body::default();
    let mut vertex: HashMap<usize, usize> = HashMap::new();
    let mut edge: HashMap<usize, usize> = HashMap::new();
    for &f in faces {
        let mut face = b.faces[f].clone();
        for l in &mut face.loops {
            let mut coedges = vec![];
            for &c in &b.loops[*l].coedges {
                let mut co = b.coedges[c].clone();
                co.edge = *edge.entry(co.edge).or_insert_with_key(|&e| {
                    let mut ed = b.edges[e].clone();
                    for v in [&mut ed.v0, &mut ed.v1] {
                        *v = *vertex.entry(*v).or_insert_with_key(|&k| {
                            out.vertices.push(b.vertices[k].clone());
                            out.vertices.len() - 1
                        });
                    }
                    out.edges.push(ed);
                    out.edges.len() - 1
                });
                out.coedges.push(co);
                coedges.push(out.coedges.len() - 1);
            }
            out.loops.push(Loop { coedges });
            *l = out.loops.len() - 1;
        }
        out.faces.push(face);
    }
    out
}

/// Whether no two of the boxes meet.
fn apart(l: &[Lump]) -> bool {
    l.iter().enumerate().all(|(i, a)| l[i + 1..].iter().all(|b| !a.bbox.intersects(&b.bbox, 0.0)))
}

/// The solids of a body when they have to be treated one by one.
fn entangled(b: &Body) -> Result<Option<Vec<Lump>>, String> {
    if shells(b).len() < 2 {
        return Ok(None);
    }
    let l = lumps(b)?;
    Ok((!apart(&l)).then_some(l))
}

/// `a op b` solid by solid; None when neither body has solids close to one another, so that
/// the operation can take them all at once.
pub(super) fn by_lumps(a: &Body, b: &Body, op: BoolOp) -> Result<Option<Body>, String> {
    let (ea, eb) = (entangled(a)?, entangled(b)?);
    if ea.is_none() && eb.is_none() {
        return Ok(None);
    }
    let parts = |body: &Body, l: Option<Vec<Lump>>| -> Result<Vec<(Body, BBox)>, String> {
        let l = match l {
            Some(l) => l,
            None => lumps(body)?,
        };
        Ok(l.iter().map(|l| (extract(body, &l.faces), l.bbox)).collect())
    };
    let (pa, pb) = (parts(a, ea)?, parts(b, eb)?);
    Ok(Some(match op {
        BoolOp::Subtract => subtract(&pa, &pb)?,
        BoolOp::Union => unite(pa, pb)?,
        BoolOp::Intersect => {
            let mut out = Body::default();
            for (x, _, y, _) in meeting(&pa, &pb) {
                out.append(&simple(&pa[x].0, &pb[y].0, op)?);
            }
            out
        }
    }))
}

/// The pairs whose boxes meet.
fn meeting<'a>(pa: &'a [(Body, BBox)], pb: &'a [(Body, BBox)]) -> impl Iterator<Item = (usize, BBox, usize, BBox)> + 'a {
    pa.iter().enumerate().flat_map(move |(i, a)| pb.iter().enumerate().filter(move |(_, b)| a.1.intersects(&b.1, 0.0)).map(move |(j, b)| (i, a.1, j, b.1)))
}

fn subtract(pa: &[(Body, BBox)], pb: &[(Body, BBox)]) -> Result<Body, String> {
    let mut out = Body::default();
    for (x, bx) in pa {
        // tools that are apart cut together
        let mut runs: Vec<(Body, Vec<BBox>)> = vec![];
        for (y, by) in pb.iter().filter(|p| p.1.intersects(bx, 0.0)) {
            match runs.iter_mut().find(|r| !r.1.iter().any(|o| o.intersects(by, 0.0))) {
                Some(r) => {
                    r.0.append(y);
                    r.1.push(*by);
                }
                None => runs.push((y.clone(), vec![*by])),
            }
        }
        let mut left = x.clone();
        for (tool, _) in &runs {
            if left.faces.is_empty() {
                break;
            }
            left = match by_lumps(&left, tool, BoolOp::Subtract)? {
                Some(r) => r,
                None => simple(&left, tool, BoolOp::Subtract)?,
            };
        }
        out.append(&left);
    }
    Ok(out)
}

/// Joins each solid of one body with those of the other it touches; solids of the same body
/// become one only through a solid of the other that touches both.
fn unite(pa: Vec<(Body, BBox)>, pb: Vec<(Body, BBox)>) -> Result<Body, String> {
    let na = pa.len();
    let mut near: Vec<Vec<usize>> = vec![vec![]; na + pb.len()];
    let mut joined: HashMap<(usize, usize), Body> = HashMap::new();
    for (i, _, j, _) in meeting(&pa, &pb) {
        let u = simple(&pa[i].0, &pb[j].0, BoolOp::Union)?;
        // still two solids: they do not touch, or only along a line
        if lumps(&u)?.len() == 1 {
            near[i].push(na + j);
            near[na + j].push(i);
            joined.insert((i, na + j), u);
        }
    }
    let all: Vec<Body> = pa.into_iter().chain(pb).map(|p| p.0).collect();
    let mut done = vec![false; all.len()];
    let mut out = Body::default();
    for s in 0..all.len() {
        if done[s] {
            continue;
        }
        done[s] = true;
        // everything connected to s, each touching one already taken
        let mut order = vec![s];
        let mut k = 0;
        while k < order.len() {
            for &n in &near[order[k]] {
                if !done[n] {
                    done[n] = true;
                    order.push(n);
                }
            }
            k += 1;
        }
        let mut sum = match order.get(1) {
            Some(&n) => joined.remove(&(s.min(n), s.max(n))).ok_or("Körper ohne Verbindung")?,
            None => all[s].clone(),
        };
        for &n in order.iter().skip(2) {
            sum = simple(&sum, &all[n], BoolOp::Union)?;
        }
        out.append(&sum);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::boolean::boolean;
    use super::super::primitives as prim;
    use super::super::query::{mirrored, volume};
    use super::*;
    use crate::kernel::builders::TagAllocator;
    use std::f64::consts::PI;

    fn block(a: [f64; 3], b: [f64; 3], tags: &mut TagAllocator) -> Body {
        prim::block(V3::from_array(a), V3::from_array(b), tags, 1).unwrap()
    }

    fn rod(x: f64, y: f64, z: f64, r: f64, h: f64, tags: &mut TagAllocator) -> Body {
        let f = Frame { origin: V3::new(x, y, z), ..Frame::WORLD };
        prim::cylinder(&f, r, h, tags, 1).unwrap()
    }

    fn all(parts: &[&Body]) -> Body {
        let mut b = Body::default();
        parts.iter().for_each(|p| b.append(p));
        b
    }

    /// The volumes of the body's solids.
    fn volumes(b: &Body) -> Vec<f64> {
        b.validate().unwrap();
        lumps(b).unwrap().iter().map(|l| volume(&extract(b, &l.faces))).collect()
    }

    fn close(b: &Body, want: &[f64]) {
        let got = volumes(b);
        assert!(got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 1e-6 * w), "{got:?} vs {want:?}");
    }

    /// Two blocks standing on one another.
    fn stack(t: &mut TagAllocator) -> Body {
        all(&[&block([0.0; 3], [20.0, 20.0, 5.0], t), &block([0.0, 0.0, 5.0], [20.0, 20.0, 15.0], t)])
    }

    #[test]
    fn touching_solids_stay_apart() {
        let t = &mut TagAllocator::default();
        let b = stack(t);
        assert_eq!(shells(&b).len(), 2);
        close(&b, &[2000.0, 4000.0]);
        let upper = extract(&b, &lumps(&b).unwrap()[1].faces);
        assert_eq!(upper.faces.iter().map(|f| f.tag).collect::<Vec<_>>(), b.faces[6..].iter().map(|f| f.tag).collect::<Vec<_>>());
        assert_eq!((upper.vertices.len(), upper.edges.len(), upper.euler()), (8, 12, 2));
    }

    #[test]
    fn a_cut_goes_through_every_solid_and_keeps_the_wall_between() {
        let t = &mut TagAllocator::default();
        let b = stack(t);
        let r = boolean(&b, &rod(10.0, 10.0, -1.0, 3.0, 20.0, t), BoolOp::Subtract).unwrap();
        close(&r, &[2000.0 - 45.0 * PI, 4000.0 - 90.0 * PI]);
        // only into the upper one, down to the lower one's face
        let r = boolean(&b, &rod(10.0, 10.0, 5.0, 3.0, 20.0, t), BoolOp::Subtract).unwrap();
        close(&r, &[2000.0, 4000.0 - 90.0 * PI]);
        // the lower one gone altogether
        let r = boolean(&b, &block([-1.0, -1.0, -1.0], [21.0, 21.0, 5.0], t), BoolOp::Subtract).unwrap();
        close(&r, &[4000.0]);
        assert!(boolean(&b, &block([-1.0; 3], [21.0; 3], t), BoolOp::Subtract).is_err());
    }

    #[test]
    fn tools_that_touch_cut_one_after_the_other() {
        let t = &mut TagAllocator::default();
        let plate = block([0.0; 3], [40.0, 20.0, 5.0], t);
        let tools = all(&[&block([5.0, 5.0, -1.0], [15.0, 15.0, 6.0], t), &block([15.0, 5.0, -1.0], [25.0, 15.0, 6.0], t), &rod(33.0, 10.0, -1.0, 2.0, 7.0, t)]);
        close(&boolean(&plate, &tools, BoolOp::Subtract).unwrap(), &[4000.0 - 1000.0 - 20.0 * PI]);
    }

    #[test]
    fn a_union_joins_what_the_added_solid_touches() {
        let t = &mut TagAllocator::default();
        let b = stack(t);
        // on top of the upper one
        let r = boolean(&b, &rod(10.0, 10.0, 15.0, 3.0, 10.0, t), BoolOp::Union).unwrap();
        close(&r, &[2000.0, 4000.0 + 90.0 * PI]);
        // beside both
        let r = boolean(&b, &block([20.0, 0.0, 0.0], [25.0, 20.0, 15.0], t), BoolOp::Union).unwrap();
        close(&r, &[7500.0]);
        // near, touching neither; and only along an edge
        for x in [20.1, 20.0] {
            let y = if x > 20.0 { 0.0 } else { 20.0 };
            let r = boolean(&b, &block([x, y, 0.0], [x + 5.0, y + 20.0, 5.0], t), BoolOp::Union).unwrap();
            close(&r, &[2000.0, 4000.0, 500.0]);
        }
    }

    #[test]
    fn solids_in_voids_keep_to_themselves() {
        let t = &mut TagAllocator::default();
        let ball = prim::sphere(V3::splat(10.0), 6.0, t, 1).unwrap();
        let shell = boolean(&block([0.0; 3], [20.0; 3], t), &ball, BoolOp::Subtract).unwrap();
        let (hull, inside) = (8000.0 - 288.0 * PI, 288.0 * PI);
        close(&shell, &[hull]);
        // filled to the wall, in either order
        close(&all(&[&shell, &ball]), &[hull, inside]);
        close(&all(&[&ball, &shell]), &[inside, hull]);
        // a smaller one with a void of its own
        let small = boolean(&prim::sphere(V3::splat(10.0), 4.0, t, 1).unwrap(), &prim::sphere(V3::splat(10.0), 2.0, t, 1).unwrap(), BoolOp::Subtract).unwrap();
        let both = all(&[&shell, &small]);
        close(&both, &[hull, 224.0 / 3.0 * PI]);
        // halved, all of them
        let r = boolean(&both, &block([-1.0, -1.0, 10.0], [21.0, 21.0, 21.0], t), BoolOp::Subtract).unwrap();
        close(&r, &[hull / 2.0, 112.0 / 3.0 * PI]);
    }

    #[test]
    fn a_mirrored_stack_joins_its_image_solid_by_solid() {
        let t = &mut TagAllocator::default();
        let b = stack(t);
        let m = mirrored(&b, glam::DMat3::from_diagonal(V3::new(-1.0, 1.0, 1.0)), V3::ZERO).unwrap();
        close(&boolean(&b, &m, BoolOp::Union).unwrap(), &[4000.0, 8000.0]);
        close(&boolean(&b, &block([10.0, 0.0, 0.0], [30.0, 20.0, 15.0], t), BoolOp::Intersect).unwrap(), &[1000.0, 2000.0]);
    }
}
