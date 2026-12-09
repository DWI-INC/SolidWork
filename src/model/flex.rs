//! Flexible Modellierung: direct edits of a solid's faces (Creo's Flexible Modeling).
//!
//! The solid is a welded polygon mesh. Faces that move are put onto new planes and every
//! vertex is solved against the planes of all faces around it (`builders::move_planes`), so
//! the neighbours stretch or shrink to stay attached. Islands (bosses) and cuts (pockets,
//! holes) are found from how faces meet: convex, concave or tangent.

use crate::kernel::csg::{self, CPlane, CPolygon, CVertex};
use crate::kernel::triangulate::triangulate;
use crate::kernel::math::*;
use crate::kernel::topology::{FaceRef, Topology};
use std::collections::{HashMap, HashSet, VecDeque};

/// How two neighbouring faces meet along their common edges.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Join {
    Convex,
    Concave,
    Tangent,
}

/// Face neighbourhood of a topology.
pub struct Adjacency {
    pub nbrs: Vec<Vec<usize>>,
    joins: HashMap<(usize, usize), Join>,
    /// curved faces: true when the surface bulges outwards (a round), false for a fillet
    convex: Vec<Option<bool>>,
}

impl Adjacency {
    pub fn join(&self, a: usize, b: usize) -> Option<Join> {
        self.joins.get(&(a.min(b), a.max(b))).copied()
    }
}

fn edge_polys(t: &Topology) -> HashMap<(usize, usize), Vec<usize>> {
    let mut m: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (pi, p) in t.polys.iter().enumerate() {
        for i in 0..p.len() {
            let (u, v) = (p[i], p[(i + 1) % p.len()]);
            if u != v {
                m.entry((u.min(v), u.max(v))).or_default().push(pi);
            }
        }
    }
    m
}

fn poly_center(t: &Topology, pi: usize) -> V3 {
    let p = &t.polys[pi];
    p.iter().map(|&v| t.positions[v]).sum::<V3>() / p.len().max(1) as f64
}

/// Convex when `q` lies behind the plane of `p` (the material turns away).
fn convex_between(t: &Topology, p: usize, q: usize, at: V3) -> bool {
    (poly_center(t, q) - at).dot(t.planes[p].n) < 0.0
}

pub fn adjacency(t: &Topology) -> Adjacency {
    let nf = t.faces.len();
    let cos_tan = 3f64.to_radians().cos();
    let mut lens: HashMap<(usize, usize), [f64; 3]> = HashMap::new();
    let mut inner: Vec<[f64; 2]> = vec![[0.0; 2]; nf];
    for ((u, v), ps) in edge_polys(t) {
        if ps.len() != 2 {
            continue;
        }
        let (p, q) = (ps[0], ps[1]);
        let (fa, fb) = (t.poly_face[p], t.poly_face[q]);
        let len = (t.positions[u] - t.positions[v]).length();
        let mid = (t.positions[u] + t.positions[v]) * 0.5;
        let c = t.planes[p].n.dot(t.planes[q].n);
        if fa == fb {
            if c < 1.0 - 1e-9 {
                inner[fa][if convex_between(t, p, q, mid) { 0 } else { 1 }] += len;
            }
            continue;
        }
        let k = if c > cos_tan {
            2
        } else if convex_between(t, p, q, mid) {
            0
        } else {
            1
        };
        lens.entry((fa.min(fb), fa.max(fb))).or_insert([0.0; 3])[k] += len;
    }
    let mut nbrs = vec![vec![]; nf];
    let mut joins = HashMap::new();
    for ((a, b), l) in lens {
        let j = if l[2] >= l[0].max(l[1]) {
            Join::Tangent
        } else if l[0] >= l[1] {
            Join::Convex
        } else {
            Join::Concave
        };
        joins.insert((a, b), j);
        nbrs[a].push(b);
        nbrs[b].push(a);
    }
    for n in &mut nbrs {
        n.sort();
    }
    let convex = (0..nf).map(|f| if t.faces[f].planar { None } else { Some(inner[f][0] >= inner[f][1]) }).collect();
    Adjacency { nbrs, joins, convex }
}

/// Flood from `seeds` over the joins that belong to an island (`cut` false: convex edges,
/// rounds) or a cut (`cut` true: concave edges, fillets), only into `allowed` faces.
fn flood(adj: &Adjacency, seeds: &[usize], cut: bool, allowed: &dyn Fn(usize) -> bool) -> Vec<usize> {
    flood_stops(adj, seeds, cut, allowed).0
}

/// `flood`, plus the faces it stopped at (the base of an island, the rim of a cut).
fn flood_stops(adj: &Adjacency, seeds: &[usize], cut: bool, allowed: &dyn Fn(usize) -> bool) -> (Vec<usize>, Vec<usize>) {
    let mut stops: Vec<usize> = vec![];
    let want = if cut { Join::Concave } else { Join::Convex };
    let same_sense = |f: usize| adj.convex[f] == Some(!cut);
    let mut set: HashSet<usize> = seeds.iter().copied().collect();
    let mut terminal: HashSet<usize> = HashSet::new();
    let mut q: VecDeque<usize> = seeds.iter().copied().collect();
    while let Some(x) = q.pop_front() {
        if terminal.contains(&x) {
            continue;
        }
        for &y in &adj.nbrs[x] {
            if set.contains(&y) || !allowed(y) {
                continue;
            }
            match adj.join(x, y) {
                Some(j) if j == want => {
                    set.insert(y);
                    q.push_back(y);
                }
                Some(Join::Concave) | Some(Join::Convex) => stops.push(y),
                Some(Join::Tangent) => match adj.convex[y] {
                    // a round of the island continues it; a fillet at its foot ends it
                    Some(_) if same_sense(y) => {
                        set.insert(y);
                        q.push_back(y);
                    }
                    Some(_) => {
                        set.insert(y);
                        terminal.insert(y);
                    }
                    None if same_sense(x) => {
                        set.insert(y);
                        q.push_back(y);
                    }
                    None => stops.push(y),
                },
                _ => {}
            }
        }
    }
    let mut v: Vec<usize> = set.into_iter().collect();
    v.sort();
    stops.sort();
    stops.dedup();
    (v, stops)
}

/// The plane an island stands on (or a cut is sunk into): the planar neighbour sharing the
/// longest boundary, with its outward (n, w).
pub fn base_plane(t: &Topology, adj: &Adjacency, set: &[usize]) -> Option<(usize, V3, f64)> {
    let inside: HashSet<usize> = set.iter().copied().collect();
    let mut best: HashMap<usize, f64> = HashMap::new();
    for ((u, v), ps) in edge_polys(t) {
        if ps.len() != 2 {
            continue;
        }
        let (fa, fb) = (t.poly_face[ps[0]], t.poly_face[ps[1]]);
        let other = match (inside.contains(&fa), inside.contains(&fb)) {
            (true, false) => fb,
            (false, true) => fa,
            _ => continue,
        };
        if t.faces[other].planar {
            *best.entry(other).or_default() += (t.positions[u] - t.positions[v]).length();
        }
    }
    let _ = adj;
    let (f, _) = best.into_iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap().then(b.0.cmp(&a.0)))?;
    Some((f, t.faces[f].normal, t.faces[f].offset))
}

/// True when the faces form a cut (their boundary is mostly convex: a rim) rather than an
/// island (mostly concave: the foot of a boss).
pub fn is_cut(t: &Topology, adj: &Adjacency, set: &[usize]) -> bool {
    let inside: HashSet<usize> = set.iter().copied().collect();
    let (mut cx, mut cc) = (0.0, 0.0);
    for &f in set {
        for &g in &adj.nbrs[f] {
            if inside.contains(&g) {
                continue;
            }
            match adj.join(f, g) {
                Some(Join::Convex) => cx += 1.0,
                Some(Join::Concave) => cc += 1.0,
                // a fillet at the foot of a boss / a round on the rim of a pocket
                Some(Join::Tangent) => match adj.convex[f] {
                    Some(true) => cx += 1.0,
                    Some(false) => cc += 1.0,
                    None => {}
                },
                None => {}
            }
        }
    }
    let _ = t;
    cx > cc
}

fn face_verts(t: &Topology, set: &[usize]) -> Vec<V3> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for &f in set {
        for &pi in &t.faces[f].polys {
            for &v in &t.polys[pi] {
                if seen.insert(v) {
                    out.push(t.positions[v]);
                }
            }
        }
    }
    out
}

