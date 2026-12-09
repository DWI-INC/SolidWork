//! Blech: sheet metal parts as regenerating features.
//!
//! A sheet metal part is kept as its flat pattern. Every wall is a region of the flat sheet and
//! every bend a strip of it (the bend zone, as wide as the bend allowance). The 3D part is the
//! flat sheet folded along its bends: a point of a wall is moved rigidly by the bends between it
//! and the primary wall, a point of a bend zone is rolled onto the bend cylinder. Because the flat
//! pattern is the master, unbending, rebending and the flat pattern itself are exact, and the
//! flat length always follows the K-factor:
//!
//! ```text
//! bend allowance  BA = angle · (R + K · t)        (angle in radians)
//! ```
//!
//! Flat coordinates are the primary wall's sketch plane (x, y); the sheet lies in 0 ≤ z ≤ t.
//! A positive bend angle folds towards +z (the side the thickness grows to).

use super::expr::Vars;
use super::features::{Dim, PlaneRef};
use crate::kernel::builders::TagAllocator;
use crate::kernel::csg::{self, CPolygon, CVertex};
use crate::kernel::math::*;
use crate::kernel::triangulate::triangulate;
use crate::sketch::sketch::Sketch;
use crate::slicer::poly::{self, Contour, Shapes};
use glam::DMat3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---------------------------------------------------------------------------------------------
// Feature definitions
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetDef {
    pub op: SheetOp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SheetOp {
    /// Primärwand: the first, flat wall with the sheet's thickness, bend radius and K-factor
    Wall(WallDef),
    /// Flansch: a wall bent up from a straight edge of an existing wall
    Flange(FlangeDef),
    /// Biegung: bends a flat wall along a line
    Bend(BendDef),
    /// Abwickeln: flattens the listed bends (numbers from 1; empty: all)
    Unbend(Vec<usize>),
    /// Zurückbiegen: folds the listed bends again (empty: all)
    Rebend(Vec<usize>),
    /// Stanzen: a cut-out through the sheet
    Punch(PunchDef),
    /// Prägen: a pressed form (Napf, Sicke)
    Form(FormDef),
    /// Abwicklung: shows the whole part flat
    FlatPattern,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LengthRef {
    /// flat leg after the bend (to the tangent of the bend)
    Tangent,
    /// to the intersection of the inner faces
    Inner,
    /// to the intersection of the outer faces
    Outer,
}

impl LengthRef {
    pub const ALL: [LengthRef; 3] = [LengthRef::Outer, LengthRef::Inner, LengthRef::Tangent];
    pub fn name(self) -> &'static str {
        match self {
            LengthRef::Tangent => "Bis Tangente",
            LengthRef::Inner => "Innenmaß",
            LengthRef::Outer => "Außenmaß",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReliefKind {
    None,
    Rect,
    Round,
}

impl ReliefKind {
    pub const ALL: [ReliefKind; 3] = [ReliefKind::None, ReliefKind::Rect, ReliefKind::Round];
    pub fn name(self) -> &'static str {
        match self {
            ReliefKind::None => "Ohne",
            ReliefKind::Rect => "Rechteckig",
            ReliefKind::Round => "Rund",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PunchShape {
    Rect,
    Round,
    Slot,
}

impl PunchShape {
    pub const ALL: [PunchShape; 3] = [PunchShape::Rect, PunchShape::Round, PunchShape::Slot];
    pub fn name(self) -> &'static str {
        match self {
            PunchShape::Rect => "Rechteck",
            PunchShape::Round => "Rund",
            PunchShape::Slot => "Langloch",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FormShape {
    /// round dimple (Napf)
    Dimple,
    /// long bead (Sicke)
    Bead,
}

impl FormShape {
    pub const ALL: [FormShape; 2] = [FormShape::Dimple, FormShape::Bead];
    pub fn name(self) -> &'static str {
        match self {
            FormShape::Dimple => "Napf",
            FormShape::Bead => "Sicke",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallDef {
    /// sketch plane of a rectangular wall
    pub plane: Option<PlaneRef>,
    /// a Skizze feature whose closed loops are the wall (instead of the rectangle)
    pub sketch_ref: Option<u64>,
    pub width: Dim,
    pub depth: Dim,
    pub thickness: Dim,
    pub radius: Dim,
    pub k_factor: Dim,
    /// material on the other side of the sketch plane
    pub flip: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlangeDef {
    /// wall number from 0 (shown from 1)
    pub wall: usize,
    /// edge of the wall's outline from 0 (shown from 1)
    pub edge: usize,
    pub length: Dim,
    pub angle: Dim,
    pub length_ref: LengthRef,
    /// bend radius of its own instead of the sheet's
    pub own_radius: bool,
    pub radius: Dim,
    /// the flange starts / ends this far inside the edge's ends
    pub inset1: Dim,
    pub inset2: Dim,
    pub relief: ReliefKind,
    pub relief_width: Dim,
    pub relief_depth: Dim,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BendDef {
    pub wall: usize,
    /// a point of the bend line and its direction, in flat coordinates
    pub x: Dim,
    pub y: Dim,
    pub direction: Dim,
    pub angle: Dim,
    pub own_radius: bool,
    pub radius: Dim,
    /// bend the other side of the line
    pub flip: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PunchDef {
    pub shape: PunchShape,
    pub x: Dim,
    pub y: Dim,
    /// width (diameter for Rund, overall length for Langloch)
    pub width: Dim,
    /// height (width for Langloch)
    pub height: Dim,
    pub rotation: Dim,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormDef {
    pub shape: FormShape,
    pub x: Dim,
    pub y: Dim,
    /// diameter (Napf) or width (Sicke) at the sheet
    pub width: Dim,
    /// Sicke: overall length
    pub length: Dim,
    pub height: Dim,
    pub rotation: Dim,
    /// pressed towards -z
    pub down: bool,
}

impl SheetOp {
    pub fn name(&self) -> &'static str {
        match self {
            SheetOp::Wall(_) => "Primärwand",
            SheetOp::Flange(_) => "Flansch",
            SheetOp::Bend(_) => "Biegung",
            SheetOp::Unbend(_) => "Abwickeln",
            SheetOp::Rebend(_) => "Zurückbiegen",
            SheetOp::Punch(_) => "Stanzen",
            SheetOp::Form(_) => "Prägen",
            SheetOp::FlatPattern => "Abwicklung",
        }
    }
    pub fn prefix(&self) -> &'static str {
        match self {
            SheetOp::Wall(_) => "Wand ",
            SheetOp::Flange(_) => "Flansch ",
            SheetOp::Bend(_) => "Biegung ",
            SheetOp::Unbend(_) => "Abwickeln ",
            SheetOp::Rebend(_) => "Zurückbiegen ",
            SheetOp::Punch(_) => "Stanzung ",
            SheetOp::Form(_) => "Prägung ",
            SheetOp::FlatPattern => "Abwicklung ",
        }
    }
}

impl SheetDef {
    pub fn wall(plane: Option<PlaneRef>) -> SheetDef {
        SheetDef {
            op: SheetOp::Wall(WallDef {
                plane,
                sketch_ref: None,
                width: Dim::v(100.0),
                depth: Dim::v(60.0),
                thickness: Dim::v(2.0),
                radius: Dim::v(2.0),
                k_factor: Dim::v(0.44),
                flip: false,
            }),
        }
    }
    pub fn flange(wall: usize, edge: usize) -> SheetDef {
        SheetDef {
            op: SheetOp::Flange(FlangeDef {
                wall,
                edge,
                length: Dim::v(20.0),
                angle: Dim::v(90.0),
                length_ref: LengthRef::Outer,
                own_radius: false,
                radius: Dim::v(2.0),
                inset1: Dim::v(0.0),
                inset2: Dim::v(0.0),
                relief: ReliefKind::Rect,
                relief_width: Dim::v(2.0),
                relief_depth: Dim::v(4.0),
            }),
        }
    }
    pub fn bend(wall: usize) -> SheetDef {
        SheetDef {
            op: SheetOp::Bend(BendDef {
                wall,
                x: Dim::v(0.0),
                y: Dim::v(30.0),
                direction: Dim::v(0.0),
                angle: Dim::v(90.0),
                own_radius: false,
                radius: Dim::v(2.0),
                flip: false,
            }),
        }
    }
    pub fn punch(shape: PunchShape) -> SheetDef {
        SheetDef {
            op: SheetOp::Punch(PunchDef {
                shape,
                x: Dim::v(50.0),
                y: Dim::v(30.0),
                width: Dim::v(if shape == PunchShape::Slot { 30.0 } else { 12.0 }),
                height: Dim::v(if shape == PunchShape::Slot { 8.0 } else { 12.0 }),
                rotation: Dim::v(0.0),
            }),
        }
    }
    pub fn form(shape: FormShape) -> SheetDef {
        SheetDef {
            op: SheetOp::Form(FormDef {
                shape,
                x: Dim::v(50.0),
                y: Dim::v(30.0),
                width: Dim::v(if shape == FormShape::Bead { 10.0 } else { 20.0 }),
                length: Dim::v(40.0),
                height: Dim::v(3.0),
                rotation: Dim::v(0.0),
                down: false,
            }),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The sheet as regenerated
// ---------------------------------------------------------------------------------------------

/// A flat wall: a region of the flat pattern.
#[derive(Clone, Debug)]
pub struct Region {
    pub shape: Shapes,
    /// the outline whose straight edges flanges attach to (counter-clockwise)
    pub outline: Vec<V2>,
    /// the bend this wall hangs from (None: the primary wall)
    pub via: Option<usize>,
    pub fid: u64,
}

/// A bend: the strip `0 ≤ (p − o)·n ≤ ba` of the flat pattern, n = perp_right(d).
#[derive(Clone, Debug)]
pub struct Bend {
    /// the wall on the near side (s < 0)
    pub from: usize,
    pub o: V2,
    pub d: V2,
    pub zone: Shapes,
    /// degrees; positive folds towards +z
    pub angle: f64,
    pub radius: f64,
    pub ba: f64,
    /// abgewickelt
    pub flat: bool,
    pub fid: u64,
}

impl Bend {
    pub fn n(&self) -> V2 {
        perp_right(self.d)
    }
}

#[derive(Clone, Debug)]
pub struct Form {
    pub shape: FormShape,
    pub at: V2,
    pub width: f64,
    pub len: f64,
    pub height: f64,
    pub rot: f64,
    pub down: bool,
    pub fid: u64,
}

#[derive(Clone, Debug)]
pub struct SheetBody {
    pub t: f64,
    pub r: f64,
    pub k: f64,
    /// the primary wall's sketch plane
    pub frame: Frame,
    pub flip: bool,
    pub regions: Vec<Region>,
    pub bends: Vec<Bend>,
    /// cut-outs and reliefs (flat coordinates)
    pub cuts: Shapes,
    pub forms: Vec<Form>,
    /// Abwicklung: every bend shown flat
    pub flat_all: bool,
}

/// A straight edge of a wall outline that a flange can attach to.
#[derive(Clone, Debug)]
pub struct EdgeInfo {
    pub wall: usize,
    pub edge: usize,
    pub a: V2,
    pub b: V2,
    /// nothing is attached to it yet
    pub free: bool,
    /// world position of the middle of the edge (mid-thickness)
    pub mid: V3,
}

/// Bend allowance: the flat length a bend takes (neutral fibre at K · t from the inside).
pub fn bend_allowance(angle_deg: f64, r: f64, k: f64, t: f64) -> f64 {
    angle_deg.abs().to_radians() * (r + k * t)
}

/// Flat leg of a flange whose length is dimensioned as `lref`.
pub fn flange_flat_length(len: f64, angle_deg: f64, r: f64, t: f64, lref: LengthRef) -> f64 {
    let half = (angle_deg.abs().min(179.0) / 2.0).to_radians().tan();
    match lref {
        LengthRef::Tangent => len,
        LengthRef::Inner => len - half * r,
        LengthRef::Outer => len - half * (r + t),
    }
}

fn pt(p: V2) -> [f64; 2] {
    [p.x, p.y]
}
fn v2(p: [f64; 2]) -> V2 {
    V2::new(p[0], p[1])
}

fn ccw(mut c: Contour, outer: bool) -> Contour {
    if (poly::contour_area(&c) > 0.0) != outer {
        c.reverse();
    }
    c
}

/// Rectangle `a + u·d + s·n` for u in [u0, u1], s in [s0, s1] (counter-clockwise).
fn rect_us(a: V2, d: V2, u0: f64, u1: f64, s0: f64, s1: f64) -> Contour {
    let n = perp_right(d);
    let p = |u: f64, s: f64| pt(a + d * u + n * s);
    ccw(vec![p(u0, s0), p(u1, s0), p(u1, s1), p(u0, s1)], true)
}

/// A slot of overall length `len` (centre distance len − w) and width `w`; a circle when len ≤ w.
fn obround(c: V2, len: f64, w: f64, rot_deg: f64, seg: usize) -> Vec<V2> {
    let r = w / 2.0;
    let half = ((len - w) / 2.0).max(0.0);
    let (s, co) = rot_deg.to_radians().sin_cos();
    let rot = |p: V2| c + V2::new(p.x * co - p.y * s, p.x * s + p.y * co);
    let mut out = vec![];
    if half < 1e-9 {
        for i in 0..seg * 2 {
            let a = i as f64 / (seg * 2) as f64 * std::f64::consts::TAU;
            out.push(rot(V2::new(r * a.cos(), r * a.sin())));
        }
        return out;
    }
    for i in 0..=seg {
        let a = -std::f64::consts::FRAC_PI_2 + i as f64 / seg as f64 * std::f64::consts::PI;
        out.push(rot(V2::new(half + r * a.cos(), r * a.sin())));
    }
    for i in 0..=seg {
        let a = std::f64::consts::FRAC_PI_2 + i as f64 / seg as f64 * std::f64::consts::PI;
        out.push(rot(V2::new(-half + r * a.cos(), r * a.sin())));
    }
    out
}

fn shapes_of(c: Vec<V2>) -> Shapes {
    vec![vec![ccw(c.into_iter().map(pt).collect(), true)]]
}

pub fn point_in_shapes(s: &Shapes, p: V2) -> bool {
    let mut inside = false;
    for sh in s {
        for c in sh {
            let pts: Vec<V2> = c.iter().map(|q| v2(*q)).collect();
            if point_in_polygon2(p, &pts) {
                inside = !inside;
            }
        }
    }
    inside
}

/// Largest contour of a region, counter-clockwise.
fn outline_of(s: &Shapes) -> Vec<V2> {
    s.iter()
        .filter_map(|sh| sh.first())
        .max_by(|a, b| poly::contour_area(a).abs().partial_cmp(&poly::contour_area(b).abs()).unwrap_or(std::cmp::Ordering::Equal))
        .map(|c| ccw(c.clone(), true).into_iter().map(v2).collect())
        .unwrap_or_default()
}

fn compose(a: &Xform, b: &Xform) -> Xform {
    Xform { m: a.m * b.m, t: a.m * b.t + a.t }
}

fn identity() -> Xform {
    Xform::translation(V3::ZERO)
}

fn v3(p: V2, z: f64) -> V3 {
    V3::new(p.x, p.y, z)
}

/// What a sheet feature needs from the regeneration.
pub struct Inputs<'a> {
    pub vars: &'a Vars,
    /// the primary wall's sketch plane
    pub frame: Frame,
    /// the closed loops of the referenced sketch (primary wall from a sketch)
    pub sketch: Option<&'a Sketch>,
}

/// Applies one sheet metal feature to the sheet regenerated so far.
pub fn apply(prev: Option<&SheetBody>, def: &SheetDef, fid: u64, inp: &Inputs) -> Result<SheetBody, String> {
    let e = |d: &Dim| d.eval(inp.vars);
    if let SheetOp::Wall(w) = &def.op {
        if prev.is_some() {
            return Err("Das Blechteil hat bereits eine Primärwand.".into());
        }
        let t = e(&w.thickness)?;
        let r = e(&w.radius)?;
        let k = e(&w.k_factor)?;
        if t <= 0.0 {
            return Err("Die Blechdicke muss positiv sein.".into());
        }
        if r < 0.0 {
            return Err("Der Biegeradius darf nicht negativ sein.".into());
        }
        if !(0.0..=1.0).contains(&k) {
            return Err("Der K-Faktor muss zwischen 0 und 1 liegen.".into());
        }
        let shape: Shapes = if let Some(s) = inp.sketch {
            let regions = s.profile_regions()?;
            let mut all: Shapes = vec![];
            for reg in &regions {
                let mut sh = vec![ccw(reg.outer.pts.iter().map(|p| pt(*p)).collect(), true)];
                for h in &reg.holes {
                    sh.push(ccw(h.pts.iter().map(|p| pt(*p)).collect(), false));
                }
                all = poly::union(&all, &vec![sh]);
            }
            all
        } else {
            let (wd, dp) = (e(&w.width)?, e(&w.depth)?);
            if wd <= 0.0 || dp <= 0.0 {
                return Err("Breite und Tiefe der Wand müssen positiv sein.".into());
            }
            shapes_of(vec![V2::ZERO, V2::new(wd, 0.0), V2::new(wd, dp), V2::new(0.0, dp)])
        };
        if poly::area(&shape) < 1e-9 {
            return Err("Die Wand hat keine Fläche.".into());
        }
        let outline = if inp.sketch.is_none() { vec![V2::ZERO, V2::new(e(&w.width)?, 0.0), V2::new(e(&w.width)?, e(&w.depth)?), V2::new(0.0, e(&w.depth)?)] } else { outline_of(&shape) };
        return Ok(SheetBody {
            t,
            r,
            k,
            frame: inp.frame,
            flip: w.flip,
            regions: vec![Region { shape, outline, via: None, fid }],
            bends: vec![],
            cuts: vec![],
            forms: vec![],
            flat_all: false,
        });
    }
    let mut b = prev.cloned().ok_or("Zuerst eine Primärwand erzeugen.")?;
    match &def.op {
        SheetOp::Wall(_) => unreachable!(),
        SheetOp::Flange(f) => {
            let reg = b.regions.get(f.wall).ok_or(format!("Die Wand {} gibt es nicht.", f.wall + 1))?;
            let n_out = reg.outline.len();
            if f.edge >= n_out {
                return Err(format!("Die Wand {} hat keine Kante {}.", f.wall + 1, f.edge + 1));
            }
            let a = reg.outline[f.edge];
            let len = (reg.outline[(f.edge + 1) % n_out] - a).length();
            if len < 1e-6 {
                return Err("Die gewählte Kante hat keine Länge.".into());
            }
            let d = (reg.outline[(f.edge + 1) % n_out] - a) / len;
            let n = perp_right(d);
            if point_in_shapes(&reg.shape, a + d * len * 0.5 + n * 1e-3) {
                return Err("Ein Flansch braucht eine Außenkante der Wand.".into());
            }
            let ang = e(&f.angle)?;
            if ang.abs() >= 180.0 {
                return Err("Der Flanschwinkel muss zwischen −180° und 180° liegen.".into());
            }
            let r = if f.own_radius { e(&f.radius)? } else { b.r };
            if r < 0.0 {
                return Err("Der Biegeradius darf nicht negativ sein.".into());
            }
            let (e1, e2) = (e(&f.inset1)?, e(&f.inset2)?);
            if e1 < 0.0 || e2 < 0.0 || e1 + e2 > len - 1e-3 {
                return Err("Die Einzüge lassen vom Flansch nichts übrig.".into());
            }
            let fl = flange_flat_length(e(&f.length)?, ang, r, b.t, f.length_ref);
            if fl <= 1e-6 {
                return Err("Die Flanschlänge ist kürzer als die Biegung.".into());
            }
            let ba = bend_allowance(ang, r, b.k, b.t);
            let (u0, u1) = (e1, len - e2);
            let zone = if ba > 1e-9 { vec![vec![rect_us(a, d, u0, u1, 0.0, ba)]] } else { vec![] };
            let p = |u: f64, s: f64| a + d * u + n * s;
            let outline = vec![p(u0, ba), p(u0, ba + fl), p(u1, ba + fl), p(u1, ba)];
            let bi = b.bends.len();
            b.bends.push(Bend { from: f.wall, o: a, d, zone, angle: ang, radius: r, ba, flat: false, fid });
            b.regions.push(Region { shape: shapes_of(outline.clone()), outline, via: Some(bi), fid });
            if f.relief != ReliefKind::None {
                let (w, dep) = (e(&f.relief_width)?, e(&f.relief_depth)?);
                if w <= 0.0 || dep <= 0.0 {
                    return Err("Breite und Tiefe des Freistichs müssen positiv sein.".into());
                }
                let mut cuts: Shapes = vec![];
                for (at, side) in [(u0, -1.0), (u1, 1.0)] {
                    let inset = if side < 0.0 { e1 } else { e2 };
                    if inset < 1e-9 {
                        continue;
                    }
                    let (ua, ub) = if side < 0.0 { (at - w, at) } else { (at, at + w) };
                    match f.relief {
                        ReliefKind::Rect => cuts = poly::union(&cuts, &vec![vec![rect_us(a, d, ua, ub, -dep, 0.01)]]),
                        _ => {
                            let s0 = (-dep + w / 2.0).min(0.0);
                            cuts = poly::union(&cuts, &vec![vec![rect_us(a, d, ua, ub, s0, 0.01)]]);
                            cuts = poly::union(&cuts, &shapes_of(obround(a + d * ((ua + ub) / 2.0) + n * s0, 0.0, w, 0.0, 12)));
                        }
                    }
                }
                b.cuts = poly::union(&b.cuts, &cuts);
            }
        }
        SheetOp::Bend(bd) => {
            let wall = bd.wall;
            let reg = b.regions.get(wall).ok_or(format!("Die Wand {} gibt es nicht.", wall + 1))?.clone();
            let ang = e(&bd.angle)?;
            if ang.abs() < 1e-6 || ang.abs() >= 180.0 {
                return Err("Der Biegewinkel muss zwischen 0° und 180° liegen (nicht 0°).".into());
            }
            let r = if bd.own_radius { e(&bd.radius)? } else { b.r };
            if r < 0.0 {
                return Err("Der Biegeradius darf nicht negativ sein.".into());
            }
            let al = e(&bd.direction)?.to_radians();
            let mut d = V2::new(al.cos(), al.sin());
            if bd.flip {
                d = -d;
            }
            let n = perp_right(d);
            let ba = bend_allowance(ang, r, b.k, b.t);
            let p = V2::new(e(&bd.x)?, e(&bd.y)?);
            let o = p - n * (ba / 2.0);
            let big = 10.0 * reg.outline.iter().map(|q| (*q - o).length()).fold(1.0, f64::max);
            let band = |s0: f64, s1: f64| -> Shapes { vec![vec![rect_us(o, d, -big, big, s0, s1)]] };
            let near = poly::inter(&reg.shape, &band(-big, 0.0));
            let zone = poly::inter(&reg.shape, &band(0.0, ba));
            let far = poly::inter(&reg.shape, &band(ba, big));
            if poly::area(&zone) < 1e-9 || poly::area(&near) < 1e-9 || poly::area(&far) < 1e-9 {
                return Err("Die Biegelinie muss die Wand ganz durchqueren.".into());
            }
            let bi = b.bends.len();
            let ni = b.regions.len();
            // bends beyond the line now hang from the moved part
            for (k, other) in b.bends.iter_mut().enumerate() {
                if other.from == wall && k != bi {
                    let c = other.zone.first().and_then(|s| s.first()).map(|c| c.iter().map(|q| v2(*q)).sum::<V2>() / c.len().max(1) as f64).unwrap_or(other.o);
                    if (c - o).dot(n) > ba {
                        other.from = ni;
                    }
                }
            }
            b.regions[wall].outline = outline_of(&near);
            b.regions[wall].shape = near;
            b.bends.push(Bend { from: wall, o, d, zone, angle: ang, radius: r, ba, flat: false, fid });
            b.regions.push(Region { outline: outline_of(&far), shape: far, via: Some(bi), fid });
        }
        SheetOp::Unbend(list) | SheetOp::Rebend(list) => {
            let flat = matches!(def.op, SheetOp::Unbend(_));
            if b.bends.is_empty() {
                return Err("Das Blechteil hat keine Biegungen.".into());
            }
            if list.is_empty() {
                for x in &mut b.bends {
                    x.flat = flat;
                }
                if !flat {
                    b.flat_all = false;
                }
            } else {
                for &i in list {
                    let x = b.bends.get_mut(i.wrapping_sub(1)).ok_or(format!("Die Biegung {} gibt es nicht.", i))?;
                    x.flat = flat;
                }
            }
        }
        SheetOp::Punch(pd) => {
            let c = V2::new(e(&pd.x)?, e(&pd.y)?);
            let (w, h, rot) = (e(&pd.width)?, e(&pd.height)?, e(&pd.rotation)?);
            if w <= 0.0 || (pd.shape != PunchShape::Round && h <= 0.0) {
                return Err("Die Maße der Stanzung müssen positiv sein.".into());
            }
            let pts = match pd.shape {
                PunchShape::Round => obround(c, 0.0, w, 0.0, 24),
                PunchShape::Slot => obround(c, w.max(h), h, rot, 12),
                PunchShape::Rect => {
                    let (s, co) = rot.to_radians().sin_cos();
                    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().map(|(x, y)| c + V2::new(x * w / 2.0 * co - y * h / 2.0 * s, x * w / 2.0 * s + y * h / 2.0 * co)).collect()
                }
            };
            let cut = shapes_of(pts);
            if poly::area(&poly::inter(&cut, &b.flat_outline_uncut())) < 1e-9 {
                return Err("Die Stanzung liegt außerhalb des Blechs.".into());
            }
            b.cuts = poly::union(&b.cuts, &cut);
        }
        SheetOp::Form(fd) => {
            let at = V2::new(e(&fd.x)?, e(&fd.y)?);
            let (w, len, h, rot) = (e(&fd.width)?, e(&fd.length)?, e(&fd.height)?, e(&fd.rotation)?);
            if w <= 0.0 || h <= 0.0 {
                return Err("Breite und Höhe der Prägung müssen positiv sein.".into());
            }
            if w / 2.0 - FORM_SLOPE * h <= b.t {
                return Err("Die Prägung ist für ihre Höhe zu schmal.".into());
            }
            let r = b.locate(at).ok_or("Die Prägung muss auf einer ebenen Wand liegen.")?;
            let len = if fd.shape == FormShape::Bead { len.max(w) } else { 0.0 };
            let foot = shapes_of(obround(at, len, w + 2.0 * b.t, rot, 12));
            if poly::area(&poly::diff(&foot, &b.regions[r].shape)) > 1e-6 {
                return Err("Die Prägung reicht über ihre Wand hinaus.".into());
            }
            b.forms.push(Form { shape: fd.shape, at, width: w, len, height: h, rot, down: fd.down, fid });
        }
        SheetOp::FlatPattern => {
            b.flat_all = true;
        }
    }
    Ok(b)
}

/// Horizontal run of a form's wall per unit of height.
const FORM_SLOPE: f64 = 0.6;

impl SheetBody {
    /// Flat coordinates (x, y, z) to world.
    pub fn world(&self) -> Xform {
        let f = &self.frame;
        Xform { m: DMat3::from_cols(f.x, f.y, f.z()), t: f.origin - if self.flip { f.z() * self.t } else { V3::ZERO } }
    }

    pub fn angle_now(&self, b: usize) -> f64 {
        let x = &self.bends[b];
        if self.flat_all || x.flat {
            0.0
        } else {
            x.angle.to_radians()
        }
    }

    fn axis_point(&self, b: usize, th: f64) -> V3 {
        let x = &self.bends[b];
        v3(x.o, if th > 0.0 { self.t + x.radius } else { -x.radius })
    }

    /// How the far side of a bend is moved (flat coordinates).
    fn bend_xf(&self, b: usize) -> Xform {
        let th = self.angle_now(b);
        if th.abs() < 1e-12 {
            return identity();
        }
        let x = &self.bends[b];
        let rot = Xform::rotation(self.axis_point(b, th), -v3(x.d, 0.0), th);
        compose(&rot, &Xform::translation(-v3(x.n(), 0.0) * x.ba))
    }

    /// How a wall is moved from the flat pattern into the part (flat coordinates).
    pub fn region_xf(&self, r: usize) -> Xform {
        let mut chain = vec![];
        let mut cur = r;
        while let Some(b) = self.regions.get(cur).and_then(|x| x.via) {
            chain.push(b);
            cur = self.bends[b].from;
            if chain.len() > self.bends.len() {
                break;
            }
        }
        let mut x = identity();
        for b in chain.iter().rev() {
            x = compose(&x, &self.bend_xf(*b));
        }
        x
    }

    /// A point of a bend zone rolled onto the bend (before the moves of the wall it hangs from),
    /// with the normal of the +z face there.
    fn arc(&self, b: usize, p: V2, z: f64) -> (V3, V3) {
        let th = self.angle_now(b);
        let x = &self.bends[b];
        if th.abs() < 1e-12 || x.ba < 1e-12 {
            return (v3(p, z), V3::Z);
        }
        let n = x.n();
        let s = (p - x.o).dot(n).clamp(0.0, x.ba);
        let phi = th * s / x.ba;
        let axis = -v3(x.d, 0.0);
        let q = v3(p - n * s, z);
        (rotate_point(q, self.axis_point(b, th), axis, phi), rotate_vec(V3::Z, axis, phi))
    }

    /// The wall that contains a flat point.
    pub fn locate(&self, p: V2) -> Option<usize> {
        self.regions.iter().position(|r| point_in_shapes(&r.shape, p))
    }

    /// The whole flat sheet before cut-outs.
    fn flat_outline_uncut(&self) -> Shapes {
        let sets: Vec<&Shapes> = self.regions.iter().map(|r| &r.shape).chain(self.bends.iter().map(|b| &b.zone)).collect();
        poly::union_all(&sets)
    }

    /// Straight edges of every wall outline.
    pub fn edges(&self) -> Vec<EdgeInfo> {
        let all = self.flat_outline_uncut();
        let w = self.world();
        let mut out = vec![];
        for (ri, r) in self.regions.iter().enumerate() {
            let x = compose(&w, &self.region_xf(ri));
            let n = r.outline.len();
            for i in 0..n {
                let (a, b) = (r.outline[i], r.outline[(i + 1) % n]);
                if (b - a).length() < 1e-6 {
                    continue;
                }
                let m = (a + b) * 0.5;
                let nn = safe_norm2(perp_right(b - a), V2::X);
                let free = !point_in_shapes(&all, m + nn * 1e-3);
                out.push(EdgeInfo { wall: ri, edge: i, a, b, free, mid: x.point(v3(m, self.t / 2.0)) });
            }
        }
        out
    }

    /// Edge of a wall nearest to a world point (for picking an edge in the graphics window).
    pub fn nearest_edge(&self, p: V3, free_only: bool) -> Option<EdgeInfo> {
        let w = self.world();
        let mut best: Option<(f64, EdgeInfo)> = None;
        for e in self.edges() {
            if free_only && !e.free {
                continue;
            }
            let x = compose(&w, &self.region_xf(e.wall));
            let (a, b) = (x.point(v3(e.a, self.t / 2.0)), x.point(v3(e.b, self.t / 2.0)));
            let dist = (p - closest_on_segment(p, a, b).0).length();
            if best.as_ref().map(|(d, _)| dist < *d).unwrap_or(true) {
                best = Some((dist, e));
            }
        }
        best.map(|b| b.1)
    }

    /// Total flat size (developed length along x and y of the flat pattern).
    pub fn flat_size(&self) -> V2 {
        let f = self.flat_pattern();
        f.max - f.min
    }

    /// Flat pattern: outline with cut-outs, bend lines (centre of each bend zone) and forms.
    pub fn flat_pattern(&self) -> FlatPattern {
        let outline = poly::diff(&self.flat_outline_uncut(), &self.cuts);
        let mut lines = vec![];
        for (i, b) in self.bends.iter().enumerate() {
            if b.ba < 1e-9 || b.zone.is_empty() {
                continue;
            }
            let us: Vec<f64> = b.zone.iter().flatten().flatten().map(|q| (v2(*q) - b.o).dot(b.d)).collect();
            let (u0, u1) = (us.iter().cloned().fold(f64::INFINITY, f64::min), us.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
            let s = b.ba / 2.0;
            let line = vec![pt(b.o + b.d * (u0 - 1.0) + b.n() * s), pt(b.o + b.d * (u1 + 1.0) + b.n() * s)];
            let zone = poly::diff(&b.zone, &self.cuts);
            for seg in poly::clip_lines(&[line], &zone) {
                if let (Some(a), Some(z)) = (seg.first(), seg.last()) {
                    lines.push(BendLine { index: i + 1, a: v2(*a), b: v2(*z), angle: b.angle, radius: b.radius });
                }
            }
        }
        let forms = self.forms.iter().map(|f| obround(f.at, f.len, f.width, f.rot, 12)).collect();
        let mut min = V2::splat(f64::INFINITY);
        let mut max = V2::splat(f64::NEG_INFINITY);
        for p in outline.iter().flatten().flatten() {
            min = min.min(v2(*p));
            max = max.max(v2(*p));
        }
        if !min.x.is_finite() {
            min = V2::ZERO;
            max = V2::ZERO;
        }
        FlatPattern { outline, bends: lines, forms, min, max }
    }
}

#[derive(Clone, Debug)]
pub struct BendLine {
    /// bend number from 1
    pub index: usize,
    pub a: V2,
    pub b: V2,
    pub angle: f64,
    pub radius: f64,
}

#[derive(Clone, Debug)]
pub struct FlatPattern {
    pub outline: Shapes,
    pub bends: Vec<BendLine>,
    pub forms: Vec<Vec<V2>>,
    pub min: V2,
    pub max: V2,
}

impl FlatPattern {
    pub fn area(&self) -> f64 {
        poly::area(&self.outline)
    }
}

// ---------------------------------------------------------------------------------------------
// Solid
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Piece {
    Region(usize),
    /// bend, slice
    Zone(usize),
}

/// The folded sheet as a closed solid.
pub fn mesh(b: &SheetBody, tags: &mut TagAllocator) -> Result<Vec<CPolygon>, String> {
    let w = b.world();
    let mut pieces: Vec<(Piece, Shapes)> = vec![];
    for (i, r) in b.regions.iter().enumerate() {
        pieces.push((Piece::Region(i), poly::diff(&r.shape, &b.cuts)));
    }
    for (i, bd) in b.bends.iter().enumerate() {
        if bd.ba < 1e-9 || bd.zone.is_empty() {
            continue;
        }
        let th = b.angle_now(i).abs().to_degrees();
        let slices = if th < 1e-9 { 1 } else { (th / 6.0).ceil().max(2.0) as usize };
        let big = 10.0 * bd.zone.iter().flatten().flatten().map(|q| (v2(*q) - bd.o).length()).fold(1.0, f64::max);
        for j in 0..slices {
            let (s0, s1) = (bd.ba * j as f64 / slices as f64, bd.ba * (j + 1) as f64 / slices as f64);
            let band: Shapes = vec![vec![rect_us(bd.o, bd.d, -big, big, s0, s1)]];
            let sl = poly::diff(&poly::inter(&bd.zone, &band), &b.cuts);
            pieces.push((Piece::Zone(i), sl));
        }
    }
    // normalise orientation: outer counter-clockwise, holes clockwise
    for (_, s) in &mut pieces {
        for sh in s.iter_mut() {
            for (k, c) in sh.iter_mut().enumerate() {
                *c = ccw(std::mem::take(c), k == 0);
            }
        }
    }
    let all_sets: Vec<&Shapes> = pieces.iter().map(|p| &p.1).collect();
    let whole = poly::union_all(&all_sets);
    if whole.is_empty() {
        return Err("Das Blech hat keine Fläche.".into());
    }
    // every contour vertex, to close T-junctions where pieces meet
    let verts: Vec<V2> = pieces.iter().flat_map(|p| p.1.iter().flatten().flatten().map(|q| v2(*q))).collect();
    let split = |a: V2, z: V2| -> Vec<V2> {
        let d = z - a;
        let l2 = d.length_squared();
        let mut ins: Vec<(f64, V2)> = vec![];
        if l2 > 1e-12 {
            let (lo, hi) = (a.min(z) - V2::splat(2e-4), a.max(z) + V2::splat(2e-4));
            for &v in &verts {
                if v.x < lo.x || v.y < lo.y || v.x > hi.x || v.y > hi.y {
                    continue;
                }
                let t = (v - a).dot(d) / l2;
                if t <= 1e-6 || t >= 1.0 - 1e-6 {
                    continue;
                }
                if (a + d * t - v).length() < 2e-4 && !ins.iter().any(|(_, q)| (*q - v).length() < 1e-5) {
                    ins.push((t, v));
                }
            }
        }
        ins.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
        std::iter::once(a).chain(ins.into_iter().map(|x| x.1)).collect()
    };
    let region_x: Vec<Xform> = (0..b.regions.len()).map(|r| compose(&w, &b.region_xf(r))).collect();
    let from_x: Vec<Xform> = b.bends.iter().map(|x| compose(&w, &b.region_xf(x.from))).collect();
    // (position, normal of the +z face) of a flat point at height z
    let place = |pc: Piece, p: V2, z: f64| -> (V3, V3) {
        match pc {
            Piece::Region(r) => (region_x[r].point(v3(p, z)), region_x[r].vector(V3::Z)),
            Piece::Zone(i) => {
                let (q, n) = b.arc(i, p, z);
                (from_x[i].point(q), from_x[i].vector(n))
            }
        }
    };
    let mut face_tags: HashMap<(Piece, u8), u32> = HashMap::new();
    let mut side_tags: HashMap<(usize, i64, i64), u32> = HashMap::new();
    let owner = |pc: Piece| match pc {
        Piece::Region(r) => b.regions[r].fid,
        Piece::Zone(i) => b.bends[i].fid,
    };
    let mut out: Vec<CPolygon> = vec![];
    let push = |out: &mut Vec<CPolygon>, v: Vec<CVertex>, tag: u32, smooth: bool| {
        if let Some(mut p) = CPolygon::new(v, tag) {
            if !smooth {
                for q in &mut p.v {
                    q.n = p.plane.n;
                }
            }
            out.push(p);
        }
    };
    for (pc, shapes) in &pieces {
        let smooth = matches!(pc, Piece::Zone(_));
        for sh in shapes {
            let outer: Vec<V2> = sh[0].iter().map(|q| v2(*q)).collect();
            let holes: Vec<Vec<V2>> = sh[1..].iter().map(|c| c.iter().map(|q| v2(*q)).collect()).collect();
            let all: Vec<V2> = outer.iter().cloned().chain(holes.iter().flatten().cloned()).collect();
            let top = *face_tags.entry((*pc, 0)).or_insert_with(|| tags.next(owner(*pc)));
            let bot = *face_tags.entry((*pc, 1)).or_insert_with(|| tags.next(owner(*pc)));
            for tri in triangulate(&outer, &holes) {
                let ring: Vec<V2> = (0..3).flat_map(|k| split(all[tri[k]], all[tri[(k + 1) % 3]])).collect();
                let tv: Vec<CVertex> = ring
                    .iter()
                    .map(|p| {
                        let (q, n) = place(*pc, *p, b.t);
                        CVertex { p: q, n }
                    })
                    .collect();
                push(&mut out, tv, top, smooth);
                let bv: Vec<CVertex> = ring
                    .iter()
                    .rev()
                    .map(|p| {
                        let (q, n) = place(*pc, *p, 0.0);
                        CVertex { p: q, n: -n }
                    })
                    .collect();
                push(&mut out, bv, bot, smooth);
            }
            // side faces where the sheet ends (not where two pieces meet)
            for c in sh {
                let m = c.len();
                for k in 0..m {
                    let (a, z) = (v2(c[k]), v2(c[(k + 1) % m]));
                    let nn = safe_norm2(perp_right(z - a), V2::X);
                    if point_in_shapes(&whole, (a + z) * 0.5 + nn * 2e-3) {
                        continue;
                    }
                    let key = match pc {
                        Piece::Zone(i) => {
                            let bd = &b.bends[*i];
                            (*i, ((a - bd.o).dot(bd.d) * 1000.0).round() as i64, (nn.dot(bd.d) * 10.0).round() as i64)
                        }
                        Piece::Region(r) => (usize::MAX - *r, out.len() as i64, 0),
                    };
                    let tag = *side_tags.entry(key).or_insert_with(|| tags.next(owner(*pc)));
                    let mut chain = split(a, z);
                    chain.push(z);
                    for s in chain.windows(2) {
                        let v: Vec<CVertex> = [(s[0], 0.0), (s[1], 0.0), (s[1], b.t), (s[0], b.t)]
                            .iter()
                            .map(|(p, h)| CVertex { p: place(*pc, *p, *h).0, n: V3::Z })
                            .collect();
                        push(&mut out, v, tag, false);
                    }
                }
            }
        }
    }
    // pressed forms: the raised shell, then its hollow
    for f in &b.forms {
        let Some(r) = b.locate(f.at) else { continue };
        let x = region_x[r];
        let t = b.t;
        let s = FORM_SLOPE;
        let prof = |w: f64| obround(f.at, if f.len > 0.0 { f.len - f.width + w } else { 0.0 }, w, f.rot, 12);
        let (outer0, outer1) = (prof(f.width), prof(f.width - 2.0 * s * f.height));
        let c0 = f.width - 2.0 * 0.566 * t;
        let (inner0, inner1) = (prof(c0), prof(c0 - 2.0 * s * f.height));
        let zz = |z: f64| if f.down { t - z } else { z };
        let tag_o = tags.next(f.fid);
        let tag_c = tags.next(f.fid);
        let shell = frustum(&outer0, &outer1, zz(t - 0.02), zz(t + f.height), tag_o, tag_c, &x);
        let tag_i = tags.next(f.fid);
        let tag_ic = tags.next(f.fid);
        let hollow = frustum(&inner0, &inner1, zz(-0.02), zz(f.height), tag_i, tag_ic, &x);
        out = csg::union_local(&out, &shell);
        out = csg::subtract_local(&out, &hollow);
    }
    Ok(out)
}

/// Closed solid between two profiles with parallel edges at heights z0 and z1.
fn frustum(p0: &[V2], p1: &[V2], z0: f64, z1: f64, side: u32, cap: u32, x: &Xform) -> Vec<CPolygon> {
    let m = p0.len().min(p1.len());
    let at = |p: V2, z: f64| CVertex { p: x.point(v3(p, z)), n: V3::Z };
    let mut out = vec![];
    if let Some(c) = CPolygon::new(p0[..m].iter().rev().map(|p| at(*p, z0)).collect(), cap) {
        out.push(c);
    }
    if let Some(c) = CPolygon::new(p1[..m].iter().map(|p| at(*p, z1)).collect(), cap) {
        out.push(c);
    }
    for i in 0..m {
        let j = (i + 1) % m;
        if let Some(q) = CPolygon::new(vec![at(p0[i], z0), at(p0[j], z0), at(p1[j], z1), at(p1[i], z1)], side) {
            out.push(q);
        }
    }
    for p in &mut out {
        let n = p.plane.n;
        for v in &mut p.v {
            v.n = n;
        }
    }
    csg::orient_outward(out)
}

// ---------------------------------------------------------------------------------------------
// DXF
// ---------------------------------------------------------------------------------------------

pub const LAYER_OUTLINE: &str = "KONTUR";
pub const LAYER_BENDS: &str = "BIEGELINIEN";
pub const LAYER_BEND_NOTES: &str = "BIEGEINFO";
pub const LAYER_FORMS: &str = "UMFORMUNG";

fn num(v: f64) -> String {
    let s = format!("{:.6}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

/// The flat pattern as an AutoCAD R12 DXF (millimetres): the outline on KONTUR, bend lines
/// (dashed, at the middle of each bend zone) on BIEGELINIEN, their direction, angle and radius
/// as text on BIEGEINFO and the outlines of pressed forms on UMFORMUNG.
pub fn flat_dxf(b: &SheetBody) -> String {
    let f = b.flat_pattern();
    let mut s = String::new();
    let mut g = |code: i32, v: &str| {
        s.push_str(&format!("{}\n{}\n", code, v));
    };
    g(0, "SECTION");
    g(2, "HEADER");
    g(9, "$ACADVER");
    g(1, "AC1009");
    g(9, "$INSUNITS");
    g(70, "4");
    g(9, "$EXTMIN");
    g(10, &num(f.min.x));
    g(20, &num(f.min.y));
    g(9, "$EXTMAX");
    g(10, &num(f.max.x));
    g(20, &num(f.max.y));
    g(0, "ENDSEC");
    g(0, "SECTION");
    g(2, "TABLES");
    g(0, "TABLE");
    g(2, "LTYPE");
    g(70, "2");
    for (name, desc, pat) in [("CONTINUOUS", "Volllinie", vec![]), ("DASHED", "Strichlinie __ __ __", vec![5.0, -2.5])] {
        g(0, "LTYPE");
        g(2, name);
        g(70, "0");
        g(3, desc);
        g(72, "65");
        g(73, &pat.len().to_string());
        g(40, &num(pat.iter().map(|x: &f64| x.abs()).sum()));
        for p in pat {
            g(49, &num(p));
        }
    }
    g(0, "ENDTAB");
    g(0, "TABLE");
    g(2, "LAYER");
    g(70, "4");
    for (name, color, lt) in [(LAYER_OUTLINE, 7, "CONTINUOUS"), (LAYER_BENDS, 1, "DASHED"), (LAYER_BEND_NOTES, 3, "CONTINUOUS"), (LAYER_FORMS, 5, "CONTINUOUS")] {
        g(0, "LAYER");
        g(2, name);
        g(70, "0");
        g(62, &color.to_string());
        g(6, lt);
    }
    g(0, "ENDTAB");
    g(0, "ENDSEC");
    g(0, "SECTION");
    g(2, "ENTITIES");
    let line = |g: &mut dyn FnMut(i32, &str), layer: &str, a: V2, z: V2| {
        g(0, "LINE");
        g(8, layer);
        g(10, &num(a.x));
        g(20, &num(a.y));
        g(30, "0");
        g(11, &num(z.x));
        g(21, &num(z.y));
        g(31, "0");
    };
    for c in f.outline.iter().flatten() {
        for k in 0..c.len() {
            line(&mut g, LAYER_OUTLINE, v2(c[k]), v2(c[(k + 1) % c.len()]));
        }
    }
    for bl in &f.bends {
        line(&mut g, LAYER_BENDS, bl.a, bl.b);
        let mid = (bl.a + bl.b) * 0.5;
        let dir = safe_norm2(bl.b - bl.a, V2::X);
        let mut rot = dir.y.atan2(dir.x).to_degrees();
        if rot > 90.0 {
            rot -= 180.0;
        } else if rot <= -90.0 {
            rot += 180.0;
        }
        let text = format!("B{} {} {}%%d R{}", bl.index, if bl.angle >= 0.0 { "AUF" } else { "AB" }, num(bl.angle.abs()), num(bl.radius));
        g(0, "TEXT");
        g(8, LAYER_BEND_NOTES);
        g(10, &num(mid.x + perp_left(V2::from_angle(rot.to_radians())).x * 1.5));
        g(20, &num(mid.y + perp_left(V2::from_angle(rot.to_radians())).y * 1.5));
        g(30, "0");
        g(40, "2.5");
        g(1, &text);
        g(50, &num(rot));
    }
    for fm in &f.forms {
        for k in 0..fm.len() {
            line(&mut g, LAYER_FORMS, fm[k], fm[(k + 1) % fm.len()]);
        }
    }
    g(0, "ENDSEC");
    g(0, "EOF");
    s
}
