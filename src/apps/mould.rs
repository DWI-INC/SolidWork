//! Formenbau: the mould design workflow on a reference part. The part is scaled by the
//! shrinkage allowance (the same factor on all axes or one per axis), a workpiece block is put
//! around it, the faces are classified by their draft against the pull direction (with
//! undercuts found by casting rays along the opening direction), the parting line is taken
//! from the silhouette in the pull direction and the parting surface is the plane through it.
//! The workpiece minus the part (and minus sprue, runner and gate) is then split with the
//! BSP CSG of the kernel into the cavity half (nozzle side, +pull) and the core half
//! (ejector side, −pull); cooling bores go through each half. Everything here is free of UI
//! code, so tests and the MCP server can use it too.

use super::mold::{self, DraftClass};
use crate::kernel::csg::{self, CPolygon, CVertex};
use crate::kernel::math::*;
use crate::kernel::topology::Topology;
use std::collections::HashMap;

/// The pull directions offered in the dialog.
pub const PULL_DIRS: [(&str, [f64; 3]); 6] =
    [("+Y", [0.0, 1.0, 0.0]), ("−Y", [0.0, -1.0, 0.0]), ("+Z", [0.0, 0.0, 1.0]), ("−Z", [0.0, 0.0, -1.0]), ("+X", [1.0, 0.0, 0.0]), ("−X", [-1.0, 0.0, 0.0])];

pub fn pull_dir(i: usize) -> V3 {
    let d = PULL_DIRS[i.min(PULL_DIRS.len() - 1)].1;
    V3::new(d[0], d[1], d[2])
}

// ------------------------------------------------------------------ shrinkage

/// Shrinkage allowance in percent: the mould is that much larger than the moulded part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shrink {
    /// one value per world axis (X, Y, Z) instead of `pct[0]` on all axes
    pub per_axis: bool,
    pub pct: [f64; 3],
}

impl Default for Shrink {
    fn default() -> Self {
        Shrink { per_axis: false, pct: [0.5; 3] }
    }
}

impl Shrink {
    pub fn iso(pct: f64) -> Shrink {
        Shrink { per_axis: false, pct: [pct; 3] }
    }
    pub fn axes(x: f64, y: f64, z: f64) -> Shrink {
        Shrink { per_axis: true, pct: [x, y, z] }
    }
    /// Scale factors along X, Y and Z (1 + S/100).
    pub fn factors(&self) -> [f64; 3] {
        let p = if self.per_axis { self.pct } else { [self.pct[0]; 3] };
        p.map(|s| 1.0 + s / 100.0)
    }
}

/// The solid scaled by `f` (per world axis) about `origin`.
pub fn shrink_polys(polys: &[CPolygon], f: [f64; 3], origin: V3) -> Vec<CPolygon> {
    let s = V3::new(f[0], f[1], f[2]);
    polys
        .iter()
        .filter_map(|p| {
            let v = p.v.iter().map(|q| CVertex { p: origin + (q.p - origin) * s, n: safe_norm(q.n / s, q.n) }).collect();
            CPolygon::new(v, p.tag)
        })
        .collect()
}

// ------------------------------------------------------------------ frame and simple solids

/// Right-handed frame with the pull direction as third axis; local coordinates are
/// (along e1, along e2, along d).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame3 {
    pub e1: V3,
    pub e2: V3,
    pub d: V3,
}

impl Frame3 {
    pub fn new(d: V3) -> Frame3 {
        let d = safe_norm(d, V3::Y);
        let (e1, e2) = mold::frame(d);
        Frame3 { e1, e2, d }
    }
    pub fn local(&self, p: V3) -> V3 {
        V3::new(p.dot(self.e1), p.dot(self.e2), p.dot(self.d))
    }
    pub fn world(&self, l: V3) -> V3 {
        self.e1 * l.x + self.e2 * l.y + self.d * l.z
    }
    /// Bounds of the solid in local coordinates.
    pub fn bounds(&self, polys: &[CPolygon]) -> (V3, V3) {
        let (mut lo, mut hi) = (V3::splat(f64::INFINITY), V3::splat(f64::NEG_INFINITY));
        for p in polys {
            for q in &p.v {
                let l = self.local(q.p);
                lo = lo.min(l);
                hi = hi.max(l);
            }
        }
        (lo, hi)
    }
}