/// Insel / Materialschnitt (`all` false) and Inseln / Materialschnitte (`all` true): the faces
/// of the island or cut the seed faces belong to.
pub fn shape_faces(t: &Topology, seeds: &[usize], cut: bool, all: bool) -> Vec<usize> {
    if seeds.is_empty() || t.faces.is_empty() {
        return vec![];
    }
    let adj = adjacency(t);
    let (first, stops) = flood_stops(&adj, seeds, cut, &|_| true);
    // the base: the planar face the flood stopped at along the longest boundary (found before
    // a hole through island and plate lets the flood run around the whole part)
    let base = {
        let cand: HashSet<usize> = stops.iter().copied().filter(|&f| t.faces[f].planar).collect();
        let inside: HashSet<usize> = first.iter().copied().collect();
        let mut len: HashMap<usize, f64> = HashMap::new();
        for ((u, v), ps) in edge_polys(t) {
            if ps.len() == 2 {
                let (fa, fb) = (t.poly_face[ps[0]], t.poly_face[ps[1]]);
                for (x, y) in [(fa, fb), (fb, fa)] {
                    if cand.contains(&x) && inside.contains(&y) {
                        *len.entry(x).or_default() += (t.positions[u] - t.positions[v]).length();
                    }
                }
            }
        }
        len.into_iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap().then(b.0.cmp(&a.0))).map(|(f, _)| (f, t.faces[f].normal, t.faces[f].offset)).or_else(|| base_plane(t, &adj, &first))
    };
    let Some((bf, bn, bw)) = base else { return first };
    // the island stands above its base (the cut lies below its rim): faces reaching through
    // it (a hole through boss and plate, the plate's other faces) are not part of it
    let tol = (t.bbox.diagonal() * 1e-6).max(1e-5);
    let side = |f: usize| -> bool {
        t.faces[f].polys.iter().flat_map(|&pi| t.polys[pi].iter()).all(|&v| {
            let h = t.positions[v].dot(bn) - bw;
            if cut {
                h <= tol
            } else {
                h >= -tol
            }
        })
    };
    let ok: Vec<bool> = (0..t.faces.len()).map(|f| f != bf && side(f)).collect();
    if seeds.iter().any(|&s| !ok[s]) {
        return first;
    }
    let mut set = flood(&adj, seeds, cut, &|f| ok[f]);
    if all {
        // everything standing on (sunk into) the island / cut, but not its base
        let mut inside: HashSet<usize> = set.iter().copied().collect();
        let mut q: VecDeque<usize> = set.iter().copied().collect();
        while let Some(x) = q.pop_front() {
            for &y in &adj.nbrs[x] {
                if ok[y] && inside.insert(y) {
                    q.push_back(y);
                }
            }
        }
        set = inside.into_iter().collect();
        set.sort();
    }
    set
}

/// True for a blend: a curved face that turns through less than about 130° (a round or a
/// fillet, not a hole or a whole cylinder) and lies between at least two other faces.
pub fn is_blend(t: &Topology, adj: &Adjacency, f: usize) -> bool {
    let face = &t.faces[f];
    if face.planar || adj.nbrs[f].len() < 2 || adj.convex[f].is_none() {
        return false;
    }
    let m = face.polys.iter().map(|&pi| t.planes[pi].n * t.poly_area(pi)).sum::<V3>();
    if m.length() < 1e-12 {
        return false;
    }
    let m = m.normalize();
    face.polys.iter().all(|&pi| t.planes[pi].n.dot(m) > 65f64.to_radians().cos())
}

/// Rundungskette: the blends reached from the seeds through neighbouring blends of the same
/// kind, rounds only with rounds and fillets only with fillets (a round chain along an edge
/// loop).
pub fn round_chain(t: &Topology, seeds: &[usize]) -> Vec<usize> {
    let adj = adjacency(t);
    let mut set: HashSet<usize> = HashSet::new();
    let mut q: VecDeque<usize> = VecDeque::new();
    for &s in seeds {
        if s < t.faces.len() && is_blend(t, &adj, s) && set.insert(s) {
            q.push_back(s);
        }
    }
    while let Some(x) = q.pop_front() {
        for &y in &adj.nbrs[x] {
            if !set.contains(&y) && adj.convex[y] == adj.convex[x] && is_blend(t, &adj, y) {
                set.insert(y);
                q.push_back(y);
            }
        }
    }
    let mut v: Vec<usize> = set.into_iter().collect();
    v.sort();
    v
}

/// Geometrieregel: faces sharing a property with `seed`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rule {
    Coplanar,
    Parallel,
    SameRadius,
    Coaxial,
}

impl Rule {
    pub const ALL: [Rule; 4] = [Rule::Coplanar, Rule::Parallel, Rule::SameRadius, Rule::Coaxial];
    pub fn name(self) -> &'static str {
        match self {
            Rule::Coplanar => "Koplanar (gleiche Ebene)",
            Rule::Parallel => "Parallel (gleiche Richtung)",
            Rule::SameRadius => "Gleicher Radius",
            Rule::Coaxial => "Koaxial (gleiche Achse)",
        }
    }
    pub fn planar(self) -> bool {
        matches!(self, Rule::Coplanar | Rule::Parallel)
    }
}

pub fn rule_faces(t: &Topology, seed: usize, rule: Rule) -> Vec<usize> {
    let tol = (t.bbox.diagonal() * 1e-5).max(1e-4);
    let s = &t.faces[seed];
    let mut out = vec![];
    match rule {
        Rule::Coplanar | Rule::Parallel => {
            if !s.planar {
                return vec![seed];
            }
            for (i, f) in t.faces.iter().enumerate() {
                if f.planar && f.normal.dot(s.normal) > 1.0 - 1e-6 && (rule == Rule::Parallel || (f.offset - s.offset).abs() < tol) {
                    out.push(i);
                }
            }
        }
        Rule::SameRadius | Rule::Coaxial => {
            let Some((p0, d0, r0)) = t.surface_axis(seed) else { return vec![seed] };
            for i in 0..t.faces.len() {
                let Some((p, d, r)) = t.surface_axis(i) else { continue };
                let hit = match rule {
                    Rule::SameRadius => (r - r0).abs() <= r0 * 0.01 + tol,
                    _ => d.dot(d0).abs() > 1.0 - 1e-4 && ((p - p0) - d0 * (p - p0).dot(d0)).length() < tol.max(r0 * 0.01),
                };
                if hit {
                    out.push(i);
                }
            }
        }
    }
    if !out.contains(&seed) {
        out.push(seed);
    }
    out
}

/// Exact area centroid of a face (fan triangles; vertex averages are biased by the extra
/// vertices T-junction repair puts on edges).
pub fn face_centroid(t: &Topology, f: usize) -> V3 {
    let (mut c, mut a) = (V3::ZERO, 0.0);
    for &pi in &t.faces[f].polys {
        let p = &t.polys[pi];
        let p0 = t.positions[p[0]];
        for k in 1..p.len().saturating_sub(1) {
            let (p1, p2) = (t.positions[p[k]], t.positions[p[k + 1]]);
            let ar = (p1 - p0).cross(p2 - p0).length() * 0.5;
            c += (p0 + p1 + p2) / 3.0 * ar;
            a += ar;
        }
    }
    if a > 0.0 {
        c / a
    } else {
        t.faces[f].center
    }
}

/// Signature for matching faces across a pattern or a mirror.
fn same_face(t: &Topology, a: usize, b: usize) -> bool {
    let (fa, fb) = (&t.faces[a], &t.faces[b]);
    if fa.planar != fb.planar || fa.polys.len().abs_diff(fb.polys.len()) > fa.polys.len().max(4) {
        return false;
    }
    (fa.area - fb.area).abs() <= fa.area.max(fb.area) * 0.01 + 1e-6
}

/// Muster: translations that carry every face of `set` onto another face of the model.
/// Returns the translations (sorted by length) and the faces of all instances.
pub fn find_pattern(t: &Topology, set: &[usize]) -> (Vec<V3>, Vec<usize>) {
    if set.is_empty() {
        return (vec![], vec![]);
    }
    let tol = (t.bbox.diagonal() * 1e-4).max(1e-3);
    let inside: HashSet<usize> = set.iter().copied().collect();
    let f0 = set[0];
    let cen: Vec<V3> = (0..t.faces.len()).map(|f| face_centroid(t, f)).collect();
    let find = |f: usize, at: V3| -> Option<usize> {
        (0..t.faces.len()).find(|&g| !inside.contains(&g) && (cen[g] - at).length() < tol && same_face(t, f, g) && t.faces[g].normal.dot(t.faces[f].normal) > 0.999)
    };
    let mut moves: Vec<V3> = vec![];
    let mut faces: Vec<usize> = set.to_vec();
    for g in 0..t.faces.len() {
        if inside.contains(&g) || !same_face(t, f0, g) || t.faces[g].normal.dot(t.faces[f0].normal) < 0.999 {
            continue;
        }
        let d = cen[g] - cen[f0];
        if d.length() < tol || moves.iter().any(|m| (*m - d).length() < tol) {
            continue;
        }
        let hits: Option<Vec<usize>> = set.iter().map(|&f| find(f, cen[f] + d)).collect();
        if let Some(h) = hits {
            moves.push(d);
            faces.extend(h);
        }
    }
    moves.sort_by(|a, b| a.length().partial_cmp(&b.length()).unwrap());
    faces.sort();
    faces.dedup();
    (moves, faces)
}

/// Symmetrie: the first of `planes` (n, w) that mirrors `set` onto faces of the model, with the
/// faces of both halves. Mirrors onto `set` itself only count when some face changes place.
pub fn find_symmetry(t: &Topology, set: &[usize], planes: &[(V3, f64)]) -> Option<(usize, Vec<usize>)> {
    let tol = (t.bbox.diagonal() * 1e-4).max(1e-3);
    let cen: Vec<V3> = (0..t.faces.len()).map(|f| face_centroid(t, f)).collect();
    'planes: for (k, &(n, w)) in planes.iter().enumerate() {
        let n = safe_norm(n, V3::Z);
        let refl = |p: V3| p - n * (2.0 * (p.dot(n) - w));
        let reflv = |v: V3| v - n * (2.0 * v.dot(n));
        let mut out: Vec<usize> = set.to_vec();
        let mut moved = false;
        for &f in set {
            let (c, nn) = (refl(cen[f]), reflv(t.faces[f].normal));
            let hit = (0..t.faces.len()).find(|&g| (cen[g] - c).length() < tol && same_face(t, f, g) && (!t.faces[g].planar || t.faces[g].normal.dot(nn) > 0.999));
            match hit {
                Some(g) => {
                    if g != f {
                        moved = true;
                    }
                    out.push(g);
                }
                None => continue 'planes,
            }
        }
        if moved {
            out.sort();
            out.dedup();
            return Some((k, out));
        }
    }
    None
}

