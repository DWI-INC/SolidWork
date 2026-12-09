//! Welding of assemblies: weld seams between components, built as solid beads along the
//! picked edges or face pairs, edge preparations (bevels cut into the parts), weld symbols
//! to ISO 2553 and the weld table (type, size, welded length, filler mass).
//!
//! The seams are stored with the assembly (`AssemblyData::welds`). Every reference is kept in
//! the coordinates of its component's part, so a seam follows the parts when they move or change.
//! Geometry is resolved against the uncut parts, so the edge preparations never remove the
//! edges a seam was picked on.

use super::assembly::{AssemblyData, Component, Placement};
use super::regen::RegenResult;
use crate::kernel::csg::{self, CPolygon};
use crate::kernel::math::*;
use crate::kernel::topology::{EdgeRef, FaceRef, Topology, BODY_SHIFT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Surface tag of the faces a preparation cuts into a part (inside the part's tag space).
pub const PREP_TAG: u32 = (1 << BODY_SHIFT) - 7;
/// Surface tag of weld beads.
pub const BEAD_TAG: u32 = (1 << BODY_SHIFT) - 9;
/// Colour of weld beads in the graphics window.
pub const BEAD_COLOR: [f32; 3] = [0.86, 0.55, 0.22];

// ---------------------------------------------------------------- data

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WeldType {
    /// Kehlnaht
    Fillet,
    /// Stumpfnaht (I-, V-, Y- or HV-Fuge)
    Groove,
    /// Punktnaht
    Spot,
    /// Lochnaht
    Plug,
}

impl WeldType {
    pub const ALL: [WeldType; 4] = [WeldType::Fillet, WeldType::Groove, WeldType::Spot, WeldType::Plug];
    pub fn name(self) -> &'static str {
        match self {
            WeldType::Fillet => "Kehlnaht",
            WeldType::Groove => "Stumpfnaht",
            WeldType::Spot => "Punktnaht",
            WeldType::Plug => "Lochnaht",
        }
    }
    /// ISO 4063 process the seam type is usually made with.
    pub fn default_process(self) -> u16 {
        match self {
            WeldType::Spot => 21,
            _ => 135,
        }
    }
}

/// Joint preparation of a butt weld (ISO 9692-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Groove {
    I,
    V,
    Y,
    HV,
}

impl Groove {
    pub const ALL: [Groove; 4] = [Groove::I, Groove::V, Groove::Y, Groove::HV];
    pub fn name(self) -> &'static str {
        match self {
            Groove::I => "I-Naht",
            Groove::V => "V-Naht",
            Groove::Y => "Y-Naht",
            Groove::HV => "HV-Naht",
        }
    }
    /// Usual opening angle (V, Y: included angle; HV: bevel angle), degrees.
    pub fn default_angle(self) -> f64 {
        match self {
            Groove::I => 0.0,
            Groove::V | Groove::Y => 60.0,
            Groove::HV => 45.0,
        }
    }
}

/// What a seam was picked on. Everything is in the coordinates of the component's part.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum WeldRef {
    /// an edge of component `comp` lying on a face of another component
    Edge { comp: u64, edge: EdgeRef },
    /// two planar faces of different components
    Faces { a: u64, fa: FaceRef, b: u64, fb: FaceRef },
}

impl WeldRef {
    pub fn comps(&self) -> Vec<u64> {
        match *self {
            WeldRef::Edge { comp, .. } => vec![comp],
            WeldRef::Faces { a, b, .. } => vec![a, b],
        }
    }
}

/// One weld seam (one row of the weld table).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weld {
    pub id: u64,
    pub name: String,
    pub ty: WeldType,
    #[serde(default = "groove_v")]
    pub groove: Groove,
    pub refs: Vec<WeldRef>,
    /// Kehlnaht: a-Maß (or the leg length z with `leg`); Stumpfnaht: Nahtdicke s (0 = plate
    /// thickness); Punkt-/Lochnaht: diameter d. Millimetres.
    pub size: f64,
    /// the fillet size is the leg length z instead of the throat a
    #[serde(default)]
    pub leg: bool,
    /// welded length from the start of the edge, 0 = the whole edge
    #[serde(default)]
    pub length: f64,
    /// unterbrochene Naht: (Einzelnahtlänge l, Teilung p) in mm
    #[serde(default)]
    pub intermittent: Option<(f64, f64)>,
    /// Punkt-/Lochnaht: Teilung (spacing of the centres), mm
    #[serde(default = "pitch_default")]
    pub pitch: f64,
    /// ringsum: the whole outline of the contact face
    #[serde(default)]
    pub all_around: bool,
    /// Baustellennaht
    #[serde(default)]
    pub field: bool,
    /// Kehlnaht on both sides of the joint
    #[serde(default)]
    pub both_sides: bool,
    /// Stumpfnaht: opening angle in degrees (V, Y: included; HV: bevel)
    #[serde(default = "angle_default")]
    pub angle: f64,
    /// Stumpfnaht: root gap b, mm
    #[serde(default)]
    pub gap: f64,
    /// Y-Naht: root face c, mm
    #[serde(default)]
    pub root: f64,
    /// cut the edge preparation (bevels, gap, plug holes) into the parts
    #[serde(default = "yes")]
    pub prepare: bool,
    /// ISO 4063 process number
    #[serde(default = "process_default")]
    pub process: u16,
    #[serde(default)]
    pub suppressed: bool,
}

fn groove_v() -> Groove {
    Groove::V
}
fn pitch_default() -> f64 {
    40.0
}
fn angle_default() -> f64 {
    60.0
}
fn yes() -> bool {
    true
}
fn process_default() -> u16 {
    135
}

impl Weld {
    pub fn new(id: u64, ty: WeldType) -> Weld {
        Weld {
            id,
            name: format!("Naht {}", id),
            ty,
            groove: Groove::V,
            refs: vec![],
            size: match ty {
                WeldType::Fillet => 4.0,
                WeldType::Groove => 0.0,
                WeldType::Spot => 6.0,
                WeldType::Plug => 12.0,
            },
            leg: false,
            length: 0.0,
            intermittent: None,
            pitch: 40.0,
            all_around: false,
            field: false,
            both_sides: false,
            angle: 60.0,
            gap: 0.0,
            root: 0.0,
            prepare: true,
            process: ty.default_process(),
            suppressed: false,
        }
    }

    /// Throat a of a fillet weld whose legs open by `theta` (radians).
    pub fn throat(&self, theta: f64) -> f64 {
        if self.leg {
            self.size * (theta / 2.0).cos()
        } else {
            self.size
        }
    }
}

/// Filler metals offered in the setup (name, density in kg/mm³).
pub const FILLERS: [(&str, f64); 4] = [
    ("G3Si1 – unlegierter Stahl", 7.85e-6),
    ("G 19 9 L Si – CrNi-Stahl", 7.9e-6),
    ("S Al 5356 – AlMg5", 2.64e-6),
    ("S Al 4043 – AlSi5", 2.68e-6),
];