/// A block between the local corners `lo` and `hi`.
pub fn local_box(f: &Frame3, lo: V3, hi: V3, tag: u32) -> Vec<CPolygon> {
    let p = |i: usize, j: usize, k: usize| f.world(V3::new(if i == 0 { lo.x } else { hi.x }, if j == 0 { lo.y } else { hi.y }, if k == 0 { lo.z } else { hi.z }));
    let quads = [
        [p(0, 0, 0), p(0, 1, 0), p(1, 1, 0), p(1, 0, 0)],
        [p(0, 0, 1), p(1, 0, 1), p(1, 1, 1), p(0, 1, 1)],
        [p(0, 0, 0), p(1, 0, 0), p(1, 0, 1), p(0, 0, 1)],
        [p(0, 1, 0), p(0, 1, 1), p(1, 1, 1), p(1, 1, 0)],
        [p(0, 0, 0), p(0, 0, 1), p(0, 1, 1), p(0, 1, 0)],
        [p(1, 0, 0), p(1, 1, 0), p(1, 1, 1), p(1, 0, 1)],
    ];
    csg::orient_outward(quads.iter().filter_map(|q| CPolygon::flat(q, tag)).collect())
}

/// A truncated cone (or cylinder) from `a` (radius `r0`) to `b` (radius `r1`), `seg` sides.
pub fn frustum(a: V3, b: V3, r0: f64, r1: f64, seg: usize, tag: u32) -> Vec<CPolygon> {
    let ax = safe_norm(b - a, V3::Z);
    let (u, v) = mold::frame(ax);
    let seg = seg.max(3);
    let ring = |c: V3, r: f64, i: usize| {
        let t = std::f64::consts::TAU * i as f64 / seg as f64;
        c + (u * t.cos() + v * t.sin()) * r
    };
    let mut out = vec![];
    for i in 0..seg {
        let q = [ring(a, r0, i), ring(a, r0, i + 1), ring(b, r1, i + 1), ring(b, r1, i)];
        out.extend(CPolygon::flat(&q, tag));
    }
    let ca: Vec<V3> = (0..seg).rev().map(|i| ring(a, r0, i)).collect();
    let cb: Vec<V3> = (0..seg).map(|i| ring(b, r1, i)).collect();
    out.extend(CPolygon::flat(&ca, tag));
    out.extend(CPolygon::flat(&cb, tag));
    csg::orient_outward(out)
}

// ------------------------------------------------------------------ draft analysis

/// Draft of a face with normal `n` against pull direction `d` in degrees: positive when the
/// face looks along +d (released by the cavity half), negative towards the core half.
pub fn draft_angle(n: V3, d: V3) -> f64 {
    n.dot(d).clamp(-1.0, 1.0).asin().to_degrees()
}

/// Class of a face by its draft alone (undercuts need the whole part, see `draft_analysis`).
pub fn classify(angle: f64, min_draft: f64) -> DraftClass {
    let a = angle.abs();
    if a < 0.06 {
        DraftClass::None
    } else if a < min_draft {
        DraftClass::Low
    } else if angle > 0.0 {
        DraftClass::Cavity
    } else {
        DraftClass::Core
    }
}

/// Colour of a draft angle: green towards the cavity, blue towards the core, yellow below the
/// required draft, orange at zero; the shade deepens with the angle.
pub fn draft_color(angle: f64, class: DraftClass, min_draft: f64) -> [f32; 3] {
    let c = class.color();
    let k = match class {
        DraftClass::Cavity | DraftClass::Core => {
            let t = ((angle.abs() - min_draft) / (45.0 - min_draft).max(1.0)).clamp(0.0, 1.0) as f32;
            1.15 - 0.4 * t
        }
        _ => 1.0,
    };
    [(c[0] * k).min(1.0), (c[1] * k).min(1.0), (c[2] * k).min(1.0)]
}

pub struct DraftResult {
    pub min_draft: f64,
    /// draft per topology polygon in degrees
    pub angle: Vec<f64>,
    pub class: Vec<DraftClass>,
    /// area per class (mm²) in `DraftClass::ALL` order
    pub area: [f64; 5],
    pub undercut_polys: Vec<usize>,
    /// topology faces that are mostly undercut
    pub undercut_faces: Vec<usize>,
    pub undercut_area: f64,
}

impl DraftResult {
    pub fn area_of(&self, c: DraftClass) -> f64 {
        self.area[DraftClass::ALL.iter().position(|x| *x == c).unwrap()]
    }
}