/// Reference to a face: a point surely on it (the centroid of its largest polygon) and its
/// normal there. (The face's vertex-average centre can lie outside an L-shaped or holed face.)
pub fn face_ref(t: &Topology, f: usize) -> FaceRef {
    let face = &t.faces[f];
    let best = face.polys.iter().copied().max_by(|&a, &b| t.poly_area(a).partial_cmp(&t.poly_area(b)).unwrap()).unwrap_or(face.polys[0]);
    let p = &t.polys[best];
    let p0 = t.positions[p[0]];
    let (mut c, mut a) = (V3::ZERO, 0.0);
    for k in 1..p.len().saturating_sub(1) {
        let (p1, p2) = (t.positions[p[k]], t.positions[p[k + 1]]);
        let ar = (p1 - p0).cross(p2 - p0).length() * 0.5;
        c += (p0 + p1 + p2) / 3.0 * ar;
        a += ar;
    }
    let point = if a > 0.0 { c / a } else { p0 };
    FaceRef { point, normal: if face.planar { face.normal } else { t.planes[best].n } }
}

/// Faces of `t` matching the stored references (planar faces by plane, curved by surface).
pub fn find_faces(t: &Topology, refs: &[FaceRef]) -> Result<Vec<usize>, String> {
    let tol = (t.bbox.diagonal() * 1e-4).max(1e-3);
    let mut out = vec![];
    for r in refs {
        let planar = (0..t.faces.len())
            .filter(|&f| t.faces[f].planar && t.faces[f].normal.dot(r.normal) > 0.9995)
            .map(|f| (f, t.distance_to_face(r.point, f)))
            .filter(|x| x.1 <= tol)
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
            .map(|x| x.0);
        let f = planar.or_else(|| t.match_surface(r.point, r.normal).filter(|&f| t.distance_to_face(r.point, f) <= tol)).ok_or("Eine gewählte Fläche wurde im Modell nicht mehr gefunden.")?;
        if !out.contains(&f) {
            out.push(f);
        }
    }
    if out.is_empty() {
        return Err("Flächen wählen.".into());
    }
    Ok(out)
}

/// Edges of the welded mesh not shared by exactly two polygons (cracks, flaps).
pub fn open_edges(polys: &[CPolygon]) -> usize {
    let t = Topology::new(polys);
    edge_polys(&t).values().filter(|v| v.len() != 2).count()
}

/// Total length of the mesh's open edges (cracks).
pub fn open_length(polys: &[CPolygon]) -> f64 {
    let t = Topology::new(polys);
    edge_polys(&t).into_iter().filter(|(_, v)| v.len() != 2).map(|((u, v), _)| (t.positions[u] - t.positions[v]).length()).sum()
}

/// Checks a result: no new cracks (beyond a hair, which irregular meshes shift around) and a
/// positive volume. Returns the volume.
fn check(before_open: f64, polys: &[CPolygon]) -> Result<f64, String> {
    if polys.is_empty() {
        return Err("Vom Volumenkörper bliebe nichts übrig.".into());
    }
    let mut bb = BBox::default();
    for p in polys {
        for q in &p.v {
            bb.add(q.p);
        }
    }
    let hair = (bb.diagonal() * 1e-4).max(1e-3);
    if open_length(polys) > before_open + hair {
        return Err(CRACK.into());
    }
    let v = csg::signed_volume(polys);
    if !(v > 1e-9) || !v.is_finite() {
        return Err("Die Änderung lässt den Volumenkörper in sich zusammenfallen.".into());
    }
    Ok(v)
}

const TURNED: &str = "Bei diesem Wert würden Flächen durcheinander laufen – einen kleineren Wert wählen.";
const CRACK: &str = "Die Änderung reißt den Volumenkörper auf – den Wert verkleinern oder andere Flächen wählen.";
const IRREGULAR: &str = "Die Geometrie ist hier zu unregelmäßig für diese Änderung.";
const STUCK: &str = "Die Nachbarflächen können der Änderung nicht folgen – andere Flächen oder einen kleineren Wert wählen.";
const NO_SOLVE: &str = "Die Flächen lassen sich so nicht verändern.";

/// Refusals because the neighbours could not follow (not because a value is invalid): only
/// these may be retried with the solid modeller.
fn geometric(e: &str) -> bool {
    [TURNED, CRACK, STUCK, NO_SOLVE].contains(&e)
}

/// Moves the faces of `set` onto new planes (`target(face, normal, offset)` per facet) by moving
/// only their vertices; every polygon not touching them stays exactly as it was.
///
/// Each vertex is solved against the planes around it: the new planes and the planes of
/// unchanged planar faces must hold exactly (hard), unchanged curved faces are followed as well
/// as possible (soft). When a hard plane cannot hold, the edit is impossible this way.
fn move_faces(soft: &HashSet<u32>, t: &Topology, set: &[usize], target: &dyn Fn(usize, V3, f64) -> (V3, f64)) -> Result<Vec<CPolygon>, String> {
    move_faces_rigid(soft, t, set, target, None)
}