/// ISO 4063 processes offered in the setup.
pub const PROCESSES: [(u16, &str); 6] = [
    (135, "MAG-Schweißen"),
    (131, "MIG-Schweißen"),
    (141, "WIG-Schweißen"),
    (111, "Lichtbogenhandschweißen"),
    (21, "Widerstandspunktschweißen"),
    (52, "Laserstrahlschweißen"),
];

pub fn process_name(n: u16) -> &'static str {
    PROCESSES.iter().find(|p| p.0 == n).map(|p| p.1).unwrap_or("")
}

/// All seams of an assembly and the welding setup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeldSet {
    pub welds: Vec<Weld>,
    /// index into `FILLERS`
    #[serde(default)]
    pub filler: usize,
    /// show the ISO 2553 symbols in the graphics window
    #[serde(default = "yes")]
    pub symbols: bool,
    /// show the weld symbols and the weld table in drawings
    #[serde(default = "yes")]
    pub in_drawings: bool,
}

impl Default for WeldSet {
    fn default() -> Self {
        WeldSet { welds: vec![], filler: 0, symbols: true, in_drawings: true }
    }
}

impl WeldSet {
    pub fn is_empty(&self) -> bool {
        self.welds.is_empty()
    }
    pub fn next_id(&self) -> u64 {
        self.welds.iter().map(|w| w.id).max().unwrap_or(0) + 1
    }
    pub fn density(&self) -> f64 {
        FILLERS[self.filler.min(FILLERS.len() - 1)].1
    }
}

// ---------------------------------------------------------------- resolving references

/// What the seams are resolved against: the components, their (uncut) parts and placements.
pub struct Ctx<'a> {
    pub comps: &'a [Component],
    pub parts: &'a HashMap<String, Arc<RegenResult>>,
    pub placed: &'a HashMap<u64, Placement>,
}

impl<'a> Ctx<'a> {
    pub fn of(asm: &'a AssemblyData, res: &'a super::assembly::AsmResult) -> Ctx<'a> {
        Ctx { comps: &asm.components, parts: &res.parts, placed: &res.placements }
    }
    fn comp(&self, id: u64) -> Option<(&'a Component, &'a RegenResult, Placement)> {
        let c = self.comps.iter().find(|c| c.id == id && !c.suppressed)?;
        let p = self.parts.get(&c.part)?;
        let pl = self.placed.get(&id).copied().unwrap_or(c.placement);
        Some((c, p, pl))
    }
    /// The component (other than `not`) whose solid contains the world point `q`.
    fn inside(&self, q: V3, not: u64) -> Option<u64> {
        for c in self.comps.iter().filter(|c| c.id != not && !c.suppressed) {
            let Some(p) = self.parts.get(&c.part) else { continue };
            let pl = self.placed.get(&c.id).copied().unwrap_or(c.placement);
            let l = pl.inverse().point(q);
            let b = &p.topo.bbox;
            if b.is_empty() || l.x < b.min.x || l.y < b.min.y || l.z < b.min.z || l.x > b.max.x || l.y > b.max.y || l.z > b.max.z {
                continue;
            }
            if p.topo.contains(l) {
                return Some(c.id);
            }
        }
        None
    }
}

/// A point of a seam's path with the joint's directions there (world coordinates).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Station {
    pub p: V3,
    /// normal of the welded component's face that touches the partner (points into the partner)
    pub nc: V3,
    /// normal of the welded component's free face at the seam
    pub no: V3,
}

/// A resolved seam path.
#[derive(Clone, Debug)]
pub struct Seam {
    pub st: Vec<Station>,
    pub closed: bool,
    /// component the seam was picked on
    pub comp: u64,
    pub partner: Option<u64>,
    /// thickness of `comp` below its free face (along −no), 0 when unknown
    pub thick: f64,
    /// thickness of `comp` from its contact face (along −nc), 0 when unknown
    pub thick_c: f64,
    /// thickness of the partner from the contact face (along nc), 0 when unknown
    pub thick_p: f64,
}

impl Seam {
    pub fn length(&self) -> f64 {
        let n = self.st.len();
        let segs = if self.closed { n } else { n.saturating_sub(1) };
        (0..segs).map(|i| (self.st[(i + 1) % n].p - self.st[i].p).length()).sum()
    }
    pub fn mid(&self) -> Station {
        let l = self.length();
        self.at(l / 2.0)
    }
    /// Station at arc length `s` (interpolated).
    pub fn at(&self, s: f64) -> Station {
        let n = self.st.len();
        if n == 1 {
            return self.st[0];
        }
        let segs = if self.closed { n } else { n - 1 };
        let mut acc = 0.0;
        for i in 0..segs {
            let (a, b) = (self.st[i], self.st[(i + 1) % n]);
            let l = (b.p - a.p).length();
            if acc + l >= s || i + 1 == segs {
                let t = if l > 1e-12 { ((s - acc) / l).clamp(0.0, 1.0) } else { 0.0 };
                return Station { p: a.p.lerp(b.p, t), nc: safe_norm(a.nc.lerp(b.nc, t), a.nc), no: safe_norm(a.no.lerp(b.no, t), a.no) };
            }
            acc += l;
        }
        self.st[n - 1]
    }
    /// Open sub-path between arc lengths s0 < s1.
    pub fn sub(&self, s0: f64, s1: f64) -> Vec<Station> {
        let n = self.st.len();
        let segs = if self.closed { n } else { n.saturating_sub(1) };
        let mut out = vec![self.at(s0)];
        let mut acc = 0.0;
        for i in 0..segs {
            let l = (self.st[(i + 1) % n].p - self.st[i].p).length();
            acc += l;
            if acc > s0 + 1e-9 && acc < s1 - 1e-9 {
                out.push(self.st[(i + 1) % n]);
            }
        }
        out.push(self.at(s1));
        out
    }
    /// Tangent at station `i`.
    pub fn tangent(st: &[Station], i: usize, closed: bool) -> V3 {
        let n = st.len();
        let prev = if i > 0 { Some(st[i - 1].p) } else if closed { Some(st[n - 1].p) } else { None };
        let next = if i + 1 < n { Some(st[i + 1].p) } else if closed { Some(st[0].p) } else { None };
        let d = match (prev, next) {
            (Some(a), Some(b)) => safe_norm(st[i].p - a, V3::ZERO) + safe_norm(b - st[i].p, V3::ZERO),
            (Some(a), None) => st[i].p - a,
            (None, Some(b)) => b - st[i].p,
            _ => V3::X,
        };
        safe_norm(d, V3::X)
    }
}

/// Distance through the solid from `o` (just outside or on its surface) along `d`.
fn thickness(t: &Topology, o: V3, d: V3) -> f64 {
    let start = o - d * 0.02;
    let Some(t1) = t.ray_first_hit(start, d, 1e-6) else { return 0.0 };
    match t.ray_first_hit(start, d, t1 + 1e-4) {
        Some(t2) => t2 - t1,
        None => 0.0,
    }
}