/// Draft of every polygon against `d` and the undercuts: a surface released by the half moving
/// along ±d is blocked when the part lies in front of it in that direction.
pub fn draft_analysis(topo: &Topology, d: V3, min_draft: f64) -> DraftResult {
    let d = safe_norm(d, V3::Y);
    let diag = topo.bbox.diagonal().max(1e-6);
    let n = topo.polys.len();
    let (mut angle, mut class) = (Vec::with_capacity(n), Vec::with_capacity(n));
    let mut area = [0.0; 5];
    let mut undercut_polys = vec![];
    let mut undercut_area = 0.0;
    let mut face_under = vec![0.0f64; topo.faces.len()];
    for pi in 0..n {
        let nrm = topo.planes[pi].n;
        let a = draft_angle(nrm, d);
        let mut c = classify(a, min_draft);
        if c != DraftClass::None {
            let dir = d * a.signum();
            let p = topo.poly_centroid(pi) + nrm * (diag * 1e-5);
            if topo.ray_first_hit(p, dir, diag * 1e-6).is_some() {
                c = DraftClass::Undercut;
            }
        }
        let ar = topo.poly_area(pi);
        area[DraftClass::ALL.iter().position(|x| *x == c).unwrap()] += ar;
        if c == DraftClass::Undercut {
            undercut_polys.push(pi);
            undercut_area += ar;
            if let Some(&f) = topo.poly_face.get(pi) {
                if f < face_under.len() {
                    face_under[f] += ar;
                }
            }
        }
        angle.push(a);
        class.push(c);
    }
    let undercut_faces = (0..topo.faces.len()).filter(|&f| face_under[f] > topo.faces[f].area * 0.3).collect();
    DraftResult { min_draft, angle, class, area, undercut_polys, undercut_faces, undercut_area }
}

// ------------------------------------------------------------------ parting line

pub struct PartingLine {
    /// level of the parting plane along the pull direction
    pub level: f64,
    /// the parting line: silhouette edges on the parting plane (or the section there)
    pub edges: Vec<(V3, V3)>,
    /// every silhouette edge in the pull direction
    pub silhouette: Vec<(V3, V3)>,
}

impl PartingLine {
    pub fn length(&self) -> f64 {
        self.edges.iter().map(|(a, b)| (*b - *a).length()).sum()
    }
}

fn side(n: V3, d: V3) -> i8 {
    let c = n.dot(d);
    if c > 1e-3 {
        1
    } else if c < -1e-3 {
        -1
    } else {
        0
    }
}

/// Silhouette of the part seen along `d`: edges between polygons that face different ways
/// (towards +d, towards −d or across it).
pub fn silhouette(topo: &Topology, d: V3) -> Vec<(V3, V3)> {
    let mut by_edge: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (pi, p) in topo.polys.iter().enumerate() {
        for k in 0..p.len() {
            let (a, b) = (p[k], p[(k + 1) % p.len()]);
            by_edge.entry((a.min(b), a.max(b))).or_default().push(pi);
        }
    }
    let mut out = vec![];
    let mut keys: Vec<_> = by_edge.keys().copied().collect();
    keys.sort_unstable();
    for k in keys {
        let ps = &by_edge[&k];
        if ps.len() < 2 {
            continue;
        }
        let s0 = side(topo.planes[ps[0]].n, d);
        if ps[1..].iter().any(|&q| side(topo.planes[q].n, d) != s0) {
            out.push((topo.positions[k.0], topo.positions[k.1]));
        }
    }
    out
}

/// Cut of the solid's surface by the plane d·x = w, as segments.
pub fn section_segments(topo: &Topology, d: V3, w: f64) -> Vec<(V3, V3)> {
    let mut out = vec![];
    for p in &topo.polys {
        let mut pts = vec![];
        for k in 0..p.len() {
            let (a, b) = (topo.positions[p[k]], topo.positions[p[(k + 1) % p.len()]]);
            let (da, db) = (d.dot(a) - w, d.dot(b) - w);
            if (da > 0.0) != (db > 0.0) {
                pts.push(a + (b - a) * (da / (da - db)));
            }
        }
        if pts.len() == 2 {
            out.push((pts[0], pts[1]));
        }
    }
    out
}