/// `move_faces`; with `rigid`, vertices whose polygons all move go exactly by that transform.
fn move_faces_rigid(soft: &HashSet<u32>, t: &Topology, set: &[usize], target: &dyn Fn(usize, V3, f64) -> (V3, f64), rigid: Option<&dyn Fn(V3) -> V3>) -> Result<Vec<CPolygon>, String> {
    let inside: HashSet<usize> = set.iter().copied().collect();
    let diag = t.bbox.diagonal().max(1e-9);
    let tiny_area = (diag * diag * 1e-12).max(1e-12);
    let tol = (diag * 1e-6).max(1e-5);
    // a facet this small cannot be seen; one that turns over is dropped, not an error
    let sliver = |a: f64| a <= (diag * diag * 1e-8).max(1e-9);
    // per polygon: its plane after the edit, and whether it moves
    let mut new_plane: Vec<(V3, f64)> = Vec::with_capacity(t.polys.len());
    let mut moved_poly = vec![false; t.polys.len()];
    for pi in 0..t.polys.len() {
        let f = t.poly_face[pi];
        // a planar face moves as a whole: its own plane, not a sliver polygon's guessed normal
        let pl = if t.faces[f].planar { CPlane { n: t.faces[f].normal, w: t.faces[f].offset } } else { t.planes[pi] };
        if inside.contains(&f) {
            let (n, w) = target(f, pl.n, pl.w);
            new_plane.push((safe_norm(n, pl.n), w));
            moved_poly[pi] = true;
        } else {
            new_plane.push((pl.n, pl.w));
        }
    }
    // rows per vertex: (normal, offset, hard, moved)
    let mut rows: Vec<Vec<(V3, f64, bool, bool)>> = vec![Vec::new(); t.positions.len()];
    let mut touched = vec![false; t.positions.len()];
    let mut n_all = vec![0usize; t.positions.len()];
    let mut n_moved = vec![0usize; t.positions.len()];
    let mut skipped: Vec<usize> = vec![];
    for (pi, p) in t.polys.iter().enumerate() {
        for &v in p {
            n_all[v] += 1;
            if moved_poly[pi] {
                n_moved[v] += 1;
                touched[v] = true;
            }
        }
    }
    for (pi, p) in t.polys.iter().enumerate() {
        // slivers of fixed faces say nothing reliable; slivers of moved planar faces move along
        if t.poly_area(pi) <= tiny_area && !(moved_poly[pi] && t.faces[t.poly_face[pi]].planar) {
            skipped.push(pi);
            continue;
        }
        let (n, w) = new_plane[pi];
        // rounds follow as well as they can, even where a facet of one forms a flat face
        let hard = moved_poly[pi] || (t.faces[t.poly_face[pi]].planar && !soft.contains(&t.tags[pi]));
        for &v in p {
            if moved_poly[pi] {
                touched[v] = true;
            }
            let r = &mut rows[v];
            match r.iter_mut().find(|q| q.0.dot(n) > 1.0 - 1e-9 && (q.1 - w).abs() < tol) {
                Some(q) => {
                    q.2 |= hard;
                    q.3 |= moved_poly[pi];
                }
                None => r.push((n, w, hard, moved_poly[pi])),
            }
        }
    }
    // a vertex only slivers touch still needs a plane to follow
    for &pi in &skipped {
        let (n, w) = new_plane[pi];
        let hard = moved_poly[pi] || (t.faces[t.poly_face[pi]].planar && !soft.contains(&t.tags[pi]));
        for &v in &t.polys[pi] {
            if rows[v].is_empty() && touched[v] {
                rows[v].push((n, w, hard, moved_poly[pi]));
            }
        }
    }
    let mut pos = t.positions.clone();
    let mut moved_v = vec![false; pos.len()];
    for v in 0..pos.len() {
        if !touched[v] {
            continue;
        }
        let p = t.positions[v];
        // a rigid move that keeps the vertex on every fixed plane it must stay on (the foot of a
        // boss sliding along its base) is taken exactly
        if let Some(r) = rigid {
            let q = r(p);
            if n_moved[v] == n_all[v] || rows[v].iter().all(|(n, w, hard, mv)| *mv || !*hard || (n.dot(q) - w).abs() <= tol) {
                pos[v] = q;
                moved_v[v] = true;
                continue;
            }
        }
        // a fixed plane nearly parallel to a moved one (a tangent continuation) cannot keep the
        // vertex: the two planes would only meet far away. It follows as well as it can.
        let cos_tangent = 10f64.to_radians().cos();
        let rows_v: Vec<(V3, f64, bool, bool)> = rows[v]
            .iter()
            .copied()
            .filter(|r| r.3 || !rows[v].iter().any(|m| m.3 && m.0.dot(r.0).abs() > cos_tangent))
            .collect();
        // soft rows of one curved surface around the vertex act as its tangent plane
        let mut rs: Vec<(V3, f64, bool)> = rows_v.iter().filter(|r| r.2).map(|r| (r.0, r.1, r.2)).collect();
        let soft: Vec<V3> = rows_v.iter().filter(|r| !r.2).map(|r| r.0).collect();
        if !soft.is_empty() {
            let n = safe_norm(soft.iter().fold(V3::ZERO, |a, b| a + *b), soft[0]);
            rs.push((n, n.dot(p), false));
        }
        // weighted least squares for the displacement d: hard rows dominate
        let mut m = [[0.0f64; 3]; 3];
        let mut b = [0.0f64; 3];
        for (n, w, hard) in &rs {
            let wt = if *hard { 1e6 } else { 1.0 };
            let na = n.to_array();
            let r = w - n.dot(p);
            for i in 0..3 {
                for j in 0..3 {
                    m[i][j] += wt * na[i] * na[j];
                }
                b[i] += wt * na[i] * r;
            }
        }
        for (i, row) in m.iter_mut().enumerate() {
            row[i] += 1e-9;
        }
        let flat = [m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2]];
        let d = solve_dense(&flat, &b, 3).map(|x| V3::new(x[0], x[1], x[2])).filter(|d| d.is_finite()).ok_or(NO_SOLVE)?;
        let q = p + d;
        if rs.iter().any(|(n, w, hard)| *hard && (n.dot(q) - w).abs() > tol) {
            return Err(STUCK.into());
        }
        if d.length() > 1e-12 {
            pos[v] = q;
            moved_v[v] = true;
        }
    }
    // vertices lying on an edge whose ends moved (T-junctions) ride along with that edge
    let cell = (diag * 1e-3).max(1e-3);
    let key = |p: V3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    for (i, p) in t.positions.iter().enumerate() {
        grid.entry(key(*p)).or_default().push(i);
    }
    let on_tol = (diag * 1e-7).max(1e-6);
    let mut follow: Vec<(usize, V3)> = vec![];
    let mut seen_edge: HashSet<(usize, usize)> = HashSet::new();
    for p in &t.polys {
        for i in 0..p.len() {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            if !(moved_v[a] || moved_v[b]) || !seen_edge.insert((a.min(b), a.max(b))) {
                continue;
            }
            let (pa, pb) = (t.positions[a], t.positions[b]);
            let ab = pb - pa;
            let l2 = ab.length_squared();
            if l2 <= 1e-24 {
                continue;
            }
            let (k0, k1) = (key(pa.min(pb) - V3::splat(on_tol)), key(pa.max(pb) + V3::splat(on_tol)));
            // long edges span many cells: walk the cells only when that stays cheap
            let span = ((k1.0 - k0.0 + 1) * (k1.1 - k0.1 + 1) * (k1.2 - k0.2 + 1)) as usize;
            let cands: Vec<usize> = if span <= 4096 {
                let mut v = vec![];
                for x in k0.0..=k1.0 {
                    for y in k0.1..=k1.1 {
                        for z in k0.2..=k1.2 {
                            if let Some(l) = grid.get(&(x, y, z)) {
                                v.extend_from_slice(l);
                            }
                        }
                    }
                }
                v
            } else {
                (0..t.positions.len()).collect()
            };
            for c in cands {
                if c == a || c == b || moved_v[c] {
                    continue;
                }
                let pc = t.positions[c];
                let s = (pc - pa).dot(ab) / l2;
                if s <= 1e-9 || s >= 1.0 - 1e-9 || (pa + ab * s - pc).length() > on_tol {
                    continue;
                }
                follow.push((c, pos[a] + (pos[b] - pos[a]) * s));
            }
        }
    }
    for (c, q) in follow {
        if !moved_v[c] {
            pos[c] = q;
            moved_v[c] = true;
        }
    }
    let mut out = Vec::with_capacity(t.polys.len());
    // planar faces with a moved vertex are rebuilt from their boundary loops: a large move
    // sweeps the outline across the face, which reshaping single polygons cannot follow
    let mut rebuilt = vec![false; t.faces.len()];
    for f in 0..t.faces.len() {
        let face = &t.faces[f];
        if !face.planar || !face.polys.iter().any(|&pi| t.polys[pi].iter().any(|&v| moved_v[v])) {
            continue;
        }
        let n = new_plane[face.polys[0]].0;
        if let Some(tris) = rebuild_planar(t, f, &pos, n, tiny_area)? {
            let tag = t.tags[face.polys[0]];
            for [a, b, c] in tris {
                let v = vec![CVertex { p: pos[a], n }, CVertex { p: pos[b], n }, CVertex { p: pos[c], n }];
                if let Some(poly) = CPolygon::new(v, tag) {
                    out.push(poly);
                }
            }
            rebuilt[f] = true;
        }
    }
    for (pi, p) in t.polys.iter().enumerate() {
        if rebuilt[t.poly_face[pi]] {
            continue;
        }
        let tag = t.tags[pi];
        let any = p.iter().any(|&v| moved_v[v]);
        if !any {
            let v: Vec<CVertex> = p.iter().enumerate().map(|(k, &i)| CVertex { p: pos[i], n: t.vnormals[pi][k] }).collect();
            out.push(CPolygon { v, plane: t.planes[pi], tag });
            continue;
        }
        // turn the shading normals with the facet
        let (n_old, n_new) = (t.planes[pi].n, new_plane[pi].0);
        let rot = glam::DQuat::from_rotation_arc(n_old, n_new);
        let planar = t.faces[t.poly_face[pi]].planar;
        let vn = |k: usize| if planar { n_new } else { safe_norm(rot * t.vnormals[pi][k], n_new) };
        // the moved polygon may have become concave: ear-clip it in its new plane
        let fr = Frame::from_normal(pos[p[0]], n_new);
        let mut idx: Vec<usize> = vec![];
        for k in 0..p.len() {
            if idx.last().is_none_or(|&l: &usize| (pos[p[l]] - pos[p[k]]).length() > 1e-12) {
                idx.push(k);
            }
        }
        while idx.len() > 1 && (pos[p[idx[0]]] - pos[p[*idx.last().unwrap()]]).length() <= 1e-12 {
            idx.pop();
        }
        if idx.len() < 3 {
            continue;
        }
        let pts2: Vec<V2> = idx.iter().map(|&k| fr.to_local(pos[p[k]])).collect();
        let area2 = polygon_area2(&pts2);
        if area2.abs() <= tiny_area {
            continue;
        }
        if area2 < 0.0 && sliver(area2.abs()) {
            // an invisible sliver that turned over: kept as it is, so no gap opens
            let v: Vec<CVertex> = idx.iter().map(|&k| CVertex { p: pos[p[k]], n: vn(k) }).collect();
            out.extend(CPolygon::new(v, tag));
            continue;
        }
        if area2 < 0.0 {
            return Err(TURNED.into());
        }
        for [i0, i1, i2] in triangulate(&pts2, &[]) {
            let (k0, k1, k2) = (idx[i0], idx[i1], idx[i2]);
            let (a0, a1, a2) = (pos[p[k0]], pos[p[k1]], pos[p[k2]]);
            let c = (a1 - a0).cross(a2 - a0);
            if c.length() * 0.5 <= tiny_area {
                continue;
            }
            if c.dot(n_new) < 0.0 && !sliver(c.length() * 0.5) {
                return Err(TURNED.into());
            }
            let v = vec![CVertex { p: a0, n: vn(k0) }, CVertex { p: a1, n: vn(k1) }, CVertex { p: a2, n: vn(k2) }];
            if let Some(poly) = CPolygon::new(v, tag) {
                out.push(poly);
            }
        }
    }
    Ok(out)
}

/// Faces worth referencing: not the zero-area slivers left where rounds meet.
pub fn significant(t: &Topology, f: usize) -> bool {
    let d = t.bbox.diagonal();
    t.faces.get(f).is_some_and(|x| x.area > (d * d * 1e-9).max(1e-9))
}