/// Seams of an edge: decides which of the edge's two faces touches another component.
fn edge_seams(ctx: &Ctx, comp: u64, er: &EdgeRef, all_around: bool, both: bool) -> Result<Vec<Seam>, String> {
    let (c, part, pl) = ctx.comp(comp).ok_or("Komponente der Kante fehlt")?;
    let t = &part.topo;
    let ci = t.match_chain(er).ok_or_else(|| format!("Kante an {} nicht mehr gefunden", c.part))?;
    let ch = &t.chains[ci];
    let k = ch.points.len() / 2;
    let mid = pl.point(ch.points[k]);
    let (na, nb) = (pl.vector(ch.n_a[k]), pl.vector(ch.n_b[k]));
    let size = (t.bbox.diagonal() * 0.004).clamp(0.05, 0.5);
    // probe just beyond each face, a little under the component: inside a partner = contact face
    // (the first probe, under the component, is the telling one; the second only decides when
    // neither first probe finds a partner, e.g. on a thin flange)
    let first = |nc: V3, no: V3| ctx.inside(mid + nc * size - no * size * 2.0, comp);
    let second = |nc: V3, no: V3| ctx.inside(mid + nc * size + no * size * 0.5, comp);
    let decide = |pa: Option<u64>, pb: Option<u64>| match (pa, pb) {
        (Some(p), None) => Some((true, Some(p))),
        (None, Some(p)) => Some((false, Some(p))),
        _ => None,
    };
    let (contact_a, partner) = decide(first(na, nb), first(nb, na))
        .or_else(|| decide(first(na, nb).or_else(|| second(na, nb)), first(nb, na).or_else(|| second(nb, na))))
        .unwrap_or_else(|| {
            let p = first(na, nb).or_else(|| second(na, nb)).or_else(|| first(nb, na)).or_else(|| second(nb, na));
            (true, p)
        });
    // `ca`: face a of the chain is the contact face
    let chain_seam = |ci: usize, ca: bool| -> Seam {
        let ch = &t.chains[ci];
        let st = (0..ch.points.len())
            .map(|i| {
                let (a, b) = (pl.vector(ch.n_a[i]), pl.vector(ch.n_b[i]));
                let (nc, no) = if ca { (a, b) } else { (b, a) };
                Station { p: pl.point(ch.points[i]), nc, no }
            })
            .collect::<Vec<_>>();
        let m = st[st.len() / 2];
        let li = pl.inverse();
        let thick = thickness(t, li.point(m.p), li.vector(-m.no));
        let thick_c = thickness(t, li.point(m.p - m.no * 0.05), li.vector(-m.nc));
        let thick_p = partner
            .and_then(|p| ctx.comp(p))
            .map(|(_, pp, ppl)| {
                let li = ppl.inverse();
                thickness(&pp.topo, li.point(m.p - m.no * 0.05), li.vector(m.nc))
            })
            .unwrap_or(0.0);
        Seam { st, closed: ch.closed, comp, partner, thick, thick_c, thick_p }
    };
    let mut out = vec![chain_seam(ci, contact_a)];
    if all_around {
        // every other edge around the contact face that also touches a partner
        let face = if contact_a { ch.face_a } else { ch.face_b };
        for (j, cj) in t.chains.iter().enumerate() {
            if j == ci || (cj.face_a != face && cj.face_b != face) {
                continue;
            }
            let ca = cj.face_a == face;
            let kk = cj.points.len() / 2;
            let (nc, no) = if ca { (cj.n_a[kk], cj.n_b[kk]) } else { (cj.n_b[kk], cj.n_a[kk]) };
            let q = pl.point(cj.points[kk]) + pl.vector(nc) * size - pl.vector(no) * size * 2.0;
            if ctx.inside(q, comp).is_none() {
                continue;
            }
            out.push(chain_seam(j, ca));
        }
    }
    if both {
        // the matching edge on the far side of the component (double fillet of a T-joint)
        let extra: Vec<Seam> = out.iter().filter(|s| s.thick > 0.0).map(|s| Seam { st: s.st.iter().map(|q| Station { p: q.p - q.no * s.thick, nc: q.nc, no: -q.no }).collect(), ..s.clone() }).collect();
        out.extend(extra);
    }
    Ok(out)
}

/// Points of a planar face of `t` (local) in world coordinates.
fn face_points(t: &Topology, f: usize, pl: &Placement) -> Vec<V3> {
    let mut v: Vec<usize> = t.faces[f].polys.iter().flat_map(|&pi| t.polys[pi].iter().copied()).collect();
    v.sort_unstable();
    v.dedup();
    v.into_iter().map(|i| pl.point(t.positions[i])).collect()
}

/// Seam between two planar faces of different components.
fn face_seams(ctx: &Ctx, a: u64, fa: &FaceRef, b: u64, fb: &FaceRef) -> Result<Vec<Seam>, String> {
    let (ca, pa, pla) = ctx.comp(a).ok_or("Komponente der ersten Fläche fehlt")?;
    let (cb, pb, plb) = ctx.comp(b).ok_or("Komponente der zweiten Fläche fehlt")?;
    let ia = pa.topo.match_face(fa.point, fa.normal).ok_or_else(|| format!("Fläche an {} nicht mehr gefunden", ca.part))?;
    let ib = pb.topo.match_face(fb.point, fb.normal).ok_or_else(|| format!("Fläche an {} nicht mehr gefunden", cb.part))?;
    let na = pla.vector(pa.topo.faces[ia].normal);
    let nb = plb.vector(pb.topo.faces[ib].normal);
    let qa = face_points(&pa.topo, ia, &pla);
    let qb = face_points(&pb.topo, ib, &plb);
    let ca0 = pla.point(pa.topo.faces[ia].center);
    let cb0 = plb.point(pb.topo.faces[ib].center);
    let cross = na.cross(nb);
    if cross.length() < 0.05 {
        // parallel faces (lap joint): the seam runs along the middle of the overlap
        if na.dot(nb) > 0.0 {
            return Err("Die Flächen zeigen in dieselbe Richtung; zwei aufeinanderliegende Flächen wählen".into());
        }
        let fr = Frame::plane_through(ca0, na);
        let range = |q: &[V3]| {
            let mut lo = V2::splat(f64::INFINITY);
            let mut hi = V2::splat(f64::NEG_INFINITY);
            for p in q {
                let l = fr.to_local(*p);
                lo = lo.min(l);
                hi = hi.max(l);
            }
            (lo, hi)
        };
        let (la, ha) = range(&qa);
        let (lb, hb) = range(&qb);
        let (lo, hi) = (la.max(lb), ha.min(hb));
        if lo.x >= hi.x || lo.y >= hi.y {
            return Err("Die Flächen überlappen sich nicht".into());
        }
        let c = (lo + hi) / 2.0;
        let (p0, p1, dir2) = if hi.x - lo.x >= hi.y - lo.y { (V2::new(lo.x, c.y), V2::new(hi.x, c.y), V2::Y) } else { (V2::new(c.x, lo.y), V2::new(c.x, hi.y), V2::X) };
        let w = |q: V2| fr.to_world(q);
        let no = safe_norm(fr.dir_to_world(dir2), V3::X);
        let st = vec![Station { p: w(p0), nc: na, no }, Station { p: w(p1), nc: na, no }];
        let li = pla.inverse();
        let m = (w(p0) + w(p1)) / 2.0;
        let thick_c = thickness(&pa.topo, li.point(m), li.vector(-na));
        let lb = plb.inverse();
        let thick_p = thickness(&pb.topo, lb.point(m), lb.vector(na));
        return Ok(vec![Seam { st, closed: false, comp: a, partner: Some(b), thick: 0.0, thick_c, thick_p }]);
    }
    // corner between the faces: the line where the planes meet, over the faces' common extent
    let dir = cross.normalize();
    let (wa, wb) = (na.dot(ca0), nb.dot(cb0));
    // point on both planes nearest the origin
    let p0 = (cross.cross(nb) * wa + na.cross(cross) * wb) / cross.length_squared();
    let span = |q: &[V3]| q.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min((*p - p0).dot(dir)), hi.max((*p - p0).dot(dir))));
    let (la, ha) = span(&qa);
    let (lb, hb) = span(&qb);
    let (lo, hi) = (la.max(lb), ha.min(hb));
    if hi - lo < 1e-6 {
        return Err("Die Flächen haben keine gemeinsame Kante".into());
    }
    // the first face is the free face of its component, the second one is touched by it
    let st = vec![Station { p: p0 + dir * lo, nc: -nb, no: na }, Station { p: p0 + dir * hi, nc: -nb, no: na }];
    let m = p0 + dir * (lo + hi) / 2.0;
    let li = pla.inverse();
    let thick = thickness(&pa.topo, li.point(m - nb * 0.05), li.vector(-na));
    Ok(vec![Seam { st, closed: false, comp: a, partner: Some(b), thick, thick_c: 0.0, thick_p: 0.0 }])
}