/// Level of the outer silhouette loop: the silhouette edges square to `d` are grouped by
/// level, and the group with the largest footprint across `d` wins (the lowest one on a tie,
/// so the part stays in the cavity and the core forms its inside).
fn silhouette_level(sil: &[(V3, V3)], d: V3, tol: f64) -> Option<f64> {
    let (e1, e2) = mold::frame(d);
    let mut levels: Vec<(f64, [f64; 4])> = vec![];
    let mut flat: Vec<&(V3, V3)> = sil.iter().filter(|(a, b)| (a.dot(d) - b.dot(d)).abs() < tol * 0.1).collect();
    flat.sort_by(|a, b| a.0.dot(d).total_cmp(&b.0.dot(d)));
    for (a, b) in flat {
        let w = a.dot(d);
        let k = match levels.iter().position(|l| (l.0 - w).abs() < tol) {
            Some(k) => k,
            None => {
                levels.push((w, [f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY]));
                levels.len() - 1
            }
        };
        let bb = &mut levels[k].1;
        for p in [a, b] {
            let (u, v) = (p.dot(e1), p.dot(e2));
            bb[0] = bb[0].min(u);
            bb[1] = bb[1].max(u);
            bb[2] = bb[2].min(v);
            bb[3] = bb[3].max(v);
        }
    }
    let area = |b: &[f64; 4]| (b[1] - b[0]).max(0.0) * (b[3] - b[2]).max(0.0);
    let best = levels.iter().map(|l| area(&l.1)).fold(0.0, f64::max);
    if best <= 0.0 {
        return None;
    }
    levels.iter().filter(|l| area(&l.1) >= best * 0.99).map(|l| l.0).min_by(|a, b| a.total_cmp(b))
}

/// Parting line and level: the outer silhouette loop square to the pull direction (else the
/// plane where the part's section is largest), the line being the silhouette edges on it.
pub fn parting_line(topo: &Topology, d: V3, level: Option<f64>) -> PartingLine {
    let d = safe_norm(d, V3::Y);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in &topo.positions {
        lo = lo.min(p.dot(d));
        hi = hi.max(p.dot(d));
    }
    if lo > hi {
        return PartingLine { level: 0.0, edges: vec![], silhouette: vec![] };
    }
    let sil = silhouette(topo, d);
    let tol = (hi - lo) * 0.02 + 1e-3;
    let level = level.or_else(|| silhouette_level(&sil, d, tol)).unwrap_or_else(|| mold::parting_level(topo, d, (lo, hi))).clamp(lo, hi);
    let mut edges: Vec<(V3, V3)> = sil.iter().filter(|(a, b)| (a.dot(d) - level).abs() < tol && (b.dot(d) - level).abs() < tol).copied().collect();
    if edges.is_empty() {
        let w = level.clamp(lo + (hi - lo) * 1e-4, hi - (hi - lo) * 1e-4);
        edges = section_segments(topo, d, w);
    }
    PartingLine { level, edges, silhouette: sil }
}

// ------------------------------------------------------------------ setup

/// Sprue (Angusskegel): a cone from the top of the cavity half down to the parting plane,
/// `offset` mm beside the part along −e1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprue {
    pub d_top: f64,
    pub d_bottom: f64,
    pub offset: f64,
}

/// Runner (Verteiler): a round channel in the parting plane from the sprue to the gate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Runner {
    pub dia: f64,
}

/// Gate (Anschnitt): a flat channel from the runner into the part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gate {
    pub width: f64,
    pub height: f64,
    pub length: f64,
}

/// Cooling bores (Kühlkanäle) along e2 through each half, `clearance` mm from the part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cooling {
    pub dia: f64,
    pub count: usize,
    pub clearance: f64,
}