/// Triangles of planar face `f` rebuilt from its boundary loops at the new positions, or None
/// when its boundary is not a clean set of loops (then its polygons are reshaped one by one).
fn rebuild_planar(t: &Topology, f: usize, pos: &[V3], n: V3, tiny_area: f64) -> Result<Option<Vec<[usize; 3]>>, String> {
    // (Ok(None): the outline is not clean enough to rebuild from; the caller reshapes polygons)
    let polys = &t.faces[f].polys;
    let mut directed: HashMap<(usize, usize), usize> = HashMap::new();
    for &pi in polys {
        let p = &t.polys[pi];
        for i in 0..p.len() {
            let (u, v) = (p[i], p[(i + 1) % p.len()]);
            if u != v {
                *directed.entry((u, v)).or_default() += 1;
            }
        }
    }
    let mut next: HashMap<usize, usize> = HashMap::new();
    for (&(u, v), &c) in &directed {
        let back = directed.get(&(v, u)).copied().unwrap_or(0);
        if c > back {
            if c - back > 1 || next.insert(u, v).is_some() {
                return Ok(None);
            }
        }
    }
    let mut loops: Vec<Vec<usize>> = vec![];
    let mut seen: HashSet<usize> = HashSet::new();
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort();
    for s0 in starts {
        if seen.contains(&s0) {
            continue;
        }
        let mut lp = vec![];
        let mut cur = s0;
        loop {
            if !seen.insert(cur) {
                if cur != s0 {
                    return Ok(None);
                }
                break;
            }
            lp.push(cur);
            match next.get(&cur) {
                Some(&nx) => cur = nx,
                None => {
                    return Ok(None);
                }
            }
        }
        // drop repeated positions (a vertex moved onto its neighbour)
        lp.dedup_by(|a, b| (pos[*a] - pos[*b]).length() <= 1e-12);
        while lp.len() > 1 && (pos[lp[0]] - pos[*lp.last().unwrap()]).length() <= 1e-12 {
            lp.pop();
        }
        // and points in the middle of a straight run (T-junctions): ear clipping misreads them;
        // the neighbours keep them and the welded mesh joins them again
        let k = lp.len();
        let simp: Vec<usize> = (0..k)
            .filter(|&i| {
                let (a, b, c) = (pos[lp[(i + k - 1) % k]], pos[lp[i]], pos[lp[(i + 1) % k]]);
                safe_norm(b - a, V3::X).cross(safe_norm(c - b, V3::X)).length() > 1e-9
            })
            .map(|i| lp[i])
            .collect();
        let lp = simp;
        if lp.len() >= 3 {
            loops.push(lp);
        }
    }
    if loops.is_empty() {
        return Ok(Some(vec![]));
    }
    let fr = Frame::from_normal(pos[loops[0][0]], n);
    let l2: Vec<Vec<V2>> = loops.iter().map(|l| l.iter().map(|&v| fr.to_local(pos[v])).collect()).collect();
    let areas: Vec<f64> = l2.iter().map(|l| polygon_area2(l)).collect();
    let (outers, holes): (Vec<usize>, Vec<usize>) = (0..loops.len()).filter(|&i| areas[i].abs() > tiny_area).partition(|&i| areas[i] > 0.0);
    if outers.is_empty() {
        // the whole face shrank to nothing (an island laid onto its base): it disappears
        return Ok(Some(vec![]));
    }
    let mut tris = vec![];
    let mut expect = 0.0;
    let mut got = 0.0;
    for &o in &outers {
        let hs: Vec<usize> = holes.iter().copied().filter(|&h| outers.len() == 1 || point_in_polygon2(l2[h][0], &l2[o])).collect();
        expect += areas[o] + hs.iter().map(|&h| areas[h]).sum::<f64>();
        let all: Vec<usize> = loops[o].iter().copied().chain(hs.iter().flat_map(|&h| loops[h].iter().copied())).collect();
        let hv: Vec<Vec<V2>> = hs.iter().map(|&h| l2[h].clone()).collect();
        for [a, b, c] in triangulate(&l2[o], &hv) {
            let (pa, pb, pc) = (pos[all[a]], pos[all[b]], pos[all[c]]);
            let cr = (pb - pa).cross(pc - pa);
            if cr.length() * 0.5 <= tiny_area {
                continue;
            }
            if cr.dot(n) < 0.0 {
                return Ok(None);
            }
            got += cr.length() * 0.5;
            tris.push([all[a], all[b], all[c]]);
        }
    }
    // loops that cross each other leave the triangles short of (or beyond) the outline's area
    if (got - expect).abs() > expect.abs() * 1e-6 + tiny_area * 4.0 {
        return Ok(None);
    }
    Ok(Some(tris))
}

/// Area-weighted centre of faces.
pub fn faces_center(t: &Topology, set: &[usize]) -> V3 {
    let (mut c, mut a) = (V3::ZERO, 0.0);
    for &f in set {
        c += face_centroid(t, f) * t.faces[f].area;
        a += t.faces[f].area;
    }
    if a > 0.0 {
        c / a
    } else {
        V3::ZERO
    }
}

/// Convex hull of points as outward triangles (incremental hull).
pub fn convex_hull(points: &[V3], tag: u32) -> Option<Vec<CPolygon>> {
    let mut bb = BBox::default();
    for p in points {
        bb.add(*p);
    }
    let eps = (bb.diagonal() * 1e-9).max(1e-12);
    let mut pts: Vec<V3> = vec![];
    for p in points {
        if !pts.iter().any(|q| (*q - *p).length() < eps * 10.0) {
            pts.push(*p);
        }
        if pts.len() > 6000 {
            break;
        }
    }
    if pts.len() < 4 {
        return None;
    }
    // initial tetrahedron
    let i0 = 0;
    let i1 = (0..pts.len()).max_by(|&a, &b| (pts[a] - pts[i0]).length().partial_cmp(&(pts[b] - pts[i0]).length()).unwrap())?;
    let line = |k: usize| (pts[k] - pts[i0]).cross(pts[i1] - pts[i0]).length();
    let i2 = (0..pts.len()).max_by(|&a, &b| line(a).partial_cmp(&line(b)).unwrap())?;
    let nrm = (pts[i1] - pts[i0]).cross(pts[i2] - pts[i0]);
    if nrm.length() < eps {
        return None;
    }
    let plane = |k: usize| (pts[k] - pts[i0]).dot(nrm).abs();
    let i3 = (0..pts.len()).max_by(|&a, &b| plane(a).partial_cmp(&plane(b)).unwrap())?;
    if plane(i3) < eps * nrm.length() {
        return None;
    }
    let mut faces: Vec<[usize; 3]> = vec![];
    let centroid = (pts[i0] + pts[i1] + pts[i2] + pts[i3]) / 4.0;
    for f in [[i0, i1, i2], [i0, i1, i3], [i0, i2, i3], [i1, i2, i3]] {
        let n = (pts[f[1]] - pts[f[0]]).cross(pts[f[2]] - pts[f[0]]);
        faces.push(if n.dot(pts[f[0]] - centroid) < 0.0 { [f[0], f[2], f[1]] } else { f });
    }
    let mut alive = vec![true; 4];
    let tol = eps * 100.0;
    for k in 0..pts.len() {
        if [i0, i1, i2, i3].contains(&k) {
            continue;
        }
        let p = pts[k];
        let visible: Vec<usize> = (0..faces.len())
            .filter(|&i| {
                alive[i] && {
                    let f = faces[i];
                    let n = safe_norm((pts[f[1]] - pts[f[0]]).cross(pts[f[2]] - pts[f[0]]), V3::Z);
                    (p - pts[f[0]]).dot(n) > tol
                }
            })
            .collect();
        if visible.is_empty() {
            continue;
        }
        let vis: HashSet<usize> = visible.iter().copied().collect();
        let mut directed: HashSet<(usize, usize)> = HashSet::new();
        for &i in &visible {
            let f = faces[i];
            for e in 0..3 {
                directed.insert((f[e], f[(e + 1) % 3]));
            }
        }
        for &i in &visible {
            alive[i] = false;
        }
        for &i in &vis {
            let f = faces[i];
            for e in 0..3 {
                let (a, b) = (f[e], f[(e + 1) % 3]);
                // horizon: the edge's twin belongs to a face that stays
                if !directed.contains(&(b, a)) {
                    faces.push([a, b, k]);
                    alive.push(true);
                }
            }
        }
    }
    let out: Vec<CPolygon> = faces
        .iter()
        .zip(&alive)
        .filter(|(_, a)| **a)
        .filter_map(|(f, _)| {
            let v: Vec<CVertex> = f.iter().map(|&i| CVertex { p: pts[i], n: V3::ZERO }).collect();
            let mut poly = CPolygon::new(v, tag)?;
            let n = poly.plane.n;
            for q in &mut poly.v {
                q.n = n;
            }
            Some(poly)
        })
        .collect();
    (out.len() >= 4).then_some(out)
}

/// What a flexible-modelling feature does, with its values resolved.
pub enum Edit {
    /// translation, then rotation (axis direction, angle in radians) about the faces' centre
    Move { shift: V3, rot: Option<(V3, f64)> },
    Offset(f64),
    /// new plane offset (planar faces) or radius (cylinders)
    Modify(f64),
    Replace { n: V3, w: f64 },
    Remove,
    Copy(Vec<Xform>),
}