/// The paths of a seam in world coordinates.
pub fn seams(w: &Weld, ctx: &Ctx) -> Result<Vec<Seam>, String> {
    let mut out = vec![];
    for r in &w.refs {
        let s = match r {
            WeldRef::Edge { comp, edge } => edge_seams(ctx, *comp, edge, w.all_around, w.both_sides && w.ty == WeldType::Fillet)?,
            WeldRef::Faces { a, fa, b, fb } => {
                let mut s = face_seams(ctx, *a, fa, *b, fb)?;
                if w.both_sides && w.ty == WeldType::Fillet {
                    let extra: Vec<Seam> = s.iter().filter(|q| q.thick > 0.0).map(|q| Seam { st: q.st.iter().map(|x| Station { p: x.p - x.no * q.thick, nc: x.nc, no: -x.no }).collect(), ..q.clone() }).collect();
                    s.extend(extra);
                }
                s
            }
        };
        out.extend(s);
    }
    if out.is_empty() {
        return Err("keine Referenzen".into());
    }
    Ok(out)
}

// ---------------------------------------------------------------- welded pieces along a path

/// The welded stretches (arc-length intervals) of a path of length `l`.
pub fn pieces(w: &Weld, l: f64, closed: bool) -> Vec<(f64, f64)> {
    let l = if w.length > 0.0 && !closed { w.length.min(l) } else { l };
    match w.intermittent {
        Some((seg, pitch)) if seg > 0.0 && pitch > seg && w.ty != WeldType::Spot && w.ty != WeldType::Plug => {
            let n = intermittent_count(l, seg, pitch);
            (0..n).map(|k| (k as f64 * pitch, (k as f64 * pitch + seg).min(l))).collect()
        }
        _ => vec![(0.0, l)],
    }
}

/// Number of segments of an intermittent seam: as many as fit, the first at the start.
pub fn intermittent_count(l: f64, seg: f64, pitch: f64) -> usize {
    if l < seg {
        return if l > 0.0 { 1 } else { 0 };
    }
    ((l - seg) / pitch + 1e-9).floor() as usize + 1
}

/// Centres (arc lengths) of spot or plug welds on a path of length `l`, centred on it.
pub fn spot_positions(l: f64, pitch: f64) -> Vec<f64> {
    let p = pitch.max(1.0);
    let n = ((l / p + 1e-9).floor() as usize).max(1);
    let start = (l - (n - 1) as f64 * p) / 2.0;
    (0..n).map(|k| start + k as f64 * p).collect()
}

// ---------------------------------------------------------------- cross-sections

/// Legs of a fillet at station `s`: (u along the partner's face, v along the free face).
fn fillet_legs(s: &Station, t: V3) -> (V3, V3) {
    let mut u = safe_norm(s.nc.cross(t), s.no);
    if u.dot(s.no) < 0.0 {
        u = -u;
    }
    let mut v = safe_norm(s.no.cross(t), -s.nc);
    if v.dot(-s.nc) < 0.0 {
        v = -v;
    }
    (u, v)
}

/// The cross-section frame of a butt weld: x from the welded part into the partner, y out of
/// the free face.
fn groove_frame(s: &Station, t: V3) -> (V3, V3) {
    let x = safe_norm(s.nc - t * s.nc.dot(t), s.nc);
    let y = safe_norm(s.no - x * s.no.dot(x) - t * s.no.dot(t), s.no);
    (x, y)
}

/// Fillet cross-section area for the weld at opening angle `theta`.
pub fn fillet_area(w: &Weld, theta: f64) -> f64 {
    let a = w.throat(theta);
    let z = a / (theta / 2.0).cos();
    0.5 * z * z * theta.sin()
}

