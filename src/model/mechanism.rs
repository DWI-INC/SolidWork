//! Mechanisms: kinematic connections between assembly components (pin, slider, cylinder,
//! ball, rigid and planar joints, gear and cam pairs), joint limits, servo motors, a
//! time-stepping kinematic analysis with interference checks, and measurements.
//!
//! Components referenced by a connection and not declared ground are *moving bodies*: their
//! placement comes from the mechanism instead of their placement constraints. Positions are
//! solved simultaneously for all moving bodies with a damped minimum-norm Newton iteration over
//! their rigid transforms, so closed loops (four-bar, slider-crank) and redundant planar
//! constraints are handled alike.

use super::assembly::{AsmResult, AssemblyData, Placement};
use super::regen::RegenResult;
use crate::kernel::csg::{self, CPolygon};
use crate::kernel::math::*;
use glam::DQuat;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::Arc;

/// Body id of the assembly itself (the ground).
pub const GROUND: u64 = 0;

// ---------------------------------------------------------------- definitions

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JointKind {
    /// revolute: one rotation about the axis
    Pin,
    /// prismatic: one translation along the axis
    Slider,
    /// rotation about and translation along the axis
    Cylinder,
    /// spherical: three rotations about the point
    Ball,
    /// no relative motion
    Rigid,
    /// two translations in the plane and the rotation about its normal
    Planar,
}

pub const JOINT_KINDS: [JointKind; 6] = [JointKind::Pin, JointKind::Slider, JointKind::Cylinder, JointKind::Ball, JointKind::Rigid, JointKind::Planar];

impl JointKind {
    pub fn name(&self) -> &'static str {
        match self {
            JointKind::Pin => "Stift",
            JointKind::Slider => "Schieber",
            JointKind::Cylinder => "Zylinder",
            JointKind::Ball => "Kugel",
            JointKind::Rigid => "Starr",
            JointKind::Planar => "Planar",
        }
    }
    pub fn hint(&self) -> &'static str {
        match self {
            JointKind::Pin => "Drehung um eine Achse (1 Freiheitsgrad)",
            JointKind::Slider => "Verschiebung entlang einer Achse (1 Freiheitsgrad)",
            JointKind::Cylinder => "Drehung um und Verschiebung entlang einer Achse (2 Freiheitsgrade)",
            JointKind::Ball => "Drehung in alle Richtungen um einen Punkt (3 Freiheitsgrade)",
            JointKind::Rigid => "Feste Verbindung zweier Körper (0 Freiheitsgrade)",
            JointKind::Planar => "Bewegung in einer Ebene (3 Freiheitsgrade)",
        }
    }
    /// The joint's motion axes.
    pub fn coords(&self) -> &'static [Coord] {
        match self {
            JointKind::Pin => &[Coord::Rot],
            JointKind::Slider => &[Coord::Trans],
            JointKind::Cylinder => &[Coord::Trans, Coord::Rot],
            JointKind::Planar => &[Coord::TransX, Coord::TransY, Coord::Rot],
            JointKind::Ball | JointKind::Rigid => &[],
        }
    }
    /// Whether the reference is an axis (else a point or a plane normal).
    pub fn needs_axis(&self) -> bool {
        !matches!(self, JointKind::Ball)
    }
}

/// One motion axis of a joint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Coord {
    /// rotation about the joint axis (degrees in the user interface)
    Rot,
    /// translation along the joint axis (mm)
    Trans,
    /// planar: translation along the frame's x direction
    TransX,
    /// planar: translation along the frame's y direction
    TransY,
}

impl Coord {
    pub fn is_rot(&self) -> bool {
        matches!(self, Coord::Rot)
    }
    pub fn name(&self) -> &'static str {
        match self {
            Coord::Rot => "Drehung",
            Coord::Trans => "Verschiebung",
            Coord::TransX => "Verschiebung X",
            Coord::TransY => "Verschiebung Y",
        }
    }
    pub fn unit(&self) -> &'static str {
        if self.is_rot() {
            "°"
        } else {
            "mm"
        }
    }
    /// User value (degrees, mm) → internal (radians, mm).
    pub fn to_int(&self, v: f64) -> f64 {
        if self.is_rot() {
            v.to_radians()
        } else {
            v
        }
    }
    pub fn to_user(&self, v: f64) -> f64 {
        if self.is_rot() {
            v.to_degrees()
        } else {
            v
        }
    }
}

/// A joint frame in a body's local coordinates: origin, axis `z` and reference direction `x`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct JFrame {
    pub o: V3,
    pub z: V3,
    pub x: V3,
}