/// Applies `edit` to the faces `set` of the solid `polys` (whose topology is `t`).
/// `soft`: tags of round surfaces, which may bend to follow the change.
pub fn apply(polys: &[CPolygon], t: &Topology, set: &[usize], edit: &Edit, tag: u32, soft: &HashSet<u32>) -> Result<Vec<CPolygon>, String> {
    match apply_exact(polys, t, set, edit, tag, soft) {
        Ok(out) => Ok(out),
        // where the neighbours cannot follow (round-heavy, irregular meshes), add or cut material
        // with the solid modeller instead
        Err(e) if !geometric(&e) => Err(e),
        Err(e) => match apply_csg(polys, t, set, edit, tag, soft) {
            Some(r) => r,
            // a lone curved face has no direction it could slide in on its own
            None if matches!(edit, Edit::Move { .. }) && set.iter().any(|&f| !t.faces[f].planar) && set.len() == 1 => {
                Err("Eine einzelne gekrümmte Fläche lässt sich nicht verschieben – mit „Insel“ die ganze Ausprägung wählen.".into())
            }
            None => Err(e),
        },
    }
}

/// A closed prism over the planar face `f`: its polygons swept along the face normal from
/// `from` to `to` (signed distances from the face).
fn face_prism(t: &Topology, f: usize, from: f64, to: f64, tag: u32) -> Vec<CPolygon> {
    face_prism_wide(t, f, from, to, tag, None)
}

/// `face_prism`; with `widen` (adjacency, distance) a flat prism reaches that far past the face's
/// border wherever the border is an outer (convex) edge, so a cut there does not lie exactly in
/// the plane of the side face (exactly overlapping faces leave cracks in the solid modeller).
fn face_prism_wide(t: &Topology, f: usize, from: f64, to: f64, tag: u32, widen: Option<(&Adjacency, f64)>) -> Vec<CPolygon> {
    let n = t.faces[f].normal;
    let polys = &t.faces[f].polys;
    // flat faces sweep along their normal, curved ones along each vertex's surface normal
    let mut dir: HashMap<usize, V3> = HashMap::new();
    for &pi in polys {
        for &v in &t.polys[pi] {
            *dir.entry(v).or_insert(V3::ZERO) += if t.faces[f].planar { n } else { t.planes[pi].n * t.poly_area(pi).max(1e-12) };
        }
    }
    for d in dir.values_mut() {
        *d = safe_norm(*d, n);
    }
    let planar = t.faces[f].planar;
    // in-plane push of border vertices for `widen`
    let mut push: HashMap<usize, V3> = HashMap::new();
    if let (Some((adj, lat)), true) = (widen, planar) {
        let mut edge_face: HashMap<(usize, usize), usize> = HashMap::new();
        for (pi, p) in t.polys.iter().enumerate() {
            if t.poly_face[pi] != f {
                for i in 0..p.len() {
                    edge_face.insert((p[(i + 1) % p.len()], p[i]), t.poly_face[pi]);
                }
            }
        }
        for &pi in polys {
            let p = &t.polys[pi];
            for i in 0..p.len() {
                let (u, v) = (p[i], p[(i + 1) % p.len()]);
                if let Some(&g) = edge_face.get(&(u, v)) {
                    if adj.join(f, g) == Some(Join::Convex) {
                        let out_dir = safe_norm((t.positions[v] - t.positions[u]).cross(n), n);
                        for w in [u, v] {
                            *push.entry(w).or_insert(V3::ZERO) += out_dir;
                        }
                    }
                }
            }
        }
        for d in push.values_mut() {
            *d = safe_norm(*d, V3::ZERO) * lat;
        }
    }
    let at = |v: usize, h: f64| t.positions[v] + dir[&v] * h + push.get(&v).copied().unwrap_or(V3::ZERO);
    let tiny = (t.bbox.diagonal().powi(2) * 1e-12).max(1e-14);
    // Every polygon gets its exact plane: a plane fitted to a near-degenerate sliver comes out
    // tilted at random, and the solid modeller then splits the whole part against it.
    let poly = |v: Vec<CVertex>, n: V3| -> Option<CPolygon> {
        if v.len() < 3 {
            return None;
        }
        let a: f64 = (1..v.len() - 1).map(|k| (v[k].p - v[0].p).cross(v[k + 1].p - v[0].p).length()).sum::<f64>() * 0.5;
        if a <= tiny {
            return None;
        }
        let n = safe_norm(n, V3::Z);
        let w = n.dot(v[0].p);
        Some(CPolygon { v, plane: CPlane { n, w }, tag })
    };
    let mut out = vec![];
    let mut directed: HashSet<(usize, usize)> = HashSet::new();
    for &pi in polys {
        let p = &t.polys[pi];
        for i in 0..p.len() {
            directed.insert((p[i], p[(i + 1) % p.len()]));
        }
        for k in 1..p.len().saturating_sub(1) {
            let tri = [p[0], p[k], p[k + 1]];
            let top: Vec<CVertex> = tri.iter().map(|&v| CVertex { p: at(v, to), n: dir[&v] }).collect();
            let bot: Vec<CVertex> = tri.iter().rev().map(|&v| CVertex { p: at(v, from), n: -dir[&v] }).collect();
            if planar {
                out.extend(poly(top, n));
                out.extend(poly(bot, -n));
            } else {
                // a swept curved facet is only flat per triangle: its own plane
                let nt = (top[1].p - top[0].p).cross(top[2].p - top[0].p);
                let nb = (bot[1].p - bot[0].p).cross(bot[2].p - bot[0].p);
                out.extend(poly(top, nt));
                out.extend(poly(bot, nb));
            }
        }
    }
    let mut sides: Vec<(usize, usize)> = directed.iter().copied().filter(|&(u, v)| u != v && !directed.contains(&(v, u))).collect();
    // where the face's own outline has a gap (a crack in the mesh), bridge it so the prism closes
    let mut din: HashMap<usize, i32> = HashMap::new();
    for &(u, v) in &sides {
        *din.entry(v).or_default() += 1;
        *din.entry(u).or_default() -= 1;
    }
    let mut ends: Vec<usize> = din.iter().filter(|x| *x.1 > 0).map(|x| *x.0).collect();
    let mut starts: Vec<usize> = din.iter().filter(|x| *x.1 < 0).map(|x| *x.0).collect();
    ends.sort();
    starts.sort();
    let gap = (t.bbox.diagonal() * 1e-3).max(1e-3);
    for e in ends {
        if let Some(k) = (0..starts.len()).min_by(|&i, &j| (t.positions[starts[i]] - t.positions[e]).length().partial_cmp(&(t.positions[starts[j]] - t.positions[e]).length()).unwrap()) {
            if (t.positions[starts[k]] - t.positions[e]).length() <= gap {
                sides.push((e, starts.remove(k)));
            }
        }
    }
    for (u, v) in sides {
        let (pu, pv) = (t.positions[u], t.positions[v]);
        if (pv - pu).length() <= 1e-12 {
            continue;
        }
        let sn = safe_norm((pv - pu).cross(n), n);
        let (a0, a1, b1, b0) = (at(u, from), at(v, from), at(v, to), at(u, to));
        if planar && push.is_empty() {
            // a side wall of a flat prism is one exact rectangle
            out.extend(poly(vec![CVertex { p: a0, n: sn }, CVertex { p: a1, n: sn }, CVertex { p: b1, n: sn }, CVertex { p: b0, n: sn }], sn));
        } else {
            // two triangles: on a curved face the four corners need not lie in one plane
            let n1 = (a1 - a0).cross(b1 - a0);
            let n2 = (b1 - a0).cross(b0 - a0);
            out.extend(poly(vec![CVertex { p: a0, n: sn }, CVertex { p: a1, n: sn }, CVertex { p: b1, n: sn }], n1));
            out.extend(poly(vec![CVertex { p: a0, n: sn }, CVertex { p: b1, n: sn }, CVertex { p: b0, n: sn }], n2));
        }
    }
    out
}

/// The solid with the planar faces of `set` offset by `d(face)` by adding (outwards) or cutting
/// (inwards) a prism over each face.
/// True when sweeping face `f` by `dist` along its normal would run into another part of the
/// solid (through a thin wall, into a neighbouring rib): checked with rays from inside the face.
fn sweep_hits(t: &Topology, f: usize, dist: f64) -> bool {
    let eps = (t.bbox.diagonal() * 1e-6).max(1e-5);
    let polys = &t.faces[f].polys;
    // the face's border: near it the neighbouring faces (a round curving away) are legitimately
    // within reach, so rays start only well inside
    let mut directed: HashSet<(usize, usize)> = HashSet::new();
    for &pi in polys {
        let p = &t.polys[pi];
        for i in 0..p.len() {
            directed.insert((p[i], p[(i + 1) % p.len()]));
        }
    }
    let border: Vec<(V3, V3)> = directed.iter().filter(|&&(u, v)| u != v && !directed.contains(&(v, u))).map(|&(u, v)| (t.positions[u], t.positions[v])).collect();
    let step = (polys.len() / 200).max(1);
    polys.iter().step_by(step).any(|&pi| {
        if t.poly_area(pi) <= eps * eps {
            return false;
        }
        let p = &t.polys[pi];
        let c = p.iter().map(|&v| t.positions[v]).sum::<V3>() / p.len() as f64;
        if border.iter().any(|&(a, b)| closest_on_segment(c, a, b).0.distance(c) < dist.abs() * 1.5 + eps) {
            return false;
        }
        let n = t.planes[pi].n;
        let dir = if dist > 0.0 { n } else { -n };
        // start a hair off the face so the face itself is not hit
        let o = c + dir * eps;
        t.ray_first_hit(o, dir, 0.0).is_some_and(|h| h < dist.abs() - eps)
    })
}