/// Butt weld groove (x, y) in the cross-section frame, counter-clockwise, plate thickness `s`;
/// `ext` widens it beyond the plate (for the cutting tool), `cap` adds the weld reinforcement.
pub fn groove_profile(w: &Weld, s: f64, ext: f64, cap: bool) -> Vec<V2> {
    let b = w.gap.max(0.0) / 2.0;
    let c = match w.groove {
        Groove::Y => w.root.clamp(0.0, s),
        _ => 0.0,
    };
    let root = -s + c;
    let bot = -s - ext;
    let top = if cap { 0.0 } else { ext };
    let mut p = vec![];
    match w.groove {
        Groove::I => {
            if cap {
                let h = (0.25 * (2.0 * b).max(2.0)).clamp(0.5, 2.0);
                p.extend([V2::new(-b, bot), V2::new(b, bot), V2::new(b, 0.0), V2::new(b * 0.5, h), V2::new(-b * 0.5, h), V2::new(-b, 0.0)]);
            } else {
                p.extend([V2::new(-b, bot), V2::new(b, bot), V2::new(b, top), V2::new(-b, top)]);
            }
        }
        Groove::V | Groove::Y => {
            let tn = (w.angle.clamp(10.0, 120.0).to_radians() / 2.0).tan();
            let wt = b + (s - c + top) * tn;
            if !cap && c <= 0.0 {
                // the cutting tool: flanks run on below the root, so no corner of the tool lies
                // on the plate's bottom face (coplanar corners upset the boolean)
                let xb = (b - ext * tn).max(0.0);
                p.extend([V2::new(-xb, bot), V2::new(xb, bot), V2::new(wt, top), V2::new(-wt, top)]);
                return dedupe2(p);
            }
            p.extend([V2::new(-b, bot), V2::new(b, bot), V2::new(b, root), V2::new(wt, top)]);
            if cap {
                let h = (0.12 * wt * 2.0).clamp(0.5, 3.0);
                p.extend([V2::new(wt * 0.55, h), V2::new(-wt * 0.55, h)]);
            }
            p.extend([V2::new(-wt, top), V2::new(-b, root)]);
        }
        Groove::HV => {
            // the bevel is on the welded part (x < 0), the partner stays square
            let tn = w.angle.clamp(10.0, 70.0).to_radians().tan();
            let wt = b + (s - c + top) * tn;
            if !cap {
                // the tool: square side just inside the gap (or past the part's end without one)
                let right = if b > 0.0 { b } else { ext };
                if c <= 0.0 {
                    let xl = (-b + ext * tn).min(right);
                    p.extend([V2::new(xl, bot), V2::new(right, bot), V2::new(right, top), V2::new(-wt, top)]);
                } else {
                    p.extend([V2::new(-b, bot), V2::new(right, bot), V2::new(right, top), V2::new(-wt, top), V2::new(-b, root)]);
                }
                return dedupe2(p);
            }
            p.extend([V2::new(-b, bot), V2::new(b, bot), V2::new(b, top)]);
            if cap {
                let wd = wt + b;
                let h = (0.12 * wd).clamp(0.5, 3.0);
                p.extend([V2::new(b - wd * 0.2, h), V2::new(-wt + wd * 0.2, h)]);
            }
            p.extend([V2::new(-wt, top), V2::new(-b, root)]);
        }
    }
    dedupe2(p)
}

/// Drops repeated corners of a closed polygon.
fn dedupe2(p: Vec<V2>) -> Vec<V2> {
    let mut out: Vec<V2> = vec![];
    for q in p {
        if out.last().is_none_or(|l| (*l - q).length() > 1e-9) {
            out.push(q);
        }
    }
    while out.len() > 1 && (out[0] - out[out.len() - 1]).length() <= 1e-9 {
        out.pop();
    }
    out
}

pub fn polygon_area(p: &[V2]) -> f64 {
    let n = p.len();
    (0..n).map(|i| p[i].perp_dot(p[(i + 1) % n])).sum::<f64>() / 2.0
}

// ---------------------------------------------------------------- solids

/// Sweeps a convex section (same vertex count at every station) into a closed solid.
fn sweep(sections: &[Vec<V3>], closed: bool, tag: u32) -> Vec<CPolygon> {
    let mut out = vec![];
    let n = sections.len();
    if n < 2 {
        return out;
    }
    let m = sections[0].len();
    let cs: Vec<V3> = sections.iter().map(|s| s.iter().copied().sum::<V3>() / s.len() as f64).collect();
    // every facet is turned to face away from the solid's axis (sections are convex)
    let mut put = |tri: [V3; 3], out_dir: V3| {
        let Some(mut p) = CPolygon::flat(&tri, tag) else { return };
        if p.plane.n.dot(out_dir) < 0.0 {
            p.flip();
        }
        out.push(p);
    };
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let j = (i + 1) % n;
        let (a, b) = (&sections[i], &sections[j]);
        let c = (cs[i] + cs[j]) / 2.0;
        for k in 0..m {
            let k2 = (k + 1) % m;
            for tri in [[a[k], b[k], b[k2]], [a[k], b[k2], a[k2]]] {
                let g = (tri[0] + tri[1] + tri[2]) / 3.0;
                put(tri, g - c);
            }
        }
    }
    if !closed {
        let (first, last) = (&sections[0], &sections[n - 1]);
        let (d0, d1) = (cs[0] - cs[1], cs[n - 1] - cs[n - 2]);
        for k in 1..m - 1 {
            put([first[0], first[k], first[k + 1]], d0);
            put([last[0], last[k], last[k + 1]], d1);
        }
    }
    out
}

/// Station sections along `st` for a profile function (station, tangent) → world points.
fn sections(st: &[Station], closed: bool, f: impl Fn(&Station, V3) -> Vec<V3>) -> Vec<Vec<V3>> {
    (0..st.len()).map(|i| f(&st[i], Seam::tangent(st, i, closed))).collect()
}

/// A cylinder from `a` to `b` with radius `r`.
pub fn cylinder(a: V3, b: V3, r: f64, tag: u32) -> Vec<CPolygon> {
    let ax = safe_norm(b - a, V3::Y);
    let fr = Frame::plane_through(a, ax);
    let n = 28;
    let ring = |c: V3| (0..n).map(|k| {
        let t = k as f64 / n as f64 * std::f64::consts::TAU;
        c + (fr.x * t.cos() + fr.y * t.sin()) * r
    }).collect::<Vec<_>>();
    sweep(&[ring(a), ring(b)], false, tag)
}

/// The fillet bead along a stretch of a path.
fn fillet_solid(w: &Weld, st: &[Station], closed: bool) -> Vec<CPolygon> {
    let secs = sections(st, closed, |s, t| {
        let (u, v) = fillet_legs(s, t);
        let theta = u.dot(v).clamp(-0.99, 0.99).acos();
        let z = w.throat(theta) / (theta / 2.0).cos();
        vec![s.p, s.p + u * z, s.p + v * z]
    });
    sweep(&secs, closed, BEAD_TAG)
}

fn plate(w: &Weld, seam: &Seam) -> f64 {
    if w.size > 0.0 {
        w.size
    } else if seam.thick > 0.0 {
        seam.thick
    } else {
        10.0
    }
}

fn groove_solid(w: &Weld, seam: &Seam, st: &[Station], closed: bool, ext: f64, cap: bool) -> Vec<CPolygon> {
    let prof = groove_profile(w, plate(w, seam), ext, cap);
    let prof = if polygon_area(&prof) < 0.0 { prof.into_iter().rev().collect() } else { prof };
    let secs = sections(st, closed, |s, t| {
        let (x, y) = groove_frame(s, t);
        prof.iter().map(|q| s.p + x * q.x + y * q.y).collect()
    });
    sweep(&secs, closed, if cap { BEAD_TAG } else { PREP_TAG })
}

/// Extends an open path by `e` at both ends along its end tangents.
fn extended(st: &[Station], e: f64) -> Vec<Station> {
    let mut v = st.to_vec();
    if v.len() >= 2 {
        let t0 = Seam::tangent(st, 0, false);
        let t1 = Seam::tangent(st, st.len() - 1, false);
        v[0].p -= t0 * e;
        let l = v.len() - 1;
        v[l].p += t1 * e;
    }
    v
}