impl Default for Sprue {
    fn default() -> Self {
        Sprue { d_top: 4.0, d_bottom: 7.0, offset: 22.0 }
    }
}
impl Default for Runner {
    fn default() -> Self {
        Runner { dia: 6.0 }
    }
}
impl Default for Gate {
    fn default() -> Self {
        Gate { width: 4.0, height: 1.5, length: 3.0 }
    }
}
impl Default for Cooling {
    fn default() -> Self {
        Cooling { dia: 8.0, count: 3, clearance: 8.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MouldSetup {
    pub dir: V3,
    pub shrink: Shrink,
    /// reference point of the shrinkage (the part's coordinate system)
    pub origin: V3,
    pub min_draft: f64,
    /// workpiece allowance on each side along e1, e2 and d
    pub margin: [f64; 3],
    /// parting level along d (None: from the silhouette)
    pub level: Option<f64>,
    pub sprue: Option<Sprue>,
    pub runner: Option<Runner>,
    pub gate: Option<Gate>,
    pub cooling: Option<Cooling>,
}

impl Default for MouldSetup {
    fn default() -> Self {
        MouldSetup {
            dir: V3::Y,
            shrink: Shrink::default(),
            origin: V3::ZERO,
            min_draft: 1.0,
            margin: [40.0, 25.0, 25.0],
            level: None,
            sprue: None,
            runner: None,
            gate: None,
            cooling: None,
        }
    }
}

impl MouldSetup {
    /// With sprue, runner, gate and cooling at their default sizes.
    pub fn with_feed(mut self) -> MouldSetup {
        self.sprue = Some(Sprue::default());
        self.runner = Some(Runner::default());
        self.gate = Some(Gate::default());
        self.cooling = Some(Cooling::default());
        self
    }
}

// ------------------------------------------------------------------ prepared model

/// The reference part with shrinkage, workpiece, draft and parting line (fast to compute).
pub struct MouldModel {
    pub frame: Frame3,
    /// the part scaled by the shrinkage
    pub part: Vec<CPolygon>,
    pub topo: Topology,
    pub part_lo: V3,
    pub part_hi: V3,
    pub wp_lo: V3,
    pub wp_hi: V3,
    pub workpiece: Vec<CPolygon>,
    pub draft: DraftResult,
    pub parting: PartingLine,
    /// sprue + runner + gate, and cooling bores of the cavity and the core half
    pub feed: Vec<Vec<CPolygon>>,
    pub cool_cavity: Vec<Vec<CPolygon>>,
    pub cool_core: Vec<Vec<CPolygon>>,
    /// position of the sprue on the parting plane (local) and of the gate's end at the part
    pub sprue_at: Option<V3>,
    pub gate_at: Option<V3>,
}

pub const TAG_WORKPIECE: u32 = 1;
pub const TAG_FEED: u32 = 2;
pub const TAG_COOLING: u32 = 3;
pub const TAG_SPLIT: u32 = 4;

pub fn prepare(part: &[CPolygon], s: &MouldSetup) -> Result<MouldModel, String> {
    if part.is_empty() {
        return Err("Das Referenzmodell hat keine Volumengeometrie.".into());
    }
    let frame = Frame3::new(s.dir);
    let shrunk = shrink_polys(part, s.shrink.factors(), s.origin);
    let topo = Topology::new(&shrunk);
    let (part_lo, part_hi) = frame.bounds(&shrunk);
    let m = V3::new(s.margin[0].max(0.5), s.margin[1].max(0.5), s.margin[2].max(0.5));
    let (wp_lo, wp_hi) = (part_lo - m, part_hi + m);
    let workpiece = local_box(&frame, wp_lo, wp_hi, TAG_WORKPIECE);
    let draft = draft_analysis(&topo, frame.d, s.min_draft);
    let parting = parting_line(&topo, frame.d, s.level);
    let level = parting.level;
    // ---- sprue, runner, gate
    let mut feed = vec![];
    let (mut sprue_at, mut gate_at) = (None, None);
    let any_feed = s.sprue.is_some() || s.runner.is_some() || s.gate.is_some();
    if any_feed {
        let off = s.sprue.map(|x| x.offset).unwrap_or(Sprue::default().offset);
        let vc = (part_lo.y + part_hi.y) * 0.5;
        let us = (part_lo.x - off).max(wp_lo.x + 2.0);
        let gh = s.gate.map(|g| g.height).unwrap_or(1.5);
        let wr = (level + gh * 0.5).clamp(part_lo.z + 0.05, (part_hi.z - 0.05).max(part_lo.z + 0.05));
        // the part's outline where the gate meets it
        let o = frame.world(V3::new(us, vc, wr));
        let ub = topo.ray_first_hit(o, frame.e1, 1e-6).map(|t| us + t).unwrap_or(part_lo.x);
        let glen = s.gate.map(|g| g.length).unwrap_or(0.0);
        let ug = ub - glen;
        sprue_at = Some(V3::new(us, vc, level));
        gate_at = Some(V3::new(ub, vc, level));
        if let Some(sp) = s.sprue {
            let a = frame.world(V3::new(us, vc, wp_hi.z + 1.0));
            let b = frame.world(V3::new(us, vc, level));
            feed.push(frustum(a, b, sp.d_top * 0.5, sp.d_bottom * 0.5, 16, TAG_FEED));
        }
        if let Some(r) = s.runner {
            if ug > us + 0.5 {
                let a = frame.world(V3::new(us, vc, level));
                let b = frame.world(V3::new(ug + 0.3, vc, level));
                feed.push(frustum(a, b, r.dia * 0.5, r.dia * 0.5, 12, TAG_FEED));
            }
        }
        if let Some(g) = s.gate {
            let lo = V3::new(ug, vc - g.width * 0.5, level - g.height * 0.5);
            let hi = V3::new(ub + 0.5, vc + g.width * 0.5, level + g.height * 0.5);
            feed.push(local_box(&frame, lo, hi, TAG_FEED));
        }
    }
    // ---- cooling
    let (mut cool_cavity, mut cool_core) = (vec![], vec![]);
    if let Some(c) = s.cooling {
        let n = c.count.max(1);
        let r = c.dia * 0.5;
        let span = part_hi.x - part_lo.x;
        let zc = part_hi.z + c.clearance + r;
        let zk = part_lo.z - c.clearance - r;
        for i in 0..n {
            let u = part_lo.x + span * (i as f64 + 0.5) / n as f64;
            for (z, out, ok) in [(zc, &mut cool_cavity, zc - r > level && zc + r < wp_hi.z - 1.0), (zk, &mut cool_core, zk + r < level && zk - r > wp_lo.z + 1.0)] {
                if ok {
                    let a = frame.world(V3::new(u, wp_lo.y - 1.0, z));
                    let b = frame.world(V3::new(u, wp_hi.y + 1.0, z));
                    out.push(frustum(a, b, r, r, 16, TAG_COOLING));
                }
            }
        }
    }
    Ok(MouldModel { frame, part: shrunk, topo, part_lo, part_hi, wp_lo, wp_hi, workpiece, draft, parting, feed, cool_cavity, cool_core, sprue_at, gate_at })
}

// ------------------------------------------------------------------ split

pub struct Split {
    pub cavity: Vec<CPolygon>,
    pub core: Vec<CPolygon>,
    pub vol_workpiece: f64,
    pub vol_part: f64,
    pub vol_feed: f64,
    pub vol_cavity: f64,
    pub vol_core: f64,
}

impl Split {
    /// How far the two halves miss workpiece − part − feed (mm³; 0 for a clean split).
    pub fn balance_error(&self) -> f64 {
        (self.vol_cavity + self.vol_core - (self.vol_workpiece - self.vol_part - self.vol_feed)).abs()
    }
}

/// Splits the workpiece minus part and feed system at the parting plane into cavity (+d) and
/// core (−d), and bores the cooling channels.
pub fn split(m: &MouldModel) -> Result<Split, String> {
    let level = m.parting.level;
    let mut mould = csg::subtract(&m.workpiece, &m.part);
    let vol_after_part = csg::signed_volume(&mould);
    for f in &m.feed {
        mould = csg::subtract(&mould, f);
    }
    let vol_mould = csg::signed_volume(&mould);
    let (lo, hi) = (m.wp_lo - V3::splat(1.0), m.wp_hi + V3::splat(1.0));
    let upper = local_box(&m.frame, V3::new(lo.x, lo.y, level), hi, TAG_SPLIT);
    let lower = local_box(&m.frame, lo, V3::new(hi.x, hi.y, level), TAG_SPLIT);
    let mut cavity = csg::intersect(&mould, &upper);
    let mut core = csg::intersect(&mould, &lower);
    if cavity.is_empty() && core.is_empty() {
        return Err("Die Form konnte nicht geteilt werden.".into());
    }
    for c in &m.cool_cavity {
        cavity = csg::subtract(&cavity, c);
    }
    for c in &m.cool_core {
        core = csg::subtract(&core, c);
    }
    let vol_workpiece = csg::signed_volume(&m.workpiece);
    let vol_part = csg::signed_volume(&m.part);
    Ok(Split {
        vol_cavity: csg::signed_volume(&cavity),
        vol_core: csg::signed_volume(&core),
        cavity,
        core,
        vol_workpiece,
        vol_part,
        vol_feed: (vol_after_part - vol_mould).max(0.0),
    })
}

/// Clamping force estimate (kN) for the projected area and a cavity pressure (bar).
pub fn clamp_force_kn(projected_mm2: f64, pressure_bar: f64) -> f64 {
    projected_mm2 * pressure_bar * 0.1 / 1000.0
}