/// True when cutting planar face `f` inwards by `depth` would go past the end of a sharp-edged
/// flat side wall around it (through the foot of a boss into what it stands on).
fn cut_passes_walls(t: &Topology, adj: &Adjacency, f: usize, depth: f64) -> bool {
    let face = &t.faces[f];
    if !face.planar {
        return false;
    }
    let tol = (t.bbox.diagonal() * 1e-6).max(1e-5);
    adj.nbrs[f].iter().any(|&g| {
        let wall = &t.faces[g];
        // only walls running down from a top (convex edge) end somewhere below it; walls rising
        // from a floor (concave edge) simply get longer when the floor is cut deeper. A wall too
        // small to hold half a depth × depth square is a sliver, not a wall.
        if !significant(t, g) || wall.area < 0.5 * depth * depth || !wall.planar || wall.normal.dot(face.normal).abs() > 0.9 || adj.join(f, g) != Some(Join::Convex) {
            return false;
        }
        let reach = wall.polys.iter().flat_map(|&pi| t.polys[pi].iter()).map(|&v| face.offset - face.normal.dot(t.positions[v])).fold(0.0f64, f64::max);
        reach + tol < depth
    })
}

/// Runs a solid-modeller step with a split budget sized to the part (a few hundred MB at worst);
/// None when the input is so badly conditioned that it would split without end.
fn bounded<T>(n_polys: usize, f: impl FnOnce() -> T) -> Option<T> {
    csg::with_split_budget(50 * n_polys as u64 + 500_000, f)
}

/// Most polygons a prism or shell may have before it is handed to the solid modeller.
const MAX_TOOL_POLYS: usize = 20_000;

/// A prism / shell is only handed to the solid modeller when it is a clean, closed solid of the
/// expected size: a malformed tool (jagged corner patches of rounds, an offset larger than a
/// round's radius) can make the modeller's work and memory grow without bound.
fn tool_sane(t: &Topology, f: usize, from: f64, to: f64, tool: &[CPolygon]) -> bool {
    let face = &t.faces[f];
    if tool.len() > MAX_TOOL_POLYS || face.polys.len() * 4 > MAX_TOOL_POLYS {
        return false;
    }
    let depth = (to - from).abs();
    if !face.planar {
        // the push directions must agree with the surface around every vertex
        let mut sum: HashMap<usize, V3> = HashMap::new();
        for &pi in &face.polys {
            for &v in &t.polys[pi] {
                *sum.entry(v).or_insert(V3::ZERO) += t.planes[pi].n * t.poly_area(pi).max(1e-12);
            }
        }
        for &pi in &face.polys {
            if t.poly_area(pi) <= 1e-9 {
                continue;
            }
            for &v in &t.polys[pi] {
                if safe_norm(sum[&v], t.planes[pi].n).dot(t.planes[pi].n) < 0.7 {
                    return false;
                }
            }
        }
        // a cylinder / round may only grow or shrink by less than half its radius
        match t.surface_axis(f) {
            Some((_, _, r)) if depth.max(to.abs()).max(from.abs()) < 0.5 * r => {}
            _ => return false,
        }
    }
    if open_length(tool) > (t.bbox.diagonal() * 1e-4).max(1e-3) {
        return false;
    }
    let v = csg::signed_volume(tool);
    let expect = face.area * depth;
    v > 0.0 && v > expect * 0.5 && v < expect * 2.0
}

fn offset_csg(polys: &[CPolygon], t: &Topology, set: &[usize], d: &dyn Fn(usize) -> f64, tag: u32) -> Option<Vec<CPolygon>> {
    let adj = adjacency(t);
    // reach a hair into the solid (or out of it) so the prism never only touches the face
    let eps = (t.bbox.diagonal() * 2e-5).max(1e-4);
    let mut out = polys.to_vec();
    for &f in set {
        let dist = d(f);
        if dist.abs() < 1e-9 {
            continue;
        }
        if sweep_hits(t, f, dist) {
            return None;
        }
        if dist < 0.0 && cut_passes_walls(t, &adj, f, -dist) {
            return None;
        }
        let (from, to) = if dist > 0.0 { (-eps, dist) } else { (dist, eps) };
        let tool = if dist < 0.0 { face_prism_wide(t, f, from, to, tag, Some((&adj, eps))) } else { face_prism(t, f, from, to, tag) };
        if !tool_sane(t, f, from, to, &tool) {
            return None;
        }
        let n_before = out.len();
        let cur = std::mem::take(&mut out);
        out = bounded(n_before + tool.len(), || if dist > 0.0 { csg::union_local(&cur, &tool) } else { csg::subtract_local(&cur, &tool) })?;
        // a result that exploded in size is not a sensible offset
        if out.len() > n_before * 3 + tool.len() * 4 + 1000 {
            return None;
        }
    }
    Some(out)
}

/// Accepts a solid-modeller result whose volume changed the expected way.
fn csg_ok(before_open: f64, v0: f64, out: Vec<CPolygon>, grow: Option<bool>) -> Option<Result<Vec<CPolygon>, String>> {
    let v = check(before_open, &out).ok()?;
    match grow {
        Some(true) if v <= v0 + 1e-9 => None,
        Some(false) if v >= v0 - 1e-9 => None,
        _ => Some(Ok(out)),
    }
}

/// Fallback of `apply` with the solid modeller (None: no fallback for this edit).
fn apply_csg(polys: &[CPolygon], t: &Topology, set: &[usize], edit: &Edit, tag: u32, soft: &HashSet<u32>) -> Option<Result<Vec<CPolygon>, String>> {
    let before = open_length(polys);
    let v0 = csg::signed_volume(polys);
    let all_planar = set.iter().all(|&f| t.faces[f].planar);
    match edit {
        Edit::Offset(d) => csg_ok(before, v0, offset_csg(polys, t, set, &|_| *d, tag)?, Some(*d > 0.0)),
        Edit::Modify(value) => {
            // planes: to the new offset; cylinders: by the change of radius, outwards or inwards
            let mut dist: HashMap<usize, f64> = HashMap::new();
            for &f in set {
                let d = if t.faces[f].planar {
                    value - t.faces[f].offset
                } else {
                    let (p, u, r) = t.surface_axis(f)?;
                    let fr = face_ref(t, f);
                    let radial = (fr.point - p) - u * (fr.point - p).dot(u);
                    let out_side = fr.normal.dot(radial) > 0.0;
                    if out_side { value - r } else { r - value }
                };
                dist.insert(f, d);
            }
            let out = offset_csg(polys, t, set, &|f| dist[&f], tag)?;
            csg_ok(before, v0, out, None)
        }
        Edit::Replace { n, w } if all_planar => {
            // only parallel faces can be put onto the plane by a prism
            if set.iter().any(|&f| t.faces[f].normal.dot(*n).abs() < 1.0 - 1e-9) {
                return None;
            }
            let out = offset_csg(polys, t, set, &|f| {
                let fn_ = t.faces[f].normal;
                let tw = if fn_.dot(*n) > 0.0 { *w } else { -*w };
                tw - t.faces[f].offset
            }, tag)?;
            csg_ok(before, v0, out, None)
        }
        Edit::Move { shift, rot: None } => {
            let adj = adjacency(t);
            let island = set.len() > 1 && base_plane(t, &adj, set).is_some();
            if island {
                // cut the island (or fill the cut) where it is and add a copy where it goes
                let piece = copy_piece(polys, t, set, tag).ok()?;
                let cut = is_cut(t, &adj, set);
                let removed = apply(polys, t, set, &Edit::Remove, tag, soft).ok()?;
                let x = Xform::translation(*shift);
                let copy: Vec<CPolygon> = piece.iter().map(|p| p.transformed(&x)).collect();
                let out = bounded(removed.len() + copy.len(), || if cut { csg::subtract_local(&removed, &copy) } else { csg::union_local(&removed, &copy) })?;
                return csg_ok(before, v0, out, None);
            }
            if !all_planar {
                return None;
            }
            // a flat face only moves along its normal
            let out = offset_csg(polys, t, set, &|f| t.faces[f].normal.dot(*shift), tag)?;
            csg_ok(before, v0, out, None)
        }
        _ => None,
    }
}