/// Axis of the spot or plug at arc length `s`: (point on the contact plane, direction into
/// the welded part).
fn spot_axis(w: &Weld, seam: &Seam, s: f64, from_edge: bool) -> (V3, V3) {
    let q = seam.at(s);
    let t = {
        let a = seam.at((s - 0.5).max(0.0)).p;
        let b = seam.at((s + 0.5).min(seam.length())).p;
        safe_norm(b - a, V3::X)
    };
    // on an edge the spot sits one diameter in from the edge, under the welded part
    let inward = if from_edge {
        let (u, _) = fillet_legs(&q, t);
        -u * w.size.max(1.0)
    } else {
        V3::ZERO
    };
    (q.p + inward, -q.nc)
}

/// Geometry of a seam: (bead solids, tools to cut from each component).
pub struct WeldGeom {
    pub beads: Vec<Vec<CPolygon>>,
    pub cuts: Vec<(u64, Vec<CPolygon>)>,
    /// number of elements (segments, spots, plugs)
    pub count: usize,
    /// welded length (fillet/groove), mm
    pub length: f64,
    /// weld metal volume, mm³ (exact cross-section area × welded length)
    pub volume: f64,
    pub seams: Vec<Seam>,
}

pub fn geometry(w: &Weld, ctx: &Ctx) -> Result<WeldGeom, String> {
    let seams = seams(w, ctx)?;
    let mut g = WeldGeom { beads: vec![], cuts: vec![], count: 0, length: 0.0, volume: 0.0, seams: vec![] };
    for seam in &seams {
        let l = seam.length();
        let from_edge = seam.thick > 0.0 || w.refs.iter().any(|r| matches!(r, WeldRef::Edge { .. }));
        match w.ty {
            WeldType::Fillet => {
                for (s0, s1) in pieces(w, l, seam.closed) {
                    let full = seam.closed && s0 <= 0.0 && s1 >= l;
                    let st = if full { seam.st.clone() } else { seam.sub(s0, s1) };
                    let (u, v) = fillet_legs(&st[0], Seam::tangent(&st, 0, full));
                    let theta = u.dot(v).clamp(-0.99, 0.99).acos();
                    g.volume += fillet_area(w, theta) * (s1 - s0);
                    g.length += s1 - s0;
                    g.count += 1;
                    g.beads.push(fillet_solid(w, &st, full));
                }
            }
            WeldType::Groove => {
                let s = plate(w, seam);
                let area = polygon_area(&groove_profile(w, s, 0.0, true)).abs();
                for (s0, s1) in pieces(w, l, seam.closed) {
                    let full = seam.closed && s0 <= 0.0 && s1 >= l;
                    let st = if full { seam.st.clone() } else { seam.sub(s0, s1) };
                    g.volume += area * (s1 - s0);
                    g.length += s1 - s0;
                    g.count += 1;
                    g.beads.push(groove_solid(w, seam, &st, full, 0.0, true));
                }
                if w.prepare && (w.groove != Groove::I || w.gap > 0.0) {
                    let st = if seam.closed { seam.st.clone() } else { extended(&seam.st, 1.0) };
                    let tool = groove_solid(w, seam, &st, seam.closed, 1.0, false);
                    g.cuts.push((seam.comp, tool.clone()));
                    if let Some(p) = seam.partner {
                        if w.groove != Groove::HV || w.gap > 0.0 {
                            g.cuts.push((p, tool));
                        }
                    }
                }
            }
            WeldType::Spot | WeldType::Plug => {
                let r = w.size.max(0.5) / 2.0;
                let ta = if seam.thick_c > 0.0 { seam.thick_c } else { 3.0 };
                let tp = if seam.thick_p > 0.0 { seam.thick_p } else { ta };
                for s in spot_positions(l, w.pitch) {
                    let (o, up) = spot_axis(w, seam, s, from_edge && seam.thick > 0.0);
                    g.count += 1;
                    if w.ty == WeldType::Spot {
                        // the nugget through both sheets, showing as a flat dimple on the outside
                        g.beads.push(cylinder(o - up * (0.4 * tp), o + up * (ta + 0.15), r, BEAD_TAG));
                        g.volume += 0.0;
                    } else {
                        g.beads.push(cylinder(o, o + up * (ta + 0.6), r, BEAD_TAG));
                        g.volume += std::f64::consts::PI * r * r * ta;
                        if w.prepare {
                            g.cuts.push((seam.comp, cylinder(o - up * 0.01, o + up * (ta + 1.0), r, PREP_TAG)));
                        }
                    }
                }
            }
        }
    }
    g.seams = seams;
    Ok(g)
}

// ---------------------------------------------------------------- assembly integration

/// Parts of the components with edge preparations, cut (for `assembly::regen_with`).
pub fn prepared_parts(set: &WeldSet, ctx: &Ctx) -> HashMap<u64, Arc<RegenResult>> {
    let mut tools: HashMap<u64, Vec<CPolygon>> = HashMap::new();
    for w in set.welds.iter().filter(|w| w.prepare && !w.suppressed && matches!(w.ty, WeldType::Groove | WeldType::Plug)) {
        let Ok(g) = geometry(w, ctx) else { continue };
        for (c, t) in g.cuts {
            tools.entry(c).or_default().extend(t);
        }
    }
    let mut out = HashMap::new();
    for (cid, tool) in tools {
        let Some((_, part, pl)) = ctx.comp(cid) else { continue };
        let x = pl.inverse().xform();
        let local: Vec<CPolygon> = tool.iter().map(|p| p.transformed(&x)).collect();
        let polys = csg::subtract(&part.polys, &local);
        if polys.is_empty() {
            continue;
        }
        let mut r = part.clone();
        r.topo = Arc::new(Topology::new(&polys));
        r.polys = polys;
        out.insert(cid, Arc::new(r));
    }
    out
}

/// Regenerates the assembly with its edge preparations cut and the weld beads added as extra
/// bodies after the components.
pub fn regen(asm: &AssemblyData, cache: &mut super::assembly::PartCache, opts: &super::assembly::RegenOpts) -> super::assembly::AsmResult {
    let set = &asm.welds;
    if set.is_empty() {
        return super::assembly::regen(asm, cache, opts);
    }
    let mut res = super::assembly::regen_with(asm, cache, opts, &|comps, parts, placed| prepared_parts(set, &Ctx { comps, parts, placed }));
    if opts.explode == 0.0 {
        add_beads(asm, &mut res);
    }
    res
}