impl JFrame {
    /// A frame with origin `o` and axis `z` (world), `x` chosen perpendicular.
    pub fn from_axis(o: V3, z: V3) -> JFrame {
        let z = safe_norm(z, V3::Z);
        let seed = if z.x.abs() < 0.9 { V3::X } else { V3::Y };
        let x = safe_norm(seed - z * seed.dot(z), V3::X);
        JFrame { o, z, x }
    }
    pub fn to_local(&self, pl: &Placement) -> JFrame {
        let inv = pl.inverse();
        JFrame { o: inv.point(self.o), z: inv.vector(self.z), x: inv.vector(self.x) }
    }
    pub fn to_world(&self, pl: &Placement) -> JFrame {
        JFrame { o: pl.point(self.o), z: pl.vector(self.z), x: pl.vector(self.x) }
    }
    pub fn y(&self) -> V3 {
        self.z.cross(self.x)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    pub id: u32,
    pub name: String,
    pub kind: JointKind,
    /// first body (GROUND = the assembly)
    pub a: u64,
    /// second body
    pub b: u64,
    pub fa: JFrame,
    pub fb: JFrame,
    /// limits per motion axis in user units (degrees, mm), relative to the assembled position
    #[serde(default)]
    pub limits: Vec<Option<[f64; 2]>>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

impl Joint {
    /// A joint whose frame lies at the world origin/axis given; both body frames coincide in the
    /// current placements, so every motion axis reads zero in the assembled position.
    pub fn new(id: u32, name: &str, kind: JointKind, a: u64, b: u64, world: JFrame, pa: &Placement, pb: &Placement) -> Joint {
        Joint { id, name: name.into(), kind, a, b, fa: world.to_local(pa), fb: world.to_local(pb), limits: vec![None; kind.coords().len()], enabled: true }
    }
    pub fn limit(&self, coord: usize) -> Option<[f64; 2]> {
        self.limits.get(coord).copied().flatten()
    }
}

/// Two joints coupled by gears (or a rack and pinion when one of them is a slider).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GearPair {
    pub id: u32,
    pub name: String,
    pub ja: u32,
    pub jb: u32,
    /// pitch radii in mm (ignored for a slider: the rack)
    pub ra: f64,
    pub rb: f64,
    /// internal gearing (or a reversed rack): both turn in the same sense
    #[serde(default)]
    pub internal: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl GearPair {
    pub fn ratio(&self) -> f64 {
        self.ra / self.rb.max(1e-9)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CamProfile {
    /// circular disc of `radius` whose centre is `offset` from the axis along the frame's x
    Eccentric { radius: f64, offset: f64 },
    /// radius over the angle, sampled uniformly from the frame's x direction (counter-clockwise)
    Polar { radii: Vec<f64> },
}

impl CamProfile {
    pub fn radius(&self, phi: f64) -> f64 {
        match self {
            CamProfile::Eccentric { radius, offset } => {
                let s = offset * phi.sin();
                offset * phi.cos() + (radius * radius - s * s).max(0.0).sqrt()
            }
            CamProfile::Polar { radii } => {
                let n = radii.len();
                if n == 0 {
                    return 0.0;
                }
                let u = phi.rem_euclid(2.0 * PI) / (2.0 * PI) * n as f64;
                let i = u.floor() as isize;
                let f = u - i as f64;
                let at = |k: isize| radii[k.rem_euclid(n as isize) as usize];
                // Catmull-Rom: a smooth profile for the Newton iteration
                let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
                0.5 * (2.0 * p1 + (-p0 + p2) * f + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * f * f + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * f * f * f)
            }
        }
    }
    /// Radius of the path of a roller centre (the outline offset by the roller radius): exact
    /// for the eccentric disc, radial for a sampled outline.
    pub fn pitch_radius(&self, phi: f64, roller: f64) -> f64 {
        match self {
            CamProfile::Eccentric { radius, offset } => CamProfile::Eccentric { radius: radius + roller, offset: *offset }.radius(phi),
            CamProfile::Polar { .. } => self.radius(phi) + roller,
        }
    }
    pub fn name(&self) -> &'static str {
        match self {
            CamProfile::Eccentric { .. } => "Exzenterscheibe",
            CamProfile::Polar { .. } => "Kontur aus Geometrie",
        }
    }
}

/// A follower point (with roller) kept on the outline of a cam disc.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CamPair {
    pub id: u32,
    pub name: String,
    pub cam: u64,
    /// cam axis frame in the cam body's coordinates
    pub frame: JFrame,
    pub profile: CamProfile,
    pub follower: u64,
    /// contact point (roller centre) in the follower's coordinates
    pub point: V3,
    #[serde(default)]
    pub roller: f64,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MotorMode {
    /// the profile is the joint position
    Position,
    /// the profile is the joint velocity, integrated from the start position
    Velocity,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Profile {
    Const { a: f64 },
    /// a + b·t
    Ramp { a: f64, b: f64 },
    /// offset + amp·sin(2π t / period + phase°)
    Sine { amp: f64, period: f64, phase: f64, offset: f64 },
    /// piecewise linear (t, value), constant beyond the ends
    Table { pts: Vec<[f64; 2]> },
}

impl Profile {
    pub fn name(&self) -> &'static str {
        match self {
            Profile::Const { .. } => "Konstant",
            Profile::Ramp { .. } => "Rampe",
            Profile::Sine { .. } => "Sinus",
            Profile::Table { .. } => "Tabelle",
        }
    }
    pub fn value(&self, t: f64) -> f64 {
        match self {
            Profile::Const { a } => *a,
            Profile::Ramp { a, b } => a + b * t,
            Profile::Sine { amp, period, phase, offset } => offset + amp * (2.0 * PI * t / period.max(1e-9) + phase.to_radians()).sin(),
            Profile::Table { pts } => table_at(pts, t),
        }
    }
    /// ∫₀ᵗ value dt
    pub fn integral(&self, t: f64) -> f64 {
        match self {
            Profile::Const { a } => a * t,
            Profile::Ramp { a, b } => a * t + 0.5 * b * t * t,
            Profile::Sine { amp, period, phase, offset } => {
                let w = 2.0 * PI / period.max(1e-9);
                let ph = phase.to_radians();
                offset * t - amp / w * ((w * t + ph).cos() - ph.cos())
            }
            Profile::Table { pts } => {
                // trapezoids on a fine grid (exact for the linear segments' interior)
                let n = 400usize;
                let h = t / n as f64;
                (0..n).map(|i| 0.5 * h * (table_at(pts, i as f64 * h) + table_at(pts, (i + 1) as f64 * h))).sum()
            }
        }
    }
}

fn table_at(pts: &[[f64; 2]], t: f64) -> f64 {
    match pts.len() {
        0 => 0.0,
        1 => pts[0][1],
        _ => {
            if t <= pts[0][0] {
                return pts[0][1];
            }
            for w in pts.windows(2) {
                if t <= w[1][0] {
                    let f = if w[1][0] > w[0][0] { (t - w[0][0]) / (w[1][0] - w[0][0]) } else { 1.0 };
                    return w[0][1] + f * (w[1][1] - w[0][1]);
                }
            }
            pts[pts.len() - 1][1]
        }
    }
}

/// A servo motor driving one motion axis of a joint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Motor {
    pub id: u32,
    pub name: String,
    pub joint: u32,
    #[serde(default)]
    pub coord: usize,
    pub mode: MotorMode,
    /// in degrees or mm (per second for a velocity motor)
    pub profile: Profile,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterfMode {
    /// no interference check
    None,
    /// pairs that are not directly connected by a joint
    Unconnected,
    /// every pair with at least one moving body
    All,
}

impl InterfMode {
    pub fn name(&self) -> &'static str {
        match self {
            InterfMode::None => "Keine",
            InterfMode::Unconnected => "Global, ohne verbundene Paare",
            InterfMode::All => "Global, alle Paare",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Analysis {
    pub name: String,
    #[serde(default)]
    pub start: f64,
    pub end: f64,
    /// frames per second
    pub rate: f64,
    /// motors used (empty = every enabled motor)
    #[serde(default)]
    pub motors: Vec<u32>,
    pub interference: InterfMode,
}

impl Analysis {
    pub fn frames(&self) -> usize {
        (((self.end - self.start) * self.rate).round().max(1.0)) as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quantity {
    Position,
    Velocity,
    Acceleration,
}

impl Quantity {
    pub fn name(&self) -> &'static str {
        match self {
            Quantity::Position => "Position",
            Quantity::Velocity => "Geschwindigkeit",
            Quantity::Acceleration => "Beschleunigung",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Component3 {
    X,
    Y,
    Z,
    Magnitude,
}

impl Component3 {
    pub fn name(&self) -> &'static str {
        match self {
            Component3::X => "X",
            Component3::Y => "Y",
            Component3::Z => "Z",
            Component3::Magnitude => "Betrag",
        }
    }
    fn of(&self, v: V3) -> f64 {
        match self {
            Component3::X => v.x,
            Component3::Y => v.y,
            Component3::Z => v.z,
            Component3::Magnitude => v.length(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MeasureKind {
    /// a point fixed on a body (body coordinates)
    Point { comp: u64, p: V3, axis: Component3 },
    /// a joint's motion axis
    Joint { joint: u32, coord: usize },
    /// distance between two body points
    Distance { ca: u64, pa: V3, cb: u64, pb: V3 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub name: String,
    pub kind: MeasureKind,
    pub quantity: Quantity,
}

impl Measure {
    pub fn unit(&self, m: &Mechanism) -> String {
        let base = match &self.kind {
            MeasureKind::Joint { joint, coord } => m.joint(*joint).and_then(|j| j.kind.coords().get(*coord)).map(|c| c.unit()).unwrap_or("mm"),
            _ => "mm",
        };
        match self.quantity {
            Quantity::Position => base.into(),
            Quantity::Velocity => format!("{}/s", base),
            Quantity::Acceleration => format!("{}/s²", base),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub frame: usize,
    pub a: u64,
    pub b: u64,
    /// interference volume in mm³
    pub volume: f64,
}

/// The recorded motion of one analysis run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunResult {
    pub analysis: String,
    pub times: Vec<f64>,
    /// placements of the moving bodies per frame
    pub bodies: Vec<u64>,
    pub poses: Vec<Vec<Placement>>,
    /// (joint, motion axis) of each column of `coords`
    pub coord_keys: Vec<(u32, usize)>,
    /// joint motion axes per frame in user units (degrees, mm)
    pub coords: Vec<Vec<f64>>,
    pub hits: Vec<Hit>,
    /// limit stops: (frame, joint, motion axis)
    #[serde(default)]
    pub stops: Vec<(usize, u32, usize)>,
    /// why the run ended early, if it did
    pub message: Option<String>,
}

impl RunResult {
    pub fn complete(&self) -> bool {
        self.message.is_none()
    }
    pub fn pose(&self, frame: usize, body: u64) -> Option<Placement> {
        let i = self.bodies.iter().position(|b| *b == body)?;
        self.poses.get(frame)?.get(i).copied()
    }
    pub fn coord(&self, frame: usize, joint: u32, coord: usize) -> Option<f64> {
        let i = self.coord_keys.iter().position(|k| *k == (joint, coord))?;
        self.coords.get(frame)?.get(i).copied()
    }
    /// Pairs that interfere in any frame, with the largest volume.
    pub fn hit_pairs(&self) -> Vec<(u64, u64, f64, usize)> {
        let mut out: Vec<(u64, u64, f64, usize)> = vec![];
        for h in &self.hits {
            match out.iter_mut().find(|o| o.0 == h.a && o.1 == h.b) {
                Some(o) => {
                    if h.volume > o.2 {
                        o.2 = h.volume;
                        o.3 = h.frame;
                    }
                }
                None => out.push((h.a, h.b, h.volume, h.frame)),
            }
        }
        out
    }
}

/// Everything the mechanism application stores with the assembly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mechanism {
    /// components declared ground (fixed, placed by their constraints)
    #[serde(default)]
    pub ground: Vec<u64>,
    #[serde(default)]
    pub joints: Vec<Joint>,
    #[serde(default)]
    pub gears: Vec<GearPair>,
    #[serde(default)]
    pub cams: Vec<CamPair>,
    #[serde(default)]
    pub motors: Vec<Motor>,
    #[serde(default)]
    pub analyses: Vec<Analysis>,
    #[serde(default)]
    pub measures: Vec<Measure>,
    #[serde(default)]
    pub results: Vec<RunResult>,
    #[serde(default)]
    pub next_id: u32,
}

impl Mechanism {
    pub fn is_empty(&self) -> bool {
        self.joints.is_empty() && self.gears.is_empty() && self.cams.is_empty() && self.motors.is_empty() && self.analyses.is_empty() && self.measures.is_empty() && self.ground.is_empty()
    }
    pub fn new_id(&mut self) -> u32 {
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    pub fn joint(&self, id: u32) -> Option<&Joint> {
        self.joints.iter().find(|j| j.id == id)
    }
    pub fn joint_mut(&mut self, id: u32) -> Option<&mut Joint> {
        self.joints.iter_mut().find(|j| j.id == id)
    }
    pub fn result(&self, analysis: &str) -> Option<&RunResult> {
        self.results.iter().find(|r| r.analysis == analysis)
    }
    pub fn set_result(&mut self, r: RunResult) {
        self.results.retain(|o| o.analysis != r.analysis);
        self.results.push(r);
    }
    pub fn is_ground(&self, id: u64) -> bool {
        id == GROUND || self.ground.contains(&id)
    }
    /// Bodies the connections refer to, ground excluded, in first-mention order.
    pub fn moving(&self) -> Vec<u64> {
        let mut out = vec![];
        let mut add = |id: u64| {
            if !self.is_ground(id) && !out.contains(&id) {
                out.push(id);
            }
        };
        for j in self.joints.iter().filter(|j| j.enabled) {
            add(j.a);
            add(j.b);
        }
        for c in self.cams.iter().filter(|c| c.enabled) {
            add(c.cam);
            add(c.follower);
        }
        out
    }
    /// True when the mechanism places this component (its constraints are not solved).
    pub fn drives(&self, id: u64) -> bool {
        !self.is_ground(id) && (self.joints.iter().any(|j| j.enabled && (j.a == id || j.b == id)) || self.cams.iter().any(|c| c.enabled && (c.cam == id || c.follower == id)))
    }
    /// Removes a joint and whatever refers to it.
    pub fn remove_joint(&mut self, id: u32) {
        self.joints.retain(|j| j.id != id);
        self.gears.retain(|g| g.ja != id && g.jb != id);
        self.motors.retain(|m| m.joint != id);
        self.measures.retain(|m| !matches!(m.kind, MeasureKind::Joint { joint, .. } if joint == id));
        self.results.clear();
    }
    /// Removes everything referring to a deleted component.
    pub fn remove_component(&mut self, comp: u64) {
        let gone: Vec<u32> = self.joints.iter().filter(|j| j.a == comp || j.b == comp).map(|j| j.id).collect();
        for id in gone {
            self.remove_joint(id);
        }
        self.cams.retain(|c| c.cam != comp && c.follower != comp);
        self.ground.retain(|g| *g != comp);
        self.measures.retain(|m| match m.kind {
            MeasureKind::Point { comp: c, .. } => c != comp,
            MeasureKind::Distance { ca, cb, .. } => ca != comp && cb != comp,
            _ => true,
        });
        self.results.clear();
    }
    /// (joint, motion axis) of every joint motion axis, in joint order.
    pub fn coord_keys(&self) -> Vec<(u32, usize)> {
        self.joints.iter().filter(|j| j.enabled).flat_map(|j| (0..j.kind.coords().len()).map(move |c| (j.id, c))).collect()
    }
    pub fn motor_on(&self, joint: u32, coord: usize) -> Option<&Motor> {
        self.motors.iter().find(|m| m.enabled && m.joint == joint && m.coord == coord)
    }
}

// ---------------------------------------------------------------- context

/// Geometry and fixed placements the solver works with.
#[derive(Clone, Default)]
pub struct MechContext {
    /// all unsuppressed components: id → part name
    pub comps: Vec<(u64, String)>,
    pub parts: HashMap<String, Arc<RegenResult>>,
    /// current placement of every component
    pub placements: HashMap<u64, Placement>,
}

impl MechContext {
    pub fn from_asm(asm: &AssemblyData, res: &AsmResult) -> MechContext {
        let mut placements = HashMap::new();
        let mut comps = vec![];
        for c in asm.components.iter().filter(|c| !c.suppressed) {
            comps.push((c.id, c.part.clone()));
            placements.insert(c.id, res.placements.get(&c.id).copied().unwrap_or(c.placement));
        }
        MechContext { comps, parts: res.parts.clone(), placements }
    }
    pub fn placement(&self, id: u64) -> Placement {
        if id == GROUND {
            return Placement::default();
        }
        self.placements.get(&id).copied().unwrap_or_default()
    }
    fn part_of(&self, id: u64) -> Option<&Arc<RegenResult>> {
        let name = &self.comps.iter().find(|c| c.0 == id)?.1;
        self.parts.get(name)
    }
    fn centre(&self, id: u64) -> V3 {
        self.part_of(id).map(|p| if p.topo.bbox.is_empty() { V3::ZERO } else { p.topo.bbox.center() }).unwrap_or(V3::ZERO)
    }
    fn size(&self) -> f64 {
        let mut b = BBox::default();
        for (id, _) in &self.comps {
            if let Some(p) = self.part_of(*id) {
                if !p.topo.bbox.is_empty() {
                    let pl = self.placement(*id);
                    b.add(pl.point(p.topo.bbox.min));
                    b.add(pl.point(p.topo.bbox.max));
                }
            }
        }
        if b.is_empty() {
            100.0
        } else {
            b.diagonal().clamp(10.0, 1e5)
        }
    }
}

// ---------------------------------------------------------------- solver

/// Positions of the moving bodies and the unwrapped joint rotations.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub pl: Vec<Placement>,
    /// last solved value of every motion axis (internal units), keeps rotations continuous
    pub refs: HashMap<(u32, usize), f64>,
}

/// An extra equation: a motion axis held at a value (internal units).
#[derive(Clone, Copy, Debug)]
pub struct Hold {
    pub joint: u32,
    pub coord: usize,
    pub value: f64,
}

pub struct Solver<'a> {
    pub m: &'a Mechanism,
    pub bodies: Vec<u64>,
    fixed: HashMap<u64, Placement>,
    centres: Vec<V3>,
    /// characteristic length: angular residuals and rotation variables are scaled by it
    pub len: f64,
    pub tol: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SolveError {
    /// the equations could not be satisfied (locked, beyond a dead centre, or out of reach)
    NoSolution(f64),
    /// a joint held at its limit leaves the driven motion no way to continue
    Blocked(String),
}

impl std::fmt::Display for SolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SolveError::NoSolution(r) => write!(f, "keine Lage gefunden, die alle Verbindungen erfüllt (Restfehler {:.3} mm)", r),
            SolveError::Blocked(j) => write!(f, "die Bewegung ist an der Gelenkgrenze von {} blockiert", j),
        }
    }
}

fn wrap(a: f64) -> f64 {
    (a + PI).rem_euclid(2.0 * PI) - PI
}

impl<'a> Solver<'a> {
    pub fn new(m: &'a Mechanism, ctx: &MechContext) -> Solver<'a> {
        let present: Vec<u64> = ctx.comps.iter().map(|c| c.0).collect();
        let bodies: Vec<u64> = m.moving().into_iter().filter(|b| present.contains(b)).collect();
        let mut fixed: HashMap<u64, Placement> = ctx.placements.clone();
        fixed.insert(GROUND, Placement::default());
        let centres = bodies.iter().map(|b| ctx.centre(*b)).collect();
        let len = ctx.size();
        Solver { m, bodies, fixed, centres, len, tol: 1e-9 * len }
    }

    /// The start state: the bodies where they are now.
    pub fn state(&self, ctx: &MechContext) -> State {
        let pl = self.bodies.iter().map(|b| ctx.placement(*b)).collect();
        let mut st = State { pl, refs: HashMap::new() };
        let keys = self.m.coord_keys();
        for (j, c) in keys {
            if let Some(v) = self.coord_raw(&st, j, c) {
                st.refs.insert((j, c), v);
            }
        }
        st
    }

    fn place(&self, pl: &[Placement], id: u64) -> Placement {
        match self.bodies.iter().position(|b| *b == id) {
            Some(i) => pl[i],
            None => self.fixed.get(&id).copied().unwrap_or_default(),
        }
    }

    /// Joint frames in world coordinates.
    fn frames(&self, pl: &[Placement], j: &Joint) -> (JFrame, JFrame) {
        (j.fa.to_world(&self.place(pl, j.a)), j.fb.to_world(&self.place(pl, j.b)))
    }

    fn coord_raw(&self, st: &State, joint: u32, coord: usize) -> Option<f64> {
        let j = self.m.joint(joint)?;
        let c = *j.kind.coords().get(coord)?;
        let (a, b) = self.frames(&st.pl, j);
        let d = b.o - a.o;
        Some(match c {
            Coord::Rot => b.x.dot(a.y()).atan2(b.x.dot(a.x)),
            Coord::Trans => d.dot(a.z),
            Coord::TransX => d.dot(a.x),
            Coord::TransY => d.dot(a.y()),
        })
    }

    /// A motion axis' value (internal units), rotations continued from the last solve.
    pub fn coord(&self, st: &State, joint: u32, coord: usize) -> Option<f64> {
        self.coord_at(&st.pl, &st.refs, joint, coord)
    }

    fn coord_at(&self, pl: &[Placement], refs: &HashMap<(u32, usize), f64>, joint: u32, coord: usize) -> Option<f64> {
        let j = self.m.joint(joint)?;
        let c = *j.kind.coords().get(coord)?;
        let (a, b) = self.frames(pl, j);
        let d = b.o - a.o;
        Some(match c {
            Coord::Rot => {
                let raw = b.x.dot(a.y()).atan2(b.x.dot(a.x));
                let r = refs.get(&(joint, coord)).copied().unwrap_or(0.0);
                r + wrap(raw - r)
            }
            Coord::Trans => d.dot(a.z),
            Coord::TransX => d.dot(a.x),
            Coord::TransY => d.dot(a.y()),
        })
    }

    fn coord_scale(&self, joint: u32, coord: usize) -> f64 {
        let rot = self.m.joint(joint).and_then(|j| j.kind.coords().get(coord)).is_some_and(|c| c.is_rot());
        if rot {
            self.len
        } else {
            1.0
        }
    }

    /// All residuals (mm): joints, gears, cams, then the held motion axes.
    fn residuals(&self, pl: &[Placement], refs: &HashMap<(u32, usize), f64>, holds: &[Hold], out: &mut Vec<f64>) {
        out.clear();
        let l = self.len;
        for j in self.m.joints.iter().filter(|j| j.enabled) {
            if !self.involved(j.a) || !self.involved(j.b) || !(self.bodies.contains(&j.a) || self.bodies.contains(&j.b)) {
                continue;
            }
            let (a, b) = self.frames(pl, j);
            let d = b.o - a.o;
            let ay = a.y();
            let point = |out: &mut Vec<f64>| out.extend([d.x, d.y, d.z]);
            let parallel = |out: &mut Vec<f64>| out.extend([b.z.dot(a.x) * l, b.z.dot(ay) * l]);
            let lock = |out: &mut Vec<f64>| out.push(b.x.dot(ay) * l);
            match j.kind {
                JointKind::Pin => {
                    point(out);
                    parallel(out);
                }
                JointKind::Slider => {
                    parallel(out);
                    lock(out);
                    out.extend([d.dot(a.x), d.dot(ay)]);
                }
                JointKind::Cylinder => {
                    parallel(out);
                    out.extend([d.dot(a.x), d.dot(ay)]);
                }
                JointKind::Ball => point(out),
                JointKind::Rigid => {
                    point(out);
                    parallel(out);
                    lock(out);
                }
                JointKind::Planar => {
                    parallel(out);
                    out.push(d.dot(a.z));
                }
            }
        }
        for g in self.m.gears.iter().filter(|g| g.enabled) {
            let (Some(ja), Some(jb)) = (self.m.joint(g.ja), self.m.joint(g.jb)) else { continue };
            let (Some(qa), Some(qb)) = (self.coord_at(pl, refs, g.ja, gear_coord(ja)), self.coord_at(pl, refs, g.jb, gear_coord(jb))) else { continue };
            let ka = if ja.kind.coords()[gear_coord(ja)].is_rot() { g.ra } else { 1.0 };
            let kb = if jb.kind.coords()[gear_coord(jb)].is_rot() { g.rb } else { 1.0 };
            let s = if g.internal { -1.0 } else { 1.0 };
            out.push(ka * qa + s * kb * qb);
        }
        for c in self.m.cams.iter().filter(|c| c.enabled && (self.bodies.contains(&c.cam) || self.bodies.contains(&c.follower))) {
            let f = c.frame.to_world(&self.place(pl, c.cam));
            let p = self.place(pl, c.follower).point(c.point) - f.o;
            let (u, v) = (p.dot(f.x), p.dot(f.y()));
            let rho = (u * u + v * v).sqrt();
            out.push(rho - c.profile.pitch_radius(v.atan2(u), c.roller));
        }
        for h in holds {
            if let Some(q) = self.coord_at(pl, refs, h.joint, h.coord) {
                out.push((q - h.value) * self.coord_scale(h.joint, h.coord));
            }
        }
    }

    fn involved(&self, id: u64) -> bool {
        self.bodies.contains(&id) || self.fixed.contains_key(&id)
    }

    /// Moves body `i` by `d` (3 translations in mm, 3 rotations scaled by `len`, about its centre).
    fn apply(&self, pl: &mut [Placement], d: &[f64], alpha: f64) {
        for (i, p) in pl.iter_mut().enumerate() {
            let t = V3::new(d[6 * i], d[6 * i + 1], d[6 * i + 2]) * alpha;
            let w = V3::new(d[6 * i + 3], d[6 * i + 4], d[6 * i + 5]) * (alpha / self.len);
            let c = p.point(self.centres[i]);
            let q = DQuat::from_scaled_axis(w);
            p.rot = (q * p.rot).normalize();
            p.pos = c + q * (p.pos - c) + t;
        }
    }

    fn jacobian(&self, pl: &[Placement], refs: &HashMap<(u32, usize), f64>, holds: &[Hold], r0: &[f64]) -> Vec<Vec<f64>> {
        let n = 6 * pl.len();
        let h = 1e-7 * self.len;
        let mut jt = vec![vec![0.0; r0.len()]; n];
        let mut d = vec![0.0; n];
        let mut r = vec![];
        let mut work = pl.to_vec();
        for k in 0..n {
            work.copy_from_slice(pl);
            d[k] = h;
            self.apply(&mut work, &d, 1.0);
            d[k] = 0.0;
            self.residuals(&work, refs, holds, &mut r);
            for (e, (a, b)) in r.iter().zip(r0).enumerate() {
                jt[k][e] = (a - b) / h;
            }
        }
        jt
    }

    /// Newton iteration with the minimum-norm step δ = −Jᵀ(JJᵀ + λI)⁻¹r: from the current
    /// positions, the nearest solution of all connections and held axes.
    pub fn solve(&self, st: &mut State, holds: &[Hold]) -> Result<(), SolveError> {
        let mut r = vec![];
        let mut pl = st.pl.clone();
        let mut rt = vec![];
        for _ in 0..60 {
            self.residuals(&pl, &st.refs, holds, &mut r);
            let norm = r.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            if norm < self.tol || pl.is_empty() {
                if norm >= self.tol {
                    return Err(SolveError::NoSolution(norm));
                }
                st.pl = pl;
                self.update_refs(st);
                return Ok(());
            }
            let jt = self.jacobian(&pl, &st.refs, holds, &r);
            let m = r.len();
            // JJᵀ
            let mut a = vec![vec![0.0; m]; m];
            for col in &jt {
                for i in 0..m {
                    if col[i] == 0.0 {
                        continue;
                    }
                    for k in 0..m {
                        a[i][k] += col[i] * col[k];
                    }
                }
            }
            let diag = (0..m).fold(0.0f64, |x, i| x.max(a[i][i]));
            let lambda = diag * 1e-9 + 1e-14;
            for (i, row) in a.iter_mut().enumerate() {
                row[i] += lambda;
            }
            let Some(y) = gauss(a, r.clone()) else { return Err(SolveError::NoSolution(norm)) };
            let step: Vec<f64> = jt.iter().map(|col| -col.iter().zip(&y).map(|(c, v)| c * v).sum::<f64>()).collect();
            let mut alpha = 1.0;
            let mut accepted = false;
            for _ in 0..12 {
                let mut trial = pl.clone();
                self.apply(&mut trial, &step, alpha);
                self.residuals(&trial, &st.refs, holds, &mut rt);
                let n2 = rt.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                if n2 < norm {
                    pl = trial;
                    accepted = true;
                    break;
                }
                alpha *= 0.5;
            }
            if !accepted {
                return Err(SolveError::NoSolution(norm));
            }
        }
        self.residuals(&pl, &st.refs, holds, &mut r);
        Err(SolveError::NoSolution(r.iter().fold(0.0f64, |m, v| m.max(v.abs()))))
    }

    fn update_refs(&self, st: &mut State) {
        for (j, c) in self.m.coord_keys() {
            if let Some(v) = self.coord(st, j, c) {
                st.refs.insert((j, c), v);
            }
        }
    }

    /// Solves with joint limits: an axis beyond its limit is held at the limit (a motor on that
    /// axis stalls). Returns the axes stopped at a limit.
    pub fn solve_limited(&self, st: &mut State, drivers: &[Hold]) -> Result<Vec<(u32, usize)>, SolveError> {
        let start = st.clone();
        let mut locks: Vec<Hold> = vec![];
        for _ in 0..10 {
            let holds: Vec<Hold> = drivers.iter().filter(|d| !locks.iter().any(|l| l.joint == d.joint && l.coord == d.coord)).copied().chain(locks.iter().copied()).collect();
            *st = start.clone();
            if let Err(e) = self.solve(st, &holds) {
                *st = start.clone();
                return Err(match locks.first() {
                    Some(l) => SolveError::Blocked(self.m.joint(l.joint).map(|j| j.name.clone()).unwrap_or_default()),
                    None => e,
                });
            }
            let mut more = false;
            for j in self.m.joints.iter().filter(|j| j.enabled) {
                for (ci, c) in j.kind.coords().iter().enumerate() {
                    let Some([lo, hi]) = j.limit(ci) else { continue };
                    if locks.iter().any(|l| l.joint == j.id && l.coord == ci) {
                        continue;
                    }
                    let Some(v) = self.coord(st, j.id, ci) else { continue };
                    let (lo, hi) = (c.to_int(lo), c.to_int(hi));
                    let eps = if c.is_rot() { 1e-7 } else { 1e-6 };
                    if v < lo - eps || v > hi + eps {
                        locks.push(Hold { joint: j.id, coord: ci, value: if v < lo { lo } else { hi } });
                        more = true;
                    }
                }
            }
            if !more {
                return Ok(locks.iter().map(|l| (l.joint, l.coord)).collect());
            }
        }
        Err(SolveError::NoSolution(f64::INFINITY))
    }

    /// Degrees of freedom left by the connections (motors not counted).
    pub fn dof(&self, st: &State) -> usize {
        let mut r = vec![];
        self.residuals(&st.pl, &st.refs, &[], &mut r);
        if st.pl.is_empty() {
            return 0;
        }
        let jt = self.jacobian(&st.pl, &st.refs, &[], &r);
        6 * st.pl.len() - rank(&jt, 1e-6)
    }

    /// Drags a point of a moving body towards a world position along the free motion.
    pub fn drag(&self, st: &mut State, body: u64, local: V3, target: V3, drivers: &[Hold]) -> Result<Vec<(u32, usize)>, SolveError> {
        let Some(bi) = self.bodies.iter().position(|b| *b == body) else { return Ok(vec![]) };
        let n = 6 * st.pl.len();
        let w = 1e3;
        let mut pl = st.pl.clone();
        let mut r = vec![];
        for _ in 0..8 {
            self.residuals(&pl, &st.refs, drivers, &mut r);
            let p = pl[bi].point(local);
            let e = p - target;
            if e.length() < 1e-6 * self.len {
                break;
            }
            let mut rows = r.clone();
            rows.extend([e.x, e.y, e.z]);
            // Jacobian of the drag rows by differences, too
            let h = 1e-7 * self.len;
            let mut jt = self.jacobian(&pl, &st.refs, drivers, &r);
            let mut d = vec![0.0; n];
            for (k, col) in jt.iter_mut().enumerate() {
                let mut work = pl.clone();
                d[k] = h;
                self.apply(&mut work, &d, 1.0);
                d[k] = 0.0;
                let de = (work[bi].point(local) - p) / h;
                col.extend([de.x, de.y, de.z]);
            }
            let m = r.len();
            // weighted normal equations (JᵀWJ + μI) δ = −JᵀW r
            let mut a = vec![vec![0.0; n]; n];
            let mut b = vec![0.0; n];
            for i in 0..n {
                for k in 0..n {
                    a[i][k] = jt[i].iter().zip(&jt[k]).enumerate().map(|(e, (x, y))| x * y * if e < m { w } else { 1.0 }).sum();
                }
                b[i] = -jt[i].iter().zip(&rows).enumerate().map(|(e, (x, y))| x * y * if e < m { w } else { 1.0 }).sum::<f64>();
            }
            let diag = (0..n).fold(0.0f64, |x, i| x.max(a[i][i]));
            for (i, row) in a.iter_mut().enumerate() {
                row[i] += diag * 1e-6 + 1e-12;
            }
            let Some(step) = gauss(a, b) else { break };
            self.apply(&mut pl, &step, 1.0);
        }
        let keep = st.clone();
        st.pl = pl;
        match self.solve_limited(st, drivers) {
            Ok(v) => Ok(v),
            Err(e) => {
                *st = keep;
                Err(e)
            }
        }
    }

    /// Sets one motion axis (internal units), the rest following along their free motion.
    pub fn set_coord(&self, st: &mut State, joint: u32, coord: usize, value: f64) -> Result<Vec<(u32, usize)>, SolveError> {
        let keep = st.clone();
        let cur = self.coord(st, joint, coord).unwrap_or(value);
        // small steps keep rotations on their branch
        let rot = self.coord_scale(joint, coord) > 1.0;
        let max = if rot { 10f64.to_radians() } else { self.len * 0.05 };
        let n = ((value - cur).abs() / max).ceil().max(1.0) as usize;
        let mut stops = vec![];
        for k in 1..=n {
            let v = cur + (value - cur) * k as f64 / n as f64;
            match self.solve_limited(st, &[Hold { joint, coord, value: v }]) {
                Ok(s) => stops = s,
                Err(e) => {
                    *st = keep;
                    return Err(e);
                }
            }
            if !stops.is_empty() {
                break;
            }
        }
        Ok(stops)
    }
}

/// The motion axis a gear pair drives: the rotation of a pin/cylinder, the translation of a slider.
pub fn gear_coord(j: &Joint) -> usize {
    j.kind.coords().iter().position(|c| c.is_rot()).unwrap_or(0)
}

/// Gaussian elimination with partial pivoting.
fn gauss(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for c in 0..n {
        let p = (c..n).max_by(|&i, &k| a[i][c].abs().total_cmp(&a[k][c].abs()))?;
        if a[p][c].abs() < 1e-300 {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        for i in c + 1..n {
            let f = a[i][c] / a[c][c];
            if f == 0.0 {
                continue;
            }
            for k in c..n {
                a[i][k] -= f * a[c][k];
            }
            b[i] -= f * b[c];
        }
    }
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let s: f64 = (i + 1..n).map(|k| a[i][k] * x[k]).sum();
        x[i] = (b[i] - s) / a[i][i];
    }
    Some(x)
}

/// Rank of a matrix given by its columns.
fn rank(cols: &[Vec<f64>], rel: f64) -> usize {
    let mut a: Vec<Vec<f64>> = cols.to_vec();
    let rows = a.first().map(|c| c.len()).unwrap_or(0);
    let scale = a.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-300);
    let mut rank = 0;
    let mut row = 0;
    for c in 0..a.len() {
        if row >= rows {
            break;
        }
        // pivot over the remaining columns for robustness
        let (pc, pr, pv) = (c..a.len()).flat_map(|cc| (row..rows).map(move |rr| (cc, rr))).map(|(cc, rr)| (cc, rr, a[cc][rr].abs())).fold((c, row, 0.0), |m, x| if x.2 > m.2 { x } else { m });
        if pv < rel * scale {
            break;
        }
        a.swap(c, pc);
        for col in a.iter_mut() {
            col.swap(row, pr);
        }
        for cc in c + 1..a.len() {
            let f = a[cc][row] / a[c][row];
            if f != 0.0 {
                for rr in row..rows {
                    let v = a[c][rr];
                    a[cc][rr] -= f * v;
                }
            }
        }
        rank += 1;
        row += 1;
    }
    rank
}

// ---------------------------------------------------------------- analysis

/// Motor targets at time `t` (internal units); `start` holds the axes' values at the start.
pub fn drivers_at(m: &Mechanism, an: &Analysis, t: f64, start: &HashMap<(u32, usize), f64>) -> Vec<Hold> {
    let mut out = vec![];
    for mo in m.motors.iter().filter(|mo| mo.enabled && (an.motors.is_empty() || an.motors.contains(&mo.id))) {
        let Some(j) = m.joint(mo.joint).filter(|j| j.enabled) else { continue };
        let Some(c) = j.kind.coords().get(mo.coord) else { continue };
        let rel = t - an.start;
        let v = match mo.mode {
            MotorMode::Position => c.to_int(mo.profile.value(rel)),
            MotorMode::Velocity => start.get(&(mo.joint, mo.coord)).copied().unwrap_or(0.0) + c.to_int(mo.profile.integral(rel)),
        };
        out.push(Hold { joint: mo.joint, coord: mo.coord, value: v });
    }
    out
}

/// Body geometry for the interference check, in body coordinates.
pub struct Shapes {
    pub ids: Vec<u64>,
    polys: Vec<Arc<Vec<CPolygon>>>,
    boxes: Vec<BBox>,
    volumes: Vec<f64>,
}

impl Shapes {
    pub fn new(ctx: &MechContext) -> Shapes {
        let mut s = Shapes { ids: vec![], polys: vec![], boxes: vec![], volumes: vec![] };
        for (id, part) in &ctx.comps {
            let Some(r) = ctx.parts.get(part) else { continue };
            if r.polys.is_empty() {
                continue;
            }
            s.ids.push(*id);
            s.boxes.push(csg::bbox(&r.polys));
            s.volumes.push(csg::signed_volume(&r.polys).abs());
            s.polys.push(Arc::new(r.polys.clone()));
        }
        s
    }

    fn world_box(&self, i: usize, pl: &Placement) -> BBox {
        let (mn, mx) = (self.boxes[i].min, self.boxes[i].max);
        let mut b = BBox::default();
        for k in 0..8 {
            b.add(pl.point(V3::new(if k & 1 == 0 { mn.x } else { mx.x }, if k & 2 == 0 { mn.y } else { mx.y }, if k & 4 == 0 { mn.z } else { mx.z })));
        }
        b
    }

    /// Interfering pairs (with at least one moving body) at the given placements.
    pub fn check(&self, m: &Mechanism, moving: &[u64], placements: &HashMap<u64, Placement>, mode: InterfMode) -> Vec<(u64, u64, f64)> {
        if mode == InterfMode::None {
            return vec![];
        }
        let pl = |id: u64| placements.get(&id).copied().unwrap_or_default();
        let connected = |a: u64, b: u64| {
            m.joints.iter().any(|j| j.enabled && ((j.a == a && j.b == b) || (j.a == b && j.b == a))) || m.cams.iter().any(|c| c.enabled && ((c.cam == a && c.follower == b) || (c.cam == b && c.follower == a)))
        };
        let boxes: Vec<BBox> = (0..self.ids.len()).map(|i| self.world_box(i, &pl(self.ids[i]))).collect();
        let mut out = vec![];
        for i in 0..self.ids.len() {
            for k in i + 1..self.ids.len() {
                let (a, b) = (self.ids[i], self.ids[k]);
                if !moving.contains(&a) && !moving.contains(&b) {
                    continue;
                }
                if mode == InterfMode::Unconnected && connected(a, b) {
                    continue;
                }
                let (ba, bb) = (&boxes[i], &boxes[k]);
                let overlap = ba.min.x < bb.max.x && bb.min.x < ba.max.x && ba.min.y < bb.max.y && bb.min.y < ba.max.y && ba.min.z < bb.max.z && bb.min.z < ba.max.z;
                if !overlap {
                    continue;
                }
                let (xa, xb) = (pl(a).xform(), pl(b).xform());
                let pa: Vec<CPolygon> = self.polys[i].iter().map(|p| p.transformed(&xa)).collect();
                let pb: Vec<CPolygon> = self.polys[k].iter().map(|p| p.transformed(&xb)).collect();
                let v = csg::signed_volume(&csg::intersect(&pa, &pb));
                let scale = self.volumes[i].min(self.volumes[k]);
                if v > (scale * 1e-6).max(1e-3) {
                    out.push((a, b, v));
                }
            }
        }
        out
    }
}

/// Runs a kinematic analysis: steps time, drives the motors, solves positions (with limits),
/// checks interference and records every frame. `progress` gets the fraction done and returns
/// false to cancel.
pub fn run(m: &Mechanism, an: &Analysis, ctx: &MechContext, mut progress: impl FnMut(f64) -> bool) -> RunResult {
    let solver = Solver::new(m, ctx);
    let shapes = if an.interference == InterfMode::None { None } else { Some(Shapes::new(ctx)) };
    let mut st = solver.state(ctx);
    let keys = m.coord_keys();
    let start: HashMap<(u32, usize), f64> = keys.iter().filter_map(|&(j, c)| solver.coord(&st, j, c).map(|v| ((j, c), v))).collect();
    let mut res = RunResult { analysis: an.name.clone(), bodies: solver.bodies.clone(), coord_keys: keys.clone(), ..Default::default() };
    let n = an.frames();
    let dt = (an.end - an.start) / n as f64;
    let mut prev = drivers_at(m, an, an.start, &start);
    let mut placements = ctx.placements.clone();
    for f in 0..=n {
        let t = an.start + dt * f as f64;
        let target = drivers_at(m, an, t, &start);
        // sub-steps keep each step small enough to stay on the motion branch
        let mut sub = 1usize;
        for (a, b) in target.iter().zip(&prev) {
            let lim = if solver.coord_scale(a.joint, a.coord) > 1.0 { 8f64.to_radians() } else { solver.len * 0.04 };
            sub = sub.max(((a.value - b.value).abs() / lim).ceil() as usize);
        }
        let sub = sub.min(200);
        let mut stops = vec![];
        let mut failed = None;
        for s in 1..=sub {
            let w = s as f64 / sub as f64;
            let holds: Vec<Hold> = target.iter().zip(&prev).map(|(a, b)| Hold { value: b.value + (a.value - b.value) * w, ..*a }).collect();
            match solver.solve_limited(&mut st, if f == 0 { &target } else { &holds }) {
                Ok(s) => stops = s,
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
            if f == 0 {
                break;
            }
        }
        if let Some(e) = failed {
            res.message = Some(format!("Analyse bei t = {:.3} s angehalten: {}", t, e));
            break;
        }
        prev = target;
        for (j, c) in &stops {
            res.stops.push((f, *j, *c));
        }
        res.times.push(t);
        res.poses.push(st.pl.clone());
        res.coords.push(keys.iter().map(|&(j, c)| solver.coord(&st, j, c).map(|v| m.joint(j).unwrap().kind.coords()[c].to_user(v)).unwrap_or(0.0)).collect());
        if let Some(sh) = &shapes {
            for (i, b) in solver.bodies.iter().enumerate() {
                placements.insert(*b, st.pl[i]);
            }
            for (a, b, v) in sh.check(m, &solver.bodies, &placements, an.interference) {
                res.hits.push(Hit { frame: f, a, b, volume: v });
            }
        }
        if !progress((f + 1) as f64 / (n + 1) as f64) {
            res.message = Some(format!("Analyse bei t = {:.3} s abgebrochen.", t));
            break;
        }
    }
    res
}

/// Values of a measure over a run: (time, value) in user units.
pub fn series(_m: &Mechanism, me: &Measure, r: &RunResult, ctx: &MechContext) -> Vec<[f64; 2]> {
    let n = r.times.len();
    let pos_of = |f: usize, id: u64| -> Placement { r.pose(f, id).unwrap_or_else(|| ctx.placement(id)) };
    // position (scalar) or point (vector) per frame
    let pts: Vec<V3> = match &me.kind {
        MeasureKind::Point { comp, p, .. } => (0..n).map(|f| pos_of(f, *comp).point(*p)).collect(),
        MeasureKind::Distance { ca, pa, cb, pb } => (0..n).map(|f| V3::new((pos_of(f, *cb).point(*pb) - pos_of(f, *ca).point(*pa)).length(), 0.0, 0.0)).collect(),
        MeasureKind::Joint { joint, coord } => (0..n).map(|f| V3::new(r.coord(f, *joint, *coord).unwrap_or(0.0), 0.0, 0.0)).collect(),
    };
    let comp = match &me.kind {
        MeasureKind::Point { axis, .. } => *axis,
        _ => Component3::X,
    };
    let deriv = |v: &[V3]| -> Vec<V3> {
        (0..v.len())
            .map(|i| {
                if v.len() < 2 {
                    return V3::ZERO;
                }
                let (a, b) = if i == 0 {
                    (0, 1)
                } else if i == v.len() - 1 {
                    (i - 1, i)
                } else {
                    (i - 1, i + 1)
                };
                let dt = r.times[b] - r.times[a];
                if dt.abs() < 1e-12 {
                    V3::ZERO
                } else {
                    (v[b] - v[a]) / dt
                }
            })
            .collect()
    };
    let vals: Vec<V3> = match me.quantity {
        Quantity::Position => pts,
        Quantity::Velocity => deriv(&pts),
        Quantity::Acceleration => {
            // second central difference (exact for parabolas on a uniform grid)
            (0..n)
                .map(|i| {
                    if n < 3 {
                        return V3::ZERO;
                    }
                    let i = i.clamp(1, n - 2);
                    let h = (r.times[i + 1] - r.times[i - 1]) * 0.5;
                    (pts[i + 1] - pts[i] * 2.0 + pts[i - 1]) / (h * h).max(1e-24)
                })
                .collect()
        }
    };
    let scalar = matches!(me.kind, MeasureKind::Point { .. });
    r.times.iter().zip(vals).map(|(t, v)| [*t, if scalar { comp.of(v) } else if comp == Component3::Magnitude { v.x.abs() } else { v.x }]).collect()
}

/// Cam outline from a part: the outermost radius of the part's section in the frame's plane,
/// sampled at `n` angles (for `CamProfile::Polar`).
pub fn profile_from_part(polys: &[CPolygon], frame: &JFrame, n: usize) -> Vec<f64> {
    let y = frame.y();
    // section segments in frame coordinates
    let mut segs: Vec<(V2, V2)> = vec![];
    for p in polys {
        let h: Vec<f64> = p.v.iter().map(|q| (q.p - frame.o).dot(frame.z)).collect();
        let mut pts = vec![];
        for i in 0..p.v.len() {
            let k = (i + 1) % p.v.len();
            if (h[i] > 0.0) != (h[k] > 0.0) {
                let t = h[i] / (h[i] - h[k]);
                let q = p.v[i].p + (p.v[k].p - p.v[i].p) * t - frame.o;
                pts.push(V2::new(q.dot(frame.x), q.dot(y)));
            }
        }
        if pts.len() >= 2 {
            segs.push((pts[0], pts[1]));
        }
    }
    (0..n)
        .map(|i| {
            let a = 2.0 * PI * i as f64 / n as f64;
            let d = V2::new(a.cos(), a.sin());
            let mut best = 0.0f64;
            for (p, q) in &segs {
                // ray from the origin along d against segment p→q
                let e = *q - *p;
                let den = d.x * e.y - d.y * e.x;
                if den.abs() < 1e-14 {
                    continue;
                }
                let t = (p.x * e.y - p.y * e.x) / den;
                let u = (p.x * d.y - p.y * d.x) / den;
                if t > 0.0 && (-1e-9..=1.0 + 1e-9).contains(&u) {
                    best = best.max(t);
                }
            }
            best
        })
        .collect()
}

/// Placements of every component at one frame of a run (others as in `ctx`).
pub fn frame_placements(r: &RunResult, frame: usize, ctx: &MechContext) -> HashMap<u64, Placement> {
    let mut out = ctx.placements.clone();
    if let Some(p) = r.poses.get(frame) {
        for (b, pl) in r.bodies.iter().zip(p) {
            out.insert(*b, *pl);
        }
    }
    out
}

/// One line describing a joint for lists and tool tips.
pub fn joint_summary(m: &Mechanism, j: &Joint, name: &dyn Fn(u64) -> String) -> String {
    let _ = m;
    format!("{} ({}): {} – {}", j.name, j.kind.name(), name(j.a), name(j.b))
}