fn apply_exact(polys: &[CPolygon], t: &Topology, set: &[usize], edit: &Edit, tag: u32, soft: &HashSet<u32>) -> Result<Vec<CPolygon>, String> {
    let before = open_length(polys);
    let v0 = csg::signed_volume(polys);
    match edit {
        Edit::Move { shift, rot } => {
            let c = faces_center(t, set);
            let xf = |p: V3| -> V3 {
                let q = p + *shift;
                match rot {
                    Some((u, a)) => rotate_point(q, c + *shift, *u, *a),
                    None => q,
                }
            };
            let xv = |v: V3| match rot {
                Some((u, a)) => rotate_vec(v, *u, *a),
                None => v,
            };
            let out = move_faces_rigid(
                soft,
                t,
                set,
                &|_, n, w| {
                    let n2 = safe_norm(xv(n), n);
                    (n2, n2.dot(xf(n * w)))
                },
                Some(&xf),
            )?;
            check(before, &out)?;
            Ok(out)
        }
        Edit::Offset(d) => {
            let out = move_faces(soft, t, set, &|_, n, w| (n, w + d))?;
            check(before, &out)?;
            Ok(out)
        }
        Edit::Modify(value) => {
            let axes: HashMap<usize, (V3, f64)> = set
                .iter()
                .filter(|&&f| !t.faces[f].planar)
                .map(|&f| t.surface_axis(f).map(|(p, _, r)| (f, (p, r))).ok_or("Analytisch ändern geht nur für ebene und zylindrische Flächen."))
                .collect::<Result<_, _>>()?;
            if axes.values().any(|a| a.1 <= 1e-9) || (!axes.is_empty() && *value <= 0.0) {
                return Err("Der Radius muss größer als 0 sein.".into());
            }
            let out = move_faces(soft, t, set, &|f, n, w| match axes.get(&f) {
                // every facet keeps its direction; its distance from the axis scales with the radius
                Some(&(p, r)) => (n, n.dot(p) + (w - n.dot(p)) * value / r),
                None => (n, *value),
            })?;
            check(before, &out)?;
            Ok(out)
        }
        Edit::Replace { n: tn, w: tw } => {
            if set.iter().any(|&f| !t.faces[f].planar) {
                return Err("Nur ebene Flächen können auf eine Ebene gesetzt werden.".into());
            }
            let out = move_faces(soft, t, set, &|_, n, _| if n.dot(*tn) >= 0.0 { (*tn, *tw) } else { (-*tn, -*tw) })?;
            check(before, &out)?;
            Ok(out)
        }
        Edit::Remove => {
            let adj = adjacency(t);
            let cut = is_cut(t, &adj, set);
            // first choice: lay the faces onto the base / rim, the neighbours close over them
            if let Some((_, bn, bw)) = base_plane(t, &adj, set) {
                if let Ok(v) = move_faces(soft, t, set, &|_, _, _| (bn, bw)).and_then(|out| check(before, &out).map(|v| (v, out))) {
                    let (v, out) = v;
                    if (cut && v >= v0 - 1e-9) || (!cut && v <= v0 + 1e-9) {
                        return Ok(out);
                    }
                }
            }
            // otherwise: fill the cut / cut away the island with its convex hull
            let hull = convex_hull(&face_verts(t, set), tag).ok_or("Die gewählten Flächen umschließen kein Volumen.")?;
            let out = bounded(polys.len() + hull.len(), || if cut { csg::union_local(polys, &hull) } else { csg::subtract_local(polys, &hull) }).ok_or(IRREGULAR)?;
            let v = check(before, &out)?;
            if (cut && v < v0 - 1e-9) || (!cut && v > v0 + 1e-9) {
                return Err("Die Geometrie kann so nicht entfernt werden.".into());
            }
            Ok(out)
        }
        Edit::Copy(xfs) => {
            if xfs.is_empty() {
                return Ok(polys.to_vec());
            }
            let adj = adjacency(t);
            let cut = is_cut(t, &adj, set);
            let piece = copy_piece(polys, t, set, tag)?;
            let mut out = polys.to_vec();
            for x in xfs {
                let copy: Vec<CPolygon> = piece
                    .iter()
                    .map(|p| {
                        let mut q = p.transformed(x);
                        q.tag = tag;
                        q
                    })
                    .collect();
                let cur = std::mem::take(&mut out);
                out = bounded(cur.len() + copy.len(), || if cut { csg::subtract_local(&cur, &copy) } else { csg::union_local(&cur, &copy) }).ok_or(IRREGULAR)?;
            }
            check(before, &out)?;
            Ok(out)
        }
    }
}

/// The island's material (or the cut's empty space) as a closed solid, reaching a little past
/// its base so a copy joins without a seam.
fn copy_piece(polys: &[CPolygon], t: &Topology, set: &[usize], tag: u32) -> Result<Vec<CPolygon>, String> {
    let adj = adjacency(t);
    let cut = is_cut(t, &adj, set);
    let mut pts = face_verts(t, set);
    let ext = (t.bbox.diagonal() * 0.01).clamp(0.05, 0.5);
    if let Some((_, bn, bw)) = base_plane(t, &adj, set) {
        let tol = (t.bbox.diagonal() * 1e-6).max(1e-5);
        let shift = if cut { bn * ext } else { -bn * ext };
        let near: Vec<V3> = pts.iter().filter(|p| (p.dot(bn) - bw).abs() < tol).map(|p| *p + shift).collect();
        pts.extend(near);
    }
    let hull = convex_hull(&pts, tag).ok_or("Die gewählten Flächen umschließen kein Volumen.")?;
    let piece = bounded(polys.len() + hull.len(), || if cut { csg::subtract(&hull, polys) } else { csg::intersect(polys, &hull) }).ok_or(IRREGULAR)?;
    if piece.is_empty() {
        return Err("Von den gewählten Flächen lässt sich nichts kopieren.".into());
    }
    Ok(piece)
}

/// Polygons with recomputed planes (after edits that may leave them slightly non-planar).
pub fn replane(polys: Vec<CPolygon>) -> Vec<CPolygon> {
    polys
        .into_iter()
        .filter_map(|mut p| {
            let pts: Vec<V3> = p.v.iter().map(|q| q.p).collect();
            let pl: CPlane = CPlane::newell(&pts)?;
            p.plane = pl;
            Some(p)
        })
        .collect()
}

/// Imported faceted geometry (a faceted STEP or a mesh) carries every facet of a cylinder or a
/// round as its own flat face. Strips that meet along parallel edges at a small angle, all
/// turning about the same axis, are one curved surface: returns a group number per face so
/// such strips can share one surface tag. Faces that are not strips keep a group of their own.
pub fn import_surface_groups(faces: &[crate::model::features::ImportFace]) -> Vec<usize> {
    let n = faces.len();
    let pos = |f: usize, i: u32| -> Option<V3> { faces[f].v.get(i as usize).map(|q| V3::new(q[0] as f64, q[1] as f64, q[2] as f64)) };
    // the plane normal of each flat face (None: curved, empty or not flat)
    let normal: Vec<Option<V3>> = (0..n)
        .map(|f| {
            let mut nn: Option<V3> = None;
            for t in &faces[f].t {
                let (a, b, c) = (pos(f, t[0])?, pos(f, t[1])?, pos(f, t[2])?);
                let m = (b - a).cross(c - a);
                if m.length() < 1e-12 {
                    continue;
                }
                let m = m.normalize();
                match nn {
                    None => nn = Some(m),
                    Some(k) if k.dot(m) > 1.0 - 1e-6 => {}
                    _ => return None,
                }
            }
            nn
        })
        .collect();
    let q = |p: V3| ((p.x * 1e4).round() as i64, (p.y * 1e4).round() as i64, (p.z * 1e4).round() as i64);
    // boundary edges of each face (edges used by one of its triangles only)
    let mut edges: HashMap<((i64, i64, i64), (i64, i64, i64)), Vec<(usize, V3, V3)>> = HashMap::new();
    for f in 0..n {
        if normal[f].is_none() {
            continue;
        }
        let mut own: HashMap<((i64, i64, i64), (i64, i64, i64)), (usize, V3, V3)> = HashMap::new();
        let mut count: HashMap<((i64, i64, i64), (i64, i64, i64)), usize> = HashMap::new();
        for t in &faces[f].t {
            for k in 0..3 {
                let (Some(a), Some(b)) = (pos(f, t[k]), pos(f, t[(k + 1) % 3])) else { continue };
                let (qa, qb) = (q(a), q(b));
                let key = if qa < qb { (qa, qb) } else { (qb, qa) };
                *count.entry(key).or_default() += 1;
                own.insert(key, (f, a, b));
            }
        }
        for (k, c) in count {
            if c == 1 {
                edges.entry(k).or_default().push(own[&k]);
            }
        }
    }
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        let mut x = x;
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    // the axis direction each strip turns about, from its first smooth seam
    let mut axis: Vec<Option<V3>> = vec![None; n];
    let cos_max = 35f64.to_radians().cos();
    let mut seams: Vec<(usize, usize, V3)> = vec![];
    for list in edges.values() {
        if list.len() != 2 || list[0].0 == list[1].0 {
            continue;
        }
        let (f, g) = (list[0].0, list[1].0);
        let (Some(nf), Some(ng)) = (normal[f], normal[g]) else { continue };
        let c = nf.dot(ng);
        if c >= 1.0 - 1e-9 || c < cos_max {
            continue;
        }
        let e = list[0].2 - list[0].1;
        if e.length() < 1e-9 {
            continue;
        }
        let e = e.normalize();
        if nf.dot(e).abs() > 1e-4 || ng.dot(e).abs() > 1e-4 {
            continue;
        }
        seams.push((f, g, e));
    }
    seams.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    for (f, g, e) in seams {
        let same = |a: Option<V3>| a.is_none_or(|a| a.dot(e).abs() > 1.0 - 1e-4);
        if !same(axis[f]) || !same(axis[g]) {
            continue;
        }
        axis[f] = Some(e);
        axis[g] = Some(e);
        let (rf, rg) = (find(&mut parent, f), find(&mut parent, g));
        if rf != rg {
            parent[rf] = rg;
        }
    }
    let roots: Vec<usize> = (0..n).map(|f| find(&mut parent, f)).collect();
    let mut size: HashMap<usize, usize> = HashMap::new();
    for &r in &roots {
        *size.entry(r).or_default() += 1;
    }
    // a pair of strips is a bent flange, not a surface: only groups of three and more
    (0..n).map(|f| if size[&roots[f]] >= 3 { roots[f] } else { f }).collect()
}