/// Appends the weld beads to the merged display as one body per seam.
pub fn add_beads(asm: &AssemblyData, res: &mut super::assembly::AsmResult) {
    let mut bodies = vec![];
    let mut errs = vec![];
    {
        let ctx = Ctx::of(asm, res);
        for w in asm.welds.welds.iter().filter(|w| !w.suppressed) {
            match geometry(w, &ctx) {
                Ok(g) => bodies.push(g.beads.into_iter().flatten().collect::<Vec<_>>()),
                Err(e) => errs.push(format!("{}: {}", w.name, e)),
            }
        }
    }
    res.messages.extend(errs);
    let Some(topo) = Arc::get_mut(&mut res.display.topo) else { return };
    for polys in bodies {
        if polys.is_empty() {
            continue;
        }
        res.body_colors.push(BEAD_COLOR);
        let body = (res.body_colors.len() as u32) << BODY_SHIFT;
        let polys: Vec<CPolygon> = polys
            .into_iter()
            .map(|mut p| {
                p.tag = body | (p.tag & ((1 << BODY_SHIFT) - 1));
                p
            })
            .collect();
        let src = Topology::new(&polys);
        append_topology(topo, &src);
        res.display.polys.extend(polys);
    }
    topo.ray_accel = Default::default();
}

fn append_topology(dst: &mut Topology, src: &Topology) {
    let (vb, pb, fb) = (dst.positions.len(), dst.polys.len(), dst.faces.len());
    for &p in &src.positions {
        dst.positions.push(p);
        dst.bbox.add(p);
    }
    dst.polys.extend(src.polys.iter().map(|p| p.iter().map(|v| vb + v).collect()));
    dst.vnormals.extend(src.vnormals.iter().cloned());
    dst.planes.extend(src.planes.iter().cloned());
    dst.tags.extend(src.tags.iter().copied());
    dst.poly_face.extend(src.poly_face.iter().map(|i| fb + i));
    dst.faces.extend(src.faces.iter().map(|f| {
        let mut f = f.clone();
        f.polys = f.polys.iter().map(|i| pb + i).collect();
        f
    }));
    dst.draw_edges.extend(src.draw_edges.iter().map(|(a, b)| (a + vb, b + vb)));
    dst.chains.extend(src.chains.iter().map(|c| {
        let mut c = c.clone();
        c.face_a += fb;
        c.face_b += fb;
        c
    }));
}

// ---------------------------------------------------------------- ISO 2553 symbol

/// Elementary symbol of ISO 2553.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Fillet,
    I,
    V,
    Y,
    HV,
    Spot,
    Plug,
}

impl Glyph {
    pub fn of(w: &Weld) -> Glyph {
        match w.ty {
            WeldType::Fillet => Glyph::Fillet,
            WeldType::Spot => Glyph::Spot,
            WeldType::Plug => Glyph::Plug,
            WeldType::Groove => match w.groove {
                Groove::I => Glyph::I,
                Groove::V => Glyph::V,
                Groove::Y => Glyph::Y,
                Groove::HV => Glyph::HV,
            },
        }
    }
    /// The symbol as a character, for tables and texts.
    pub fn text(self) -> &'static str {
        match self {
            Glyph::Fillet => "◺",
            Glyph::I => "‖",
            Glyph::V => "V",
            Glyph::Y => "Y",
            Glyph::HV => "⊬",
            Glyph::Spot => "○",
            Glyph::Plug => "⊓",
        }
    }
}

/// A weld symbol: size left of the elementary symbol, length (or n × l (e)) right of it.
#[derive(Clone, Debug, PartialEq)]
pub struct IsoSymbol {
    pub glyph: Glyph,
    pub size: String,
    pub length: String,
    pub both_sides: bool,
    pub all_around: bool,
    pub field: bool,
    pub process: Option<u16>,
}

fn mm(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    if (r - r.round()).abs() < 1e-9 {
        format!("{}", r.round() as i64)
    } else {
        format!("{:.1}", r).replace('.', ",")
    }
}

impl IsoSymbol {
    /// The symbol of a seam whose path is `edge_len` long (all of its paths together).
    pub fn of(w: &Weld, edge_len: f64, count: usize) -> IsoSymbol {
        let glyph = Glyph::of(w);
        let size = match w.ty {
            WeldType::Fillet => format!("{}{}", if w.leg { "z" } else { "a" }, mm(w.size)),
            WeldType::Groove => {
                if w.size > 0.0 {
                    format!("s{}", mm(w.size))
                } else {
                    String::new()
                }
            }
            WeldType::Spot | WeldType::Plug => format!("d{}", mm(w.size)),
        };
        let length = match (w.ty, w.intermittent) {
            (WeldType::Spot | WeldType::Plug, _) => format!("{} ({})", count, mm(w.pitch)),
            (_, Some((l, p))) if l > 0.0 && p > l => format!("{}×{} ({})", count, mm(l), mm(p - l)),
            _ => {
                let l = if w.length > 0.0 { w.length.min(edge_len) } else { edge_len };
                if l > 0.0 {
                    mm(l)
                } else {
                    String::new()
                }
            }
        };
        IsoSymbol {
            glyph,
            size,
            length,
            both_sides: w.both_sides && w.ty == WeldType::Fillet,
            all_around: w.all_around,
            field: w.field,
            process: (w.process != 0).then_some(w.process),
        }
    }

    /// One-line text form, e.g. `a5 ◺ 3×50 (30) < 135` (`◯` = ringsum, `⚑` = Baustellennaht).
    pub fn text(&self) -> String {
        let mut s = String::new();
        if self.all_around {
            s.push_str("◯ ");
        }
        if self.field {
            s.push_str("⚑ ");
        }
        if !self.size.is_empty() {
            s.push_str(&self.size);
            s.push(' ');
        }
        s.push_str(self.glyph.text());
        if self.both_sides {
            s.push_str(self.glyph.text());
        }
        if !self.length.is_empty() {
            s.push(' ');
            s.push_str(&self.length);
        }
        if let Some(p) = self.process {
            s.push_str(&format!(" < {}", p));
        }
        s
    }

    /// The symbol as line work around the junction of arrow and reference line at (0, 0),
    /// y up, text height `h`. `right` = the reference line runs to the right.
    pub fn prims(&self, h: f64, right: bool) -> Vec<SymPrim> {
        let sx = if right { 1.0 } else { -1.0 };
        let mut out = vec![];
        let gw = h * 1.4;
        let sw = text_w(&self.size, h);
        let lw = text_w(&self.length, h);
        let len = h * 1.5 + sw + gw + lw + h * 2.5;
        let x = |v: f64| v * sx;
        // reference line, and the dashed identification line under it (arrow side symbol)
        out.push(SymPrim::Line(vec![V2::ZERO, V2::new(x(len), 0.0)], false));
        if !self.both_sides && !matches!(self.glyph, Glyph::Spot) {
            out.push(SymPrim::Line(vec![V2::new(x(h * 0.6), -h * 0.45), V2::new(x(len), -h * 0.45)], true));
        }
        // elementary symbol centred at gx
        let gx = h * 1.2 + sw + gw / 2.0;
        let g = |p: V2, flip: f64| V2::new(x(gx) + p.x * sx, p.y * flip);
        let sides: &[f64] = if self.both_sides { &[1.0, -1.0] } else { &[1.0] };
        for &f in sides {
            let s = h * 1.1;
            let lines: Vec<Vec<V2>> = match self.glyph {
                Glyph::Fillet => vec![vec![V2::new(-s / 2.0, 0.0), V2::new(-s / 2.0, s), V2::new(s / 2.0, 0.0)]],
                Glyph::I => vec![vec![V2::new(-s * 0.2, 0.0), V2::new(-s * 0.2, s)], vec![V2::new(s * 0.2, 0.0), V2::new(s * 0.2, s)]],
                Glyph::V => vec![vec![V2::new(-s * 0.5, s), V2::new(0.0, 0.0), V2::new(s * 0.5, s)]],
                Glyph::Y => vec![vec![V2::new(-s * 0.5, s), V2::new(0.0, s * 0.45), V2::new(s * 0.5, s)], vec![V2::new(0.0, s * 0.45), V2::new(0.0, 0.0)]],
                Glyph::HV => vec![vec![V2::new(-s * 0.3, s), V2::new(-s * 0.3, 0.0), V2::new(s * 0.4, s)]],
                Glyph::Plug => vec![vec![V2::new(-s * 0.55, 0.0), V2::new(-s * 0.55, s * 0.6), V2::new(s * 0.55, s * 0.6), V2::new(s * 0.55, 0.0)]],
                Glyph::Spot => vec![],
            };
            for l in lines {
                out.push(SymPrim::Line(l.into_iter().map(|p| g(p, f)).collect(), false));
            }
        }
        if self.glyph == Glyph::Spot {
            out.push(SymPrim::Circle(V2::new(x(gx), 0.0), h * 0.55, false));
        }
        let ty = if self.glyph == Glyph::Spot { h * 0.75 } else { h * 0.55 };
        let lift = if self.glyph == Glyph::Spot { h * 0.35 } else { 0.0 };
        for &f in sides {
            if !self.size.is_empty() {
                out.push(SymPrim::Text(V2::new(x(gx - gw / 2.0 - h * 0.2), (ty + lift) * f), self.size.clone(), if right { 1 } else { -1 }));
            }
            if !self.length.is_empty() {
                out.push(SymPrim::Text(V2::new(x(gx + gw / 2.0 + h * 0.2), (ty + lift) * f), self.length.clone(), if right { -1 } else { 1 }));
            }
        }
        if self.all_around {
            out.push(SymPrim::Circle(V2::ZERO, h * 0.45, false));
        }
        if self.field {
            // flag on a pole at the junction, pointing along the reference line
            let top = V2::new(0.0, h * 1.9);
            out.push(SymPrim::Line(vec![V2::ZERO, top], false));
            out.push(SymPrim::Fill(vec![top, V2::new(x(h * 1.0), h * 1.6), V2::new(0.0, h * 1.3)]));
        }
        if let Some(p) = self.process {
            let e = V2::new(x(len), 0.0);
            out.push(SymPrim::Line(vec![V2::new(x(len + h * 0.6), h * 0.6), e, V2::new(x(len + h * 0.6), -h * 0.6)], false));
            out.push(SymPrim::Text(V2::new(x(len + h * 0.9), 0.0), p.to_string(), if right { -1 } else { 1 }));
        }
        out
    }
}

/// Approximate width of a text of cap height `h` (proportional font).
pub fn text_w(s: &str, h: f64) -> f64 {
    s.chars().count() as f64 * h * 0.62
}

/// Line work of a weld symbol in symbol coordinates (y up).
#[derive(Clone, Debug, PartialEq)]
pub enum SymPrim {
    /// polyline, dashed
    Line(Vec<V2>, bool),
    /// centre, radius, filled
    Circle(V2, f64, bool),
    Fill(Vec<V2>),
    /// left end (halign −1), centre (0) or right end (1) at the point, vertically centred
    Text(V2, String, i8),
}

// ---------------------------------------------------------------- weld table

#[derive(Clone, Debug, PartialEq)]
pub struct WeldRow {
    pub id: u64,
    pub name: String,
    pub kind: String,
    pub symbol: String,
    pub size: String,
    pub process: u16,
    /// welded length, mm (spot/plug: 0)
    pub length: f64,
    /// segments, spots or plugs
    pub count: usize,
    /// weld metal, mm³
    pub volume: f64,
    /// filler metal, kg
    pub mass: f64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeldTable {
    pub rows: Vec<WeldRow>,
    pub length: f64,
    pub volume: f64,
    pub mass: f64,
    pub count: usize,
}

/// One row per seam; seams that cannot be resolved are listed with their error and zeros.
pub fn table(set: &WeldSet, ctx: &Ctx) -> WeldTable {
    let rho = set.density();
    let mut t = WeldTable::default();
    for w in set.welds.iter().filter(|w| !w.suppressed) {
        let kind = match w.ty {
            WeldType::Groove => format!("{} ({})", w.ty.name(), w.groove.name()),
            t => t.name().to_string(),
        };
        let row = match geometry(w, ctx) {
            Ok(g) => {
                let edge: f64 = g.seams.iter().map(|s| s.length()).sum();
                let sym = IsoSymbol::of(w, edge, g.count);
                let is_spot = matches!(w.ty, WeldType::Spot | WeldType::Plug);
                WeldRow {
                    id: w.id,
                    name: w.name.clone(),
                    kind,
                    symbol: sym.text(),
                    size: sym.size.clone(),
                    process: w.process,
                    length: if is_spot { 0.0 } else { g.length },
                    count: g.count,
                    volume: g.volume,
                    mass: g.volume * rho,
                    error: None,
                }
            }
            Err(e) => WeldRow { id: w.id, name: w.name.clone(), kind, symbol: String::new(), size: String::new(), process: w.process, length: 0.0, count: 0, volume: 0.0, mass: 0.0, error: Some(e) },
        };
        t.length += row.length;
        t.volume += row.volume;
        t.mass += row.mass;
        t.count += row.count;
        t.rows.push(row);
    }
    t
}

pub fn table_csv(asm_name: &str, set: &WeldSet, t: &WeldTable) -> String {
    let mut s = format!("Baugruppe;{}\nZusatzwerkstoff;{}\nNr.;Naht;Art;Symbol (ISO 2553);Prozess (ISO 4063);Länge (mm);Anzahl;Volumen (mm3);Zusatzwerkstoff (kg)\n", asm_name, FILLERS[set.filler.min(FILLERS.len() - 1)].0);
    for (i, r) in t.rows.iter().enumerate() {
        s.push_str(&format!("{};{};{};{};{};{:.1};{};{:.1};{:.4}\n", i + 1, r.name, r.kind, r.symbol, r.process, r.length, r.count, r.volume, r.mass));
    }
    s.push_str(&format!(";Summe;;;;{:.1};{};{:.1};{:.4}\n", t.length, t.count, t.volume, t.mass));
    s
}
