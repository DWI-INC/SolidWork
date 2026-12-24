//! Persistent parametric part model: features, references, parameters and relations.

use super::expr::{self, Vars};
use crate::kernel::math::*;
pub use crate::kernel::topology::{EdgeRef, FaceRef};
use crate::sketch::sketch::Sketch;
use serde::{Deserialize, Serialize};

/// A dimension: literal number or expression of parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dim(pub String);

impl Dim {
    pub fn v(x: f64) -> Dim {
        Dim(fmt_num(x, 6))
    }
    pub fn eval(&self, vars: &Vars) -> Result<f64, String> {
        match self.0.trim().parse::<f64>() {
            Ok(v) => Ok(v),
            Err(_) => expr::eval(&self.0, vars),
        }
    }
    pub fn value(&self, vars: &Vars, fallback: f64) -> f64 {
        self.eval(vars).unwrap_or(fallback)
    }

    /// Commit a calculator expression as a number, keeping parameter-based formulas intact.
    pub fn calculate(&mut self) -> bool {
        if self.0.trim().parse::<f64>().is_ok() {
            return false;
        }
        let Ok(value) = expr::eval(&self.0, &Vars::new()) else { return false };
        self.0 = value.to_string();
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PlaneRef {
    Datum(u64),
    Face(FaceRef),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum AxisRef {
    Axis(u64),
    WorldX,
    WorldY,
    WorldZ,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DepthType {
    Blind,
    Symmetric,
    ThroughAll,
    ToNext,
    ToSelected,
    /// Durch bis: up to a selected face (planar or cylindrical) of the part, `until_face`
    ThroughUntil,
}

impl DepthType {
    pub fn label(self) -> &'static str {
        match self {
            DepthType::Blind => "Variabel",
            DepthType::Symmetric => "Symmetrisch",
            DepthType::ThroughAll => "Durch alle",
            DepthType::ToNext => "Bis zur nächsten",
            DepthType::ToSelected => "Bis zur ausgewählten",
            DepthType::ThroughUntil => "Durch bis",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side2 {
    None,
    Blind,
    ThroughAll,
    /// Bis zur nächsten Fläche entgegen der Profilrichtung
    ToNext,
    /// Bis zu `to_ref2` (Ebene / ebene Fläche) oder `to_point2` (Bezugspunkt)
    ToSelected,
}

impl Side2 {
    pub const ALL: [Side2; 5] = [Side2::None, Side2::Blind, Side2::ToNext, Side2::ThroughAll, Side2::ToSelected];
    pub fn label(self) -> &'static str {
        match self {
            Side2::None => "Keine",
            Side2::Blind => "Variabel",
            Side2::ThroughAll => "Durch alle",
            Side2::ToNext => "Bis zur nächsten",
            Side2::ToSelected => "Bis zur ausgewählten",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaneKind {
    Front,
    Top,
    Right,
    Offset,
    Angle,
    /// Mittelebene: halfway between two parallel planes; for planes that are not parallel the
    /// plane bisecting their angle (Winkelhalbierende 1, or 2 with `flip`)
    Midplane,
    /// Durch drei Bezugspunkte (`points`)
    ThreePoints,
    /// Normal zur Achse `axis`, durch den Bezugspunkt `points[0]` (or the axis point)
    NormalToAxis,
    /// Parallel zu `reference`, durch den Bezugspunkt `points[0]`
    ParallelThroughPoint,
    /// Tangential an die Zylinderfläche `face`, parallel zu `reference` (die Seite, auf die die
    /// Normale von `reference` zeigt; `flip` nimmt die andere Seite)
    Tangent,
}

impl PlaneKind {
    /// The kinds a user creates in the Bezugsebene dialog, with their labels.
    pub const USER: [(PlaneKind, &'static str); 7] = [
        (PlaneKind::Offset, "Versatz"),
        (PlaneKind::Angle, "Durch Achse (Winkel)"),
        (PlaneKind::Midplane, "Mittelebene"),
        (PlaneKind::ThreePoints, "Durch drei Punkte"),
        (PlaneKind::NormalToAxis, "Normal zur Achse"),
        (PlaneKind::ParallelThroughPoint, "Parallel durch Punkt"),
        (PlaneKind::Tangent, "Tangential an Zylinder"),
    ];
    pub fn label(self) -> &'static str {
        Self::USER.iter().find(|k| k.0 == self).map(|k| k.1).unwrap_or("Standard")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatumPlaneDef {
    pub kind: PlaneKind,
    pub reference: Option<PlaneRef>,
    pub offset: Dim,
    pub axis: Option<AxisRef>,
    pub angle: Dim,
    pub flip: bool,
    /// Second plane of a Mittelebene
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference2: Option<PlaneRef>,
    /// Datum points (feature ids): three for ThreePoints, one for the point-based kinds
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<u64>,
    /// Cylinder of a tangent plane
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<FaceRef>,
}

impl DatumPlaneDef {
    pub fn builtin(kind: PlaneKind) -> Self {
        DatumPlaneDef { kind, reference: None, offset: Dim::v(50.0), axis: None, angle: Dim::v(45.0), flip: false, reference2: None, points: vec![], face: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AxisKind {
    TwoPlanes,
    World,
    Normal,
    /// Durch zwei Bezugspunkte (`points`)
    TwoPoints,
    /// Entlang einer geraden Kante, oder die Achse einer kreisförmigen Kante (`edge`)
    Edge,
    /// Achse einer Zylinder- oder Kegelfläche (`face`)
    Surface,
}

impl AxisKind {
    pub const USER: [(AxisKind, &'static str); 6] = [
        (AxisKind::TwoPlanes, "Schnitt zweier Ebenen"),
        (AxisKind::World, "Koordinatensystemachse"),
        (AxisKind::Normal, "Senkrecht zur Ebene"),
        (AxisKind::TwoPoints, "Durch zwei Punkte"),
        (AxisKind::Edge, "Durch Kante"),
        (AxisKind::Surface, "Zylinder-/Kegelachse"),
    ];
    pub fn label(self) -> &'static str {
        Self::USER.iter().find(|k| k.0 == self).map(|k| k.1).unwrap_or("")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatumAxisDef {
    pub kind: AxisKind,
    pub p1: Option<PlaneRef>,
    pub p2: Option<PlaneRef>,
    pub world: u8,
    pub x: Dim,
    pub y: Dim,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<EdgeRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<FaceRef>,
}

impl DatumAxisDef {
    pub fn new(kind: AxisKind) -> DatumAxisDef {
        DatumAxisDef { kind, p1: None, p2: None, world: 1, x: Dim::v(0.0), y: Dim::v(0.0), points: vec![], edge: None, face: None }
    }
}

/// How a datum point is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PointKind {
    /// Versatz von einem Koordinatensystem (`csys`, BASIS when None) in `coord` coordinates
    #[default]
    Offset,
    /// Auf einer Kante: at `ratio` of its length (or at length `ratio` with `by_length`), from
    /// its start (or its end with `from_end`)
    OnEdge,
    /// Schnitt der Achse `axis` mit der Ebene `plane`
    AxisPlane,
}

impl PointKind {
    pub const ALL: [(PointKind, &'static str); 3] = [(PointKind::Offset, "Versatz Koordinatensystem"), (PointKind::OnEdge, "Auf Kante"), (PointKind::AxisPlane, "Schnitt Achse/Ebene")];
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|k| k.0 == self).map(|k| k.1).unwrap_or("")
    }
}

/// Coordinates of an offset datum point: x, y, z; or radius, θ (°, in the XY plane from X), z;
/// or radius, θ, φ (°, from the Z axis).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CoordType {
    #[default]
    Cartesian,
    Cylindrical,
    Spherical,
}

impl CoordType {
    pub const ALL: [(CoordType, &'static str); 3] = [(CoordType::Cartesian, "Kartesisch"), (CoordType::Cylindrical, "Zylindrisch"), (CoordType::Spherical, "Sphärisch")];
    /// Labels of the three values.
    pub fn names(self) -> [&'static str; 3] {
        match self {
            CoordType::Cartesian => ["X", "Y", "Z"],
            CoordType::Cylindrical => ["Radius", "θ (°)", "Z"],
            CoordType::Spherical => ["Radius", "θ (°)", "φ (°)"],
        }
    }
    /// Local cartesian coordinates of the three values.
    pub fn to_cartesian(self, a: f64, b: f64, c: f64) -> V3 {
        match self {
            CoordType::Cartesian => V3::new(a, b, c),
            CoordType::Cylindrical => {
                let t = b.to_radians();
                V3::new(a * t.cos(), a * t.sin(), c)
            }
            CoordType::Spherical => {
                let (t, f) = (b.to_radians(), c.to_radians());
                V3::new(a * f.sin() * t.cos(), a * f.sin() * t.sin(), a * f.cos())
            }
        }
    }
}

fn half() -> Dim {
    Dim::v(0.5)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatumPointDef {
    pub x: Dim,
    pub y: Dim,
    pub z: Dim,
    #[serde(default)]
    pub kind: PointKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csys: Option<u64>,
    #[serde(default)]
    pub coord: CoordType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<EdgeRef>,
    #[serde(default = "half")]
    pub ratio: Dim,
    #[serde(default)]
    pub by_length: bool,
    #[serde(default)]
    pub from_end: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<AxisRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plane: Option<PlaneRef>,
}

impl DatumPointDef {
    /// A point at x, y, z of BASIS.
    pub fn xyz(x: f64, y: f64, z: f64) -> DatumPointDef {
        DatumPointDef {
            x: Dim::v(x),
            y: Dim::v(y),
            z: Dim::v(z),
            kind: PointKind::Offset,
            csys: None,
            coord: CoordType::Cartesian,
            edge: None,
            ratio: half(),
            by_length: false,
            from_end: false,
            axis: None,
            plane: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SketchDef {
    pub plane: Option<PlaneRef>,
    pub sketch: Sketch,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeDef {
    pub plane: Option<PlaneRef>,
    pub sketch: Sketch,
    pub depth_type: DepthType,
    pub depth: Dim,
    pub side2: Side2,
    pub depth2: Dim,
    pub flip: bool,
    pub remove: bool,
    pub taper: Dim,
    pub thin: bool,
    pub thickness: Dim,
    /// End reference for the "To Selected" depth option.
    #[serde(default)]
    pub to_ref: Option<PlaneRef>,
    /// "To Selected" up to a datum point instead: the end lies in the plane through the point
    /// parallel to the sketch plane
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_point: Option<u64>,
    /// Side 2 "To Selected": a plane / planar face, or a datum point
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ref2: Option<PlaneRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_point2: Option<u64>,
    /// "Durch bis": the face the extrusion runs up to (planar or cylindrical)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_face: Option<FaceRef>,
    /// Typ ▸ Fläche: the feature makes a Sammelfläche (open sheet) instead of adding or
    /// removing material; open sketches are allowed then
    #[serde(default)]
    pub surface: bool,
    /// Geschlossene Enden: the surface keeps its end caps (a closed quilt)
    #[serde(default)]
    pub capped: bool,
    /// Verdrehung: the section turns about the sketch origin by this angle (degrees) over the
    /// full depth, as for helical gears; 0 = a straight extrusion
    #[serde(default = "d0")]
    pub twist: Dim,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RevolveDef {
    pub plane: Option<PlaneRef>,
    pub sketch: Sketch,
    pub symmetric: bool,
    pub angle: Dim,
    /// Seite 2: the section also turns this angle the other way (not with `symmetric`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle2: Option<Dim>,
    pub flip: bool,
    pub remove: bool,
    /// Typ ▸ Fläche: the feature makes a Sammelfläche (open sheet) instead of adding or
    /// removing material; open sketches are allowed then
    #[serde(default)]
    pub surface: bool,
    /// Geschlossene Enden: the surface keeps its end caps (a closed quilt)
    #[serde(default)]
    pub capped: bool,
    /// Drehachse from outside the sketch (a datum axis, a feature axis or a world axis); it
    /// must lie in the sketch plane and wins over a centerline in the sketch
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<AxisRef>,
    /// Dünn: the sketch's curves are thickened by `thickness` (centred) instead of filled
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thin: bool,
    #[serde(default = "default_revolve_thickness", skip_serializing_if = "is_default_revolve_thickness")]
    pub thickness: Dim,
    /// Drehachse along a straight (or around a circular) edge of the part
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_edge: Option<EdgeRef>,
    /// Bis ausgewählt: side 1 turns up to this plane (through the axis) or datum point
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ref: Option<PlaneRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_point: Option<u64>,
    /// Bis ausgewählt for side 2
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ref2: Option<PlaneRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_point2: Option<u64>,
    /// Which side of the curves the Dünn wall grows to
    #[serde(default, skip_serializing_if = "ThinSide::is_default")]
    pub thin_side: ThinSide,
}

/// Dünn: the wall centred on the sketched curves, or entirely on one side of them (side 1 is
/// left of the curve's direction, outside of a circle).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThinSide {
    #[default]
    Both,
    Side1,
    Side2,
}

impl ThinSide {
    pub fn is_default(&self) -> bool {
        *self == ThinSide::Both
    }
    /// share of the thickness on side 1 (left)
    pub fn left_share(&self) -> f64 {
        match self {
            ThinSide::Both => 0.5,
            ThinSide::Side1 => 1.0,
            ThinSide::Side2 => 0.0,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ThinSide::Both => "Mittig",
            ThinSide::Side1 => "Seite 1",
            ThinSide::Side2 => "Seite 2",
        }
    }
    pub const ALL: [ThinSide; 3] = [ThinSide::Both, ThinSide::Side1, ThinSide::Side2];
}

fn default_revolve_thickness() -> Dim {
    Dim::v(1.0)
}

fn is_default_revolve_thickness(d: &Dim) -> bool {
    *d == default_revolve_thickness()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SweepDef {
    pub plane: Option<PlaneRef>,
    pub trajectory: Sketch,
    pub section: Sketch,
    pub remove: bool,
    /// Zug-KE, Zug-Verbund (section blends into `section2` at the end) or Volumenzug-KE
    #[serde(default)]
    pub mode: SweepMode,
    #[serde(default)]
    pub section2: Sketch,
    /// Typ ▸ Fläche: the feature makes a Sammelfläche (open sheet) instead of adding or
    /// removing material; open sketches are allowed then
    #[serde(default)]
    pub surface: bool,
    /// Geschlossene Enden: the surface keeps its end caps (a closed quilt)
    #[serde(default)]
    pub capped: bool,
    /// Zusätzliche Leitkurven (Variabler Querschnitt), sketched on the trajectory's plane. At
    /// every station the section is solved again with TRAJPAR (0 … 1 along the trajectory) and,
    /// for the n-th extra trajectory, TRAJn_X / TRAJn_Y: where it crosses the section plane, in
    /// section coordinates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trajectories: Vec<Sketch>,
    /// Steuerung der Schnittebene (normaler Zug)
    #[serde(default, skip_serializing_if = "SweepOrient::is_default")]
    pub orient: SweepOrient,
    /// Richtungsreferenz für „Normal zu Projektion“ und „Konstante Normalenrichtung“
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orient_dir: Option<AxisRef>,
    /// Richtung als Normale einer Ebene (Bezugsebene oder ebene Fläche), wenn `orient_dir` fehlt
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orient_plane: Option<PlaneRef>,
    /// X-Leitkurve: index into `trajectories`; the section's x axis points at where that
    /// trajectory crosses the section plane (horizontal/vertical control)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_traj: Option<usize>,
}

/// How the section plane is placed along the trajectory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SweepOrient {
    /// Normal zu Leitkurve: the section plane stays normal to the trajectory
    #[default]
    NormalToTrajectory,
    /// Normal zu Projektion: the section plane contains the direction and is normal to the
    /// trajectory projected along it (section y axis = the direction)
    NormalToProjection,
    /// Konstante Normalenrichtung: the section plane stays normal to the direction
    ConstantNormal,
}

impl SweepOrient {
    pub const ALL: [SweepOrient; 3] = [SweepOrient::NormalToTrajectory, SweepOrient::NormalToProjection, SweepOrient::ConstantNormal];
    pub fn is_default(&self) -> bool {
        *self == SweepOrient::NormalToTrajectory
    }
    pub fn label(self) -> &'static str {
        match self {
            SweepOrient::NormalToTrajectory => "Normal zu Leitkurve",
            SweepOrient::NormalToProjection => "Normal zu Projektion",
            SweepOrient::ConstantNormal => "Konstante Normalenrichtung",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SweepMode {
    #[default]
    Normal,
    /// Zug-Verbund: the section changes into a second section along the trajectory
    Blend,
    /// Volumenzug-KE: the tool keeps its orientation while it moves along the trajectory
    Volume,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlendDef {
    pub plane: Option<PlaneRef>,
    pub sections: Vec<Sketch>,
    /// Distances between sections; angles (°) about the centerline of section 1 for a rotational blend.
    pub offsets: Vec<Dim>,
    pub flip: bool,
    pub remove: bool,
    #[serde(default)]
    pub rotational: bool,
    /// Typ ▸ Fläche: the feature makes a Sammelfläche (open sheet) instead of adding or
    /// removing material; open sketches are allowed then
    #[serde(default)]
    pub surface: bool,
    /// Geschlossene Enden: the surface keeps its end caps (a closed quilt)
    #[serde(default)]
    pub capped: bool,
}

/// Coordinate system offset and rotated (X, then Y, then Z) from BASIS.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CsysDef {
    pub x: Dim,
    pub y: Dim,
    pub z: Dim,
    pub rx: Dim,
    pub ry: Dim,
    pub rz: Dim,
}

/// Profile rib: an open sketch closed against the solid and thickened about the sketch plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RibDef {
    pub plane: Option<PlaneRef>,
    pub sketch: Sketch,
    pub thickness: Dim,
    /// Material on the other side of the sketched chain.
    pub flip: bool,
    /// Thickness side: 0 symmetric, 1 side 1, 2 side 2.
    pub side: u8,
    /// Rippenleitkurve: the sketch is the rib's path seen from above (else a Profilrippe).
    #[serde(default)]
    pub trajectory: bool,
}

/// Helical sweep: the profile (with a centerline as axis) sets the radius along the axis, the
/// section is swept through the axis at constant pitch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HelixDef {
    pub plane: Option<PlaneRef>,
    pub profile: Sketch,
    pub section: Sketch,
    /// pitch at the start of the profile (and everywhere when `pitch_points` is empty)
    pub pitch: Dim,
    pub left_handed: bool,
    pub remove: bool,
    /// Variable Steigung: further pitch values at distances along the axis from the profile
    /// start; the pitch changes linearly between them and stays constant after the last
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pitch_points: Vec<PitchPoint>,
    /// Volumen-Spiralzug: the section (with its own centerline) turned about that centerline
    /// is a tool body that moves along the helix, turning with it about the helix axis; the
    /// feature is the region the tool passes through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub volume: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PitchPoint {
    pub at: Dim,
    pub pitch: Dim,
}

/// Turn angle (radians) of a helix after `a` along its axis, for pitch values `(position, pitch)`
/// sorted by position, starting at 0: the pitch is linear between them and constant after the
/// last, so the angle is 2π ∫ da / p(a), integrated exactly per segment.
pub fn helix_angle(points: &[(f64, f64)], a: f64) -> f64 {
    let mut turns = 0.0;
    for (k, &(x0, p0)) in points.iter().enumerate() {
        if a <= x0 {
            break;
        }
        let (x1, p1) = match points.get(k + 1) {
            Some(&(x1, p1)) if a > x1 => (x1, p1),
            Some(&(x1, p1)) => (a, p0 + (p1 - p0) * (a - x0) / (x1 - x0)),
            None => (a, p0),
        };
        let dx = x1 - x0;
        turns += if (p1 - p0).abs() < 1e-12 * p0 { dx / p0 } else { dx * (p1 / p0).ln() / (p1 - p0) };
    }
    turns * std::f64::consts::TAU
}

/// Cosmetic thread on a cylindrical surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadDef {
    pub face: Option<FaceRef>,
    /// Major (nominal) diameter.
    pub diameter: Dim,
    pub pitch: Dim,
    pub length: Dim,
    /// Start at the other end of the surface.
    pub flip: bool,
}

/// Datum curve through datum points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurveDef {
    pub points: Vec<u64>,
    pub spline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HoleType {
    Simple,
    Counterbore,
    Countersink,
    Standard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThreadStd {
    #[default]
    Iso,
    Unc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HoleFit {
    Close,
    #[default]
    Medium,
    Free,
}

impl HoleFit {
    pub fn label(self) -> &'static str {
        match self {
            HoleFit::Close => "Fein",
            HoleFit::Medium => "Mittel",
            HoleFit::Free => "Grob",
        }
    }
}

fn default_size() -> String {
    "M6".into()
}
fn yes() -> bool {
    true
}
fn default_thread_depth() -> Dim {
    Dim::v(12.0)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleDef {
    pub plane: Option<PlaneRef>,
    pub x: Dim,
    pub y: Dim,
    pub ty: HoleType,
    pub diameter: Dim,
    pub through_all: bool,
    pub depth: Dim,
    pub drill_tip: bool,
    pub cb_diameter: Dim,
    pub cb_depth: Dim,
    pub cs_diameter: Dim,
    pub cs_angle: Dim,
    pub flip: bool,
    #[serde(default)]
    pub standard: ThreadStd,
    #[serde(default = "default_size")]
    pub size: String,
    #[serde(default = "yes")]
    pub tapped: bool,
    #[serde(default)]
    pub fit: HoleFit,
    #[serde(default = "default_thread_depth")]
    pub thread_depth: Dim,
    #[serde(default)]
    pub offset_x: Option<PlaneRef>,
    #[serde(default)]
    pub offset_y: Option<PlaneRef>,
    /// Tiefe: Variabel, Symmetrisch, Bis zur nächsten, Durch alle, Bis zur ausgewählten.
    /// `through_all` stays the switch for "Durch alle" (files from before).
    #[serde(default = "blind")]
    pub depth_type: DepthType,
    #[serde(default)]
    pub depth_ref: Option<PlaneRef>,
    /// Profil Skizziert: a sketched half profile revolved about its centreline.
    #[serde(default)]
    pub sketched: bool,
    #[serde(default)]
    pub sketch: Sketch,
    /// Geometrielos: the hole is shown (axis and outline) but no material is removed.
    #[serde(default)]
    pub lightweight: bool,
    /// Platzierungstyp and its references.
    #[serde(default)]
    pub placement: HolePlacement,
    #[serde(default)]
    pub axis_ref: Option<AxisRef>,
    #[serde(default)]
    pub angle_ref: Option<PlaneRef>,
    #[serde(default = "default_hole_angle")]
    pub angle: Dim,
    #[serde(default)]
    pub point_ref: Option<u64>,
    /// Bohrungsorientierung: the hole's x direction runs parallel (or normal) to this plane.
    #[serde(default)]
    pub orient_ref: Option<PlaneRef>,
    #[serde(default)]
    pub orient_normal: bool,
    /// Notiz: show the hole callout next to the hole.
    #[serde(default = "yes")]
    pub note: bool,
}

fn blind() -> DepthType {
    DepthType::Blind
}
fn default_hole_angle() -> Dim {
    Dim::v(0.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HolePlacement {
    #[default]
    Linear,
    Radial,
    Diameter,
    Coaxial,
    OnPoint,
}

impl HolePlacement {
    pub const ALL: [HolePlacement; 5] = [HolePlacement::Linear, HolePlacement::Radial, HolePlacement::Diameter, HolePlacement::Coaxial, HolePlacement::OnPoint];
    pub fn label(self) -> &'static str {
        match self {
            HolePlacement::Linear => "Linear",
            HolePlacement::Radial => "Radial",
            HolePlacement::Diameter => "Durchmesser",
            HolePlacement::Coaxial => "Koaxial",
            HolePlacement::OnPoint => "Auf Punkt",
        }
    }
}

impl HoleDef {
    /// The depth option in effect ("Durch alle" is also kept in `through_all`).
    pub fn depth_kind(&self) -> DepthType {
        if self.through_all {
            DepthType::ThroughAll
        } else if self.depth_type == DepthType::ThroughAll {
            DepthType::Blind
        } else {
            self.depth_type
        }
    }
    pub fn set_depth_kind(&mut self, t: DepthType) {
        self.depth_type = t;
        self.through_all = t == DepthType::ThroughAll;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoundSet {
    pub edges: Vec<EdgeRef>,
    pub radius: Dim,
    /// Variable radius: `radius` at the edge start, `radius_end` at its end.
    #[serde(default)]
    pub variable: bool,
    #[serde(default = "default_radius")]
    pub radius_end: Dim,
    /// Form: circular arc or one of the curvature-continuous corner shapes. The radius is that of
    /// the arc; the smooth shapes pass through its middle and start earlier on both surfaces.
    #[serde(default)]
    pub shape: crate::kernel::corner::CornerShape,
    /// Dimension the distance between the two tangent points instead of the arc radius.
    #[serde(default)]
    pub chord: bool,
    /// Creo's Querschnittsform: Kreisförmig, Konisch, C2 Kontinuierlich, D1 x D2 Konisch/C2.
    #[serde(default)]
    pub section: RoundSection,
    /// Konischer Parameter (rho) of the conic and C2 sections, 0.05 .. 0.95.
    #[serde(default = "default_rho")]
    pub rho: Dim,
    /// Second distance of the D1 x D2 sections (on the second surface).
    #[serde(default = "default_radius")]
    pub d2: Dim,
    /// Vollrundung: the face between the set's two edges is replaced by one round.
    #[serde(default)]
    pub full: bool,
    /// Durch Kurve: the radius follows a driving curve (Steuerkurve) on one of the surfaces.
    #[serde(default)]
    pub curve: Option<EdgeRef>,
    /// Flächen verlängern: the round runs on over the surfaces' extensions past their borders.
    #[serde(default)]
    pub extend_surfaces: bool,
    /// Erstellungsmethode: Abrollkugel (rolling ball) or Normal auf Leitkurve.
    #[serde(default)]
    pub method: RoundMethod,
    /// Stücke: indices into `edges` left out of the geometry.
    #[serde(default)]
    pub excluded: Vec<usize>,
}

fn default_rho() -> Dim {
    Dim::v(0.5)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RoundSection {
    #[default]
    Circular,
    Conic,
    C2,
    D1xD2Conic,
    D1xD2C2,
}

impl RoundSection {
    pub const ALL: [RoundSection; 5] = [RoundSection::Circular, RoundSection::Conic, RoundSection::C2, RoundSection::D1xD2Conic, RoundSection::D1xD2C2];
    pub fn label(self) -> &'static str {
        match self {
            RoundSection::Circular => "Kreisförmig",
            RoundSection::Conic => "Konisch",
            RoundSection::C2 => "C2 Kontinuierlich",
            RoundSection::D1xD2Conic => "D1 x D2 Konisch",
            RoundSection::D1xD2C2 => "D1 x D2 C2",
        }
    }
    pub fn has_rho(self) -> bool {
        self != RoundSection::Circular
    }
    pub fn two_distances(self) -> bool {
        matches!(self, RoundSection::D1xD2Conic | RoundSection::D1xD2C2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RoundMethod {
    #[default]
    RollingBall,
    NormalToSpine,
}

impl RoundMethod {
    pub fn label(self) -> &'static str {
        match self {
            RoundMethod::RollingBall => "Abrollkugel",
            RoundMethod::NormalToSpine => "Normal auf Leitkurve",
        }
    }
}

/// Übergänge: how the geometry is finished where edges of the feature meet in a corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TransitionKind {
    #[default]
    Standard,
    /// rounds: a spherical corner patch where three rounds of one radius meet
    Sphere,
    /// chamfers: a flat triangle cuts off the tip where three chamfers meet
    CornerChamfer,
}

impl TransitionKind {
    pub fn label(self) -> &'static str {
        match self {
            TransitionKind::Standard => "Standard (Vorgabe)",
            TransitionKind::Sphere => "Kugelecke",
            TransitionKind::CornerChamfer => "Eckfase",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// the corner, as it lies on the part before the feature
    pub point: V3,
    pub kind: TransitionKind,
}

fn default_radius() -> Dim {
    Dim::v(3.0)
}

impl RoundSet {
    pub fn new(r: f64) -> RoundSet {
        RoundSet {
            edges: vec![],
            radius: Dim::v(r),
            variable: false,
            radius_end: Dim::v(r),
            shape: Default::default(),
            chord: false,
            section: RoundSection::Circular,
            rho: default_rho(),
            d2: Dim::v(r),
            full: false,
            curve: None,
            extend_surfaces: false,
            method: RoundMethod::RollingBall,
            excluded: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "RoundRepr")]
pub struct RoundDef {
    pub sets: Vec<RoundSet>,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    /// Optionen ▸ Anhängen: Fläche – the round is made as a new surface, the solid stays
    #[serde(default)]
    pub surface: bool,
    /// Feine Rundungen: finer round sections, and where two rounded edges of a set meet at an
    /// angle the rounds are mitred to each other instead of ending square (which left wedges
    /// and notches in the corner)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fine: bool,
}

/// Accepts rounds saved before round sets existed (`edges` + `radius`), and never yields an
/// empty set list.
#[derive(Deserialize)]
#[serde(untagged)]
enum RoundRepr {
    Sets {
        sets: Vec<RoundSet>,
        #[serde(default)]
        transitions: Vec<Transition>,
        #[serde(default)]
        surface: bool,
        #[serde(default)]
        fine: bool,
    },
    Single { edges: Vec<EdgeRef>, radius: Dim },
}

impl From<RoundRepr> for RoundDef {
    fn from(r: RoundRepr) -> RoundDef {
        let (mut sets, transitions, surface, fine) = match r {
            RoundRepr::Single { edges, radius } => {
                let mut s = RoundSet::new(3.0);
                s.edges = edges;
                s.radius = radius;
                s.radius_end = default_radius();
                (vec![s], vec![], false, false)
            }
            RoundRepr::Sets { sets, transitions, surface, fine } => (sets, transitions, surface, fine),
        };
        if sets.is_empty() {
            sets.push(RoundSet::new(3.0));
        }
        RoundDef { sets, transitions, surface, fine }
    }
}

impl RoundDef {
    pub fn edge_count(&self) -> usize {
        self.sets.iter().map(|s| s.edges.len()).sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChamferKind {
    DxD,
    D1xD2,
    AnglexD,
    /// 45 x D: D x D on two perpendicular surfaces
    Deg45xD,
    /// O x O: both surfaces offset by O; the chamfer runs where the offsets meet
    OxO,
    O1xO2,
}

impl ChamferKind {
    pub const ALL: [ChamferKind; 6] = [ChamferKind::DxD, ChamferKind::D1xD2, ChamferKind::AnglexD, ChamferKind::Deg45xD, ChamferKind::OxO, ChamferKind::O1xO2];
    pub fn label(self) -> &'static str {
        match self {
            ChamferKind::DxD => "D x D",
            ChamferKind::D1xD2 => "D1 x D2",
            ChamferKind::AnglexD => "Winkel x D",
            ChamferKind::Deg45xD => "45 x D",
            ChamferKind::OxO => "O x O",
            ChamferKind::O1xO2 => "O1 x O2",
        }
    }
    /// names of the dimensions it uses, first and second
    pub fn dim_names(self) -> (&'static str, Option<&'static str>) {
        match self {
            ChamferKind::DxD | ChamferKind::Deg45xD => ("D", None),
            ChamferKind::D1xD2 => ("D1", Some("D2")),
            ChamferKind::AnglexD => ("D", Some("Winkel")),
            ChamferKind::OxO => ("O", None),
            ChamferKind::O1xO2 => ("O1", Some("O2")),
        }
    }
}

/// Erstellungsmethode of a chamfer: distances measured along the surfaces themselves
/// (Versatzflächen) or along their tangent planes at the edge (Tangentialer Abstand).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ChamferMethod {
    #[default]
    OffsetSurfaces,
    TangentDistance,
}

impl ChamferMethod {
    pub fn label(self) -> &'static str {
        match self {
            ChamferMethod::OffsetSurfaces => "Versatzflächen",
            ChamferMethod::TangentDistance => "Tangentialer Abstand",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChamferSet {
    pub edges: Vec<EdgeRef>,
    pub kind: ChamferKind,
    pub d1: Dim,
    pub d2: Dim,
    pub angle: Dim,
    #[serde(default)]
    pub method: ChamferMethod,
    /// Stücke: indices into `edges` left out of the geometry.
    #[serde(default)]
    pub excluded: Vec<usize>,
    /// "Referenz" instead of "Wert": D is the distance of a datum point from the edge.
    #[serde(default)]
    pub by_reference: bool,
    #[serde(default)]
    pub d_ref: Option<u64>,
}

impl ChamferSet {
    pub fn new(d: f64) -> ChamferSet {
        ChamferSet {
            edges: vec![],
            kind: ChamferKind::DxD,
            d1: Dim::v(d),
            d2: Dim::v(d),
            angle: Dim::v(45.0),
            method: ChamferMethod::OffsetSurfaces,
            excluded: vec![],
            by_reference: false,
            d_ref: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChamferDef {
    /// Keep the original single-set file representation readable by existing files.
    #[serde(flatten)]
    pub primary: ChamferSet,
    #[serde(default)]
    pub additional_sets: Vec<ChamferSet>,
    /** Eckfase: cut the corner where the edges meet */
    #[serde(default)]
    pub corner: bool,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    /// Optionen ▸ Anhängen: Fläche – the chamfer is made as a new surface, the solid stays
    #[serde(default)]
    pub surface: bool,
}

impl std::ops::Deref for ChamferDef {
    type Target = ChamferSet;

    fn deref(&self) -> &ChamferSet {
        &self.primary
    }
}

impl std::ops::DerefMut for ChamferDef {
    fn deref_mut(&mut self) -> &mut ChamferSet {
        &mut self.primary
    }
}

impl ChamferDef {
    pub fn sets(&self) -> impl Iterator<Item = &ChamferSet> {
        std::iter::once(&self.primary).chain(&self.additional_sets)
    }

    pub fn set_mut(&mut self, index: usize) -> &mut ChamferSet {
        if index == 0 {
            &mut self.primary
        } else {
            &mut self.additional_sets[index - 1]
        }
    }

    pub fn edge_count(&self) -> usize {
        self.sets().map(|s| s.edges.len()).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShellDef {
    pub faces: Vec<FaceRef>,
    pub thickness: Dim,
    /// Flächen mit eigener Dicke (Creo: Nicht-Standard-Dicke)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other: Vec<ShellFaceThickness>,
    /// Dicke nach außen: the material grows outside the original surfaces
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outward: bool,
    /// Ausgeschlossene Flächen: the material-adding features these faces belong to (a boss, a
    /// rib) stay solid; the cavity does not enter them
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<FaceRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShellFaceThickness {
    pub face: FaceRef,
    pub thickness: Dim,
}

impl ShellDef {
    pub fn new(faces: Vec<FaceRef>, thickness: Dim) -> ShellDef {
        ShellDef { faces, thickness, other: vec![], outward: false, excluded: vec![] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftDef {
    pub faces: Vec<FaceRef>,
    pub hinge: Option<PlaneRef>,
    pub angle: Dim,
    pub flip: bool,
    /** Variable Zugschräge: angle at the far end of the faces */
    #[serde(default)]
    pub angle2: Option<Dim>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatternKind {
    Direction,
    Axis,
    Fill,
    Curve,
    Table,
    /// Bemaßungsmuster: each instance is the leader regenerated with dimensions changed by
    /// `dim_incs` (times the instance index); `count1` instances
    Dimension,
    /// Punktmuster: one instance at every sketched point (`sketch` on `sketch_plane`) and every
    /// datum point in `point_ids`, projected onto that plane
    Point,
    /// Referenzmuster: follows the instances of another pattern (`ref_pattern`, or the pattern
    /// of the leader's parent when empty)
    Reference,
}

/// One driving dimension of a dimension pattern: a field of the leader's definition (dotted
/// path as in get_feature, e.g. "x", "diameter", "sketch.points.2.p.0") and its increment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DimIncrement {
    pub path: String,
    pub inc: Dim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FillGrid {
    #[default]
    Square,
    Diamond,
    Triangle,
    /// concentric circles around the leader, `fill_spacing` apart radially and along each circle
    Circle,
    /// an Archimedean spiral around the leader (turns `fill_spacing` apart), points `fill_spacing`
    /// apart along it
    Spiral,
}

impl FillGrid {
    pub const ALL: [FillGrid; 5] = [FillGrid::Square, FillGrid::Diamond, FillGrid::Triangle, FillGrid::Circle, FillGrid::Spiral];
    pub fn label(self) -> &'static str {
        match self {
            FillGrid::Square => "Quadrat",
            FillGrid::Diamond => "Raute",
            FillGrid::Triangle => "Dreieck",
            FillGrid::Circle => "Kreis",
            FillGrid::Spiral => "Spirale",
        }
    }

    /// Grid points around the leader (at the origin, which is left out) out to `reach`; spacing `s`,
    /// grid turned by `rot` (radians).
    pub fn points(self, s: f64, rot: f64, reach: f64) -> Vec<crate::kernel::math::V2> {
        use crate::kernel::math::V2;
        let (u, v) = (V2::new(rot.cos(), rot.sin()), V2::new(-rot.sin(), rot.cos()));
        let mut out = vec![];
        let max = 20000;
        match self {
            FillGrid::Square | FillGrid::Diamond | FillGrid::Triangle => {
                let (bu, bv) = match self {
                    FillGrid::Square => (u * s, v * s),
                    FillGrid::Diamond => ((u + v) * (s / 2f64.sqrt()), (v - u) * (s / 2f64.sqrt())),
                    _ => (u * s, u * (s * 0.5) + v * (s * 3f64.sqrt() * 0.5)),
                };
                let n = ((reach / (s * 0.5)).ceil() as i64 + 1).min(80);
                for i in -n..=n {
                    for j in -n..=n {
                        if i != 0 || j != 0 {
                            out.push(bu * i as f64 + bv * j as f64);
                        }
                    }
                }
            }
            FillGrid::Circle => {
                let rings = ((reach / s).ceil() as usize).min(200);
                for k in 1..=rings {
                    let r = s * k as f64;
                    let n = ((std::f64::consts::TAU * k as f64).round() as usize).max(1);
                    for i in 0..n {
                        let a = rot + std::f64::consts::TAU * i as f64 / n as f64;
                        out.push(V2::new(a.cos(), a.sin()) * r);
                    }
                    if out.len() > max {
                        break;
                    }
                }
            }
            FillGrid::Spiral => {
                // r = b·θ with b = s/2π; arc length L(θ) = b/2·(θ√(1+θ²) + asinh θ); the next
                // point is exactly s further along the arc (Newton on L)
                let b = s / std::f64::consts::TAU;
                let arc = |t: f64| b * 0.5 * (t * (1.0 + t * t).sqrt() + t.asinh());
                let mut th = std::f64::consts::TAU;
                while b * th <= reach + s && out.len() < max {
                    let a = th + rot;
                    out.push(V2::new(a.cos(), a.sin()) * (b * th));
                    let goal = arc(th) + s;
                    let mut t = th + s / (b * (1.0 + th * th).sqrt());
                    for _ in 0..30 {
                        let f = arc(t) - goal;
                        t -= f / (b * (1.0 + t * t).sqrt());
                        if f.abs() < 1e-12 * s {
                            break;
                        }
                    }
                    th = t;
                }
            }
        }
        out
    }
}

fn d20() -> Dim {
    Dim::v(20.0)
}
fn d0() -> Dim {
    Dim::v(0.0)
}
fn d5() -> Dim {
    Dim::v(5.0)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatternDef {
    pub features: Vec<u64>,
    pub kind: PatternKind,
    pub dir1: AxisRef,
    pub count1: Dim,
    pub spacing1: Dim,
    pub use_dir2: bool,
    pub dir2: AxisRef,
    pub count2: Dim,
    pub spacing2: Dim,
    pub axis: AxisRef,
    pub axis_count: Dim,
    pub axis_angle: Dim,
    /// Fill region / curve sketch for fill and curve patterns.
    #[serde(default)]
    pub sketch_plane: Option<PlaneRef>,
    #[serde(default)]
    pub sketch: Sketch,
    /// Mustertabelle: one translation (x, y, z) per instance
    #[serde(default)]
    pub table: Vec<[f64; 3]>,
    #[serde(default)]
    pub fill_grid: FillGrid,
    #[serde(default = "d20")]
    pub fill_spacing: Dim,
    #[serde(default = "d0")]
    pub fill_margin: Dim,
    #[serde(default = "d0")]
    pub fill_rotation: Dim,
    #[serde(default = "d5")]
    pub curve_count: Dim,
    #[serde(default)]
    pub curve_by_spacing: bool,
    #[serde(default = "d20")]
    pub curve_spacing: Dim,
    #[serde(default)]
    pub curve_follow: bool,
    /// Instanzen ausgelassen (Creo: schwarzer Punkt): [index in direction 1, index in direction 2],
    /// 1-based; the leader is [1, 1]. Patterns with one index (axis, table, fill, curve) number
    /// their instances [2, 1], [3, 1], … in creation order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<[u32; 2]>,
    /// Bemaßungsmuster: the dimensions that change from instance to instance
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dim_incs: Vec<DimIncrement>,
    /// Punktmuster: datum points carrying instances
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub point_ids: Vec<u64>,
    /// Referenzmuster: the pattern to follow (None: found from the leader's parents)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_pattern: Option<u64>,
}

/// The features owning the faces and edges this definition refers to (as recorded in its
/// face and edge references).
pub fn ref_owners(kind: &FeatureKind) -> Vec<u64> {
    fn walk(v: &serde_json::Value, out: &mut Vec<u64>) {
        match v {
            serde_json::Value::Object(o) => {
                if let Some(x) = o.get("owner").and_then(|x| x.as_u64()) {
                    out.push(x);
                }
                if let Some(a) = o.get("owners").and_then(|x| x.as_array()) {
                    out.extend(a.iter().filter_map(|x| x.as_u64()));
                }
                for c in o.values() {
                    walk(c, out);
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    if let Ok(v) = serde_json::to_value(kind) {
        walk(&v, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// Every face and edge reference inside a definition.
pub fn collect_refs(kind: &FeatureKind) -> (Vec<FaceRef>, Vec<EdgeRef>) {
    fn walk(v: &serde_json::Value, faces: &mut Vec<FaceRef>, edges: &mut Vec<EdgeRef>) {
        match v {
            serde_json::Value::Object(o) => {
                if o.contains_key("point") && o.contains_key("normal") {
                    if let Ok(f) = serde_json::from_value::<FaceRef>(v.clone()) {
                        faces.push(f);
                        return;
                    }
                }
                if ["a", "m", "b", "n1", "n2"].iter().all(|k| o.contains_key(*k)) {
                    if let Ok(e) = serde_json::from_value::<EdgeRef>(v.clone()) {
                        edges.push(e);
                        return;
                    }
                }
                o.values().for_each(|c| walk(c, faces, edges));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|c| walk(c, faces, edges)),
            _ => {}
        }
    }
    let (mut faces, mut edges) = (vec![], vec![]);
    if let Ok(v) = serde_json::to_value(kind) {
        walk(&v, &mut faces, &mut edges);
    }
    (faces, edges)
}

/// The definition with every face and edge reference moved by `x` (for a reference pattern
/// instance). The moved faces belong to the followed pattern: owners in `sources` (the features
/// it patterns) become `pattern`; generator keys are dropped.
pub fn moved_refs(kind: &FeatureKind, x: &crate::kernel::math::Xform, sources: &[u64], pattern: u64) -> Result<FeatureKind, String> {
    use crate::kernel::math::V3;
    use serde_json::Value;
    fn v3(v: &Value) -> Option<V3> {
        let a = v.as_array()?;
        (a.len() == 3).then(|| V3::new(a[0].as_f64().unwrap_or(0.0), a[1].as_f64().unwrap_or(0.0), a[2].as_f64().unwrap_or(0.0)))
    }
    fn put(o: &mut serde_json::Map<String, Value>, k: &str, p: V3) {
        o.insert(k.into(), serde_json::json!([p.x, p.y, p.z]));
    }
    fn walk(v: &mut Value, x: &crate::kernel::math::Xform, sources: &[u64], pattern: u64) {
        let remap = |v: &mut Value| {
            if let Some(id) = v.as_u64() {
                if sources.contains(&id) {
                    *v = serde_json::json!(pattern);
                }
            }
        };
        match v {
            Value::Object(o) => {
                let face = o.contains_key("point") && o.contains_key("normal") && o.get("point").and_then(v3).is_some();
                let edge = ["a", "m", "b", "n1", "n2"].iter().all(|k| o.get(*k).and_then(v3).is_some());
                if face {
                    let (p, n) = (v3(&o["point"]).unwrap(), v3(&o["normal"]).unwrap());
                    put(o, "point", x.point(p));
                    put(o, "normal", x.vector(n));
                    if let Some(ow) = o.get_mut("owner") {
                        remap(ow);
                    }
                    o.remove("key");
                } else if edge {
                    for k in ["a", "m", "b"] {
                        let p = v3(&o[k]).unwrap();
                        put(o, k, x.point(p));
                    }
                    for k in ["n1", "n2"] {
                        let n = v3(&o[k]).unwrap();
                        put(o, k, x.vector(n));
                    }
                    if let Some(Value::Array(a)) = o.get_mut("owners") {
                        a.iter_mut().for_each(remap);
                    }
                    o.remove("keys");
                } else {
                    for (_, c) in o.iter_mut() {
                        walk(c, x, sources, pattern);
                    }
                }
            }
            Value::Array(a) => {
                for c in a {
                    walk(c, x, sources, pattern);
                }
            }
            _ => {}
        }
    }
    let mut v = serde_json::to_value(kind).map_err(|e| e.to_string())?;
    walk(&mut v, x, sources, pattern);
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// A reference a feature uses (for Referenzen ersetzen): a datum (plane, axis, point) by id, a
/// face or an edge by its stored geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RefItem {
    Datum(u64),
    Face(FaceRef),
    Edge(EdgeRef),
}

/// JSON keys of the enum variants that hold a datum id: PlaneRef::Datum, AxisRef::Axis and the
/// Plane/Axis/Point variants of interface and annotation references.
const DATUM_KEYS: [&str; 4] = ["Datum", "Plane", "Axis", "Point"];

fn v3_of(v: &serde_json::Value) -> Option<crate::kernel::math::V3> {
    let a = v.as_array()?;
    if a.len() != 3 {
        return None;
    }
    Some(crate::kernel::math::V3::new(a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?))
}

fn same_face(a: &FaceRef, b: &FaceRef) -> bool {
    let tol = 1e-6 * (1.0 + a.point.length().max(b.point.length()));
    a.point.distance(b.point) <= tol && a.normal.dot(b.normal) > 1.0 - 1e-9
}

fn same_edge(a: &EdgeRef, b: &EdgeRef) -> bool {
    let tol = 1e-6 * (1.0 + a.m.length().max(b.m.length()));
    a.a.distance(b.a) <= tol && a.m.distance(b.m) <= tol && a.b.distance(b.b) <= tol
}

fn json_face(o: &serde_json::Map<String, serde_json::Value>) -> Option<FaceRef> {
    if o.get("point").and_then(v3_of).is_some() && o.get("normal").and_then(v3_of).is_some() {
        serde_json::from_value(serde_json::Value::Object(o.clone())).ok()
    } else {
        None
    }
}

fn json_edge(o: &serde_json::Map<String, serde_json::Value>) -> Option<EdgeRef> {
    if ["a", "m", "b", "n1", "n2"].iter().all(|k| o.get(*k).and_then(v3_of).is_some()) {
        serde_json::from_value(serde_json::Value::Object(o.clone())).ok()
    } else {
        None
    }
}

/// Every datum, face and edge reference of a definition, each once, in the order found.
pub fn list_refs(kind: &FeatureKind) -> Vec<RefItem> {
    fn walk(v: &serde_json::Value, out: &mut Vec<RefItem>) {
        match v {
            serde_json::Value::Object(o) => {
                if o.len() == 1 {
                    let (k, x) = o.iter().next().unwrap();
                    if DATUM_KEYS.contains(&k.as_str()) {
                        if let Some(id) = x.as_u64() {
                            if !out.contains(&RefItem::Datum(id)) {
                                out.push(RefItem::Datum(id));
                            }
                            return;
                        }
                    }
                }
                if let Some(f) = json_face(o) {
                    if !out.iter().any(|r| matches!(r, RefItem::Face(g) if same_face(g, &f))) {
                        out.push(RefItem::Face(f));
                    }
                    return;
                }
                if let Some(e) = json_edge(o) {
                    if !out.iter().any(|r| matches!(r, RefItem::Edge(g) if same_edge(g, &e))) {
                        out.push(RefItem::Edge(e));
                    }
                    return;
                }
                o.values().for_each(|c| walk(c, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    if let Ok(v) = serde_json::to_value(kind) {
        walk(&v, &mut out);
    }
    out
}

/// What a datum id can stand for, by the JSON key of the reference holding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatumClass {
    Plane,
    Axis,
    Point,
}

impl DatumClass {
    fn fits(self, key: &str) -> bool {
        match self {
            DatumClass::Plane => key == "Datum" || key == "Plane",
            DatumClass::Axis => key == "Axis",
            DatumClass::Point => key == "Point",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            DatumClass::Plane => "Ebene",
            DatumClass::Axis => "Achse",
            DatumClass::Point => "Punkt",
        }
    }
}

fn key_label(key: &str) -> &'static str {
    match key {
        "Datum" | "Plane" => "Ebene",
        "Axis" => "Achse",
        _ => "Punkt",
    }
}

/// The definition with every use of `from` replaced by `to`, and how many places changed.
/// `to_class` says what a datum `to` is (plane, axis or point). A plane (datum or planar face)
/// replaces a plane, an axis an axis, a point a point, a face a face, an edge an edge; a face
/// may replace a datum plane where a plane is expected (sketch and placement planes) and the
/// other way round.
pub fn replace_ref(kind: &FeatureKind, from: &RefItem, to: &RefItem, to_class: Option<DatumClass>) -> Result<(FeatureKind, usize), String> {
    use serde_json::{json, Value};
    fn walk(v: &mut Value, from: &RefItem, to: &RefItem, to_class: Option<DatumClass>, n: &mut usize, plane_slot: bool) -> Result<(), String> {
        let Value::Object(o) = v else {
            if let Value::Array(a) = v {
                for c in a {
                    walk(c, from, to, to_class, n, false)?;
                }
            }
            return Ok(());
        };
        // a datum id in a PlaneRef/AxisRef/… variant
        if o.len() == 1 {
            let (k, x) = o.iter().next().map(|(k, x)| (k.clone(), x.clone())).unwrap();
            if DATUM_KEYS.contains(&k.as_str()) && x.is_u64() {
                if let RefItem::Datum(id) = from {
                    if x.as_u64() == Some(*id) {
                        match to {
                            RefItem::Datum(nid) => {
                                let c = to_class.ok_or("Unbekannte neue Referenz")?;
                                if !c.fits(&k) {
                                    return Err(format!("Hier wird eine {} erwartet, die neue Referenz ist eine {}.", key_label(&k), c.label()));
                                }
                                o.insert(k, json!(nid));
                            }
                            RefItem::Face(f) if k == "Datum" => {
                                *v = json!({ "Face": f });
                            }
                            RefItem::Face(f) if k == "Plane" => {
                                *v = json!({ "Surface": { "face": f, "planar": true } });
                            }
                            _ => return Err(format!("Hier wird eine {} erwartet.", key_label(&k))),
                        }
                        *n += 1;
                    }
                }
                return Ok(());
            }
            // PlaneRef::Face holding the face to replace: may become a datum plane
            if k == "Face" {
                if let (Some(f), RefItem::Face(old), RefItem::Datum(nid)) = (x.as_object().and_then(json_face), from, to) {
                    if same_face(&f, old) {
                        if to_class != Some(DatumClass::Plane) {
                            return Err("Hier wird eine Ebene erwartet.".into());
                        }
                        *v = json!({ "Datum": nid });
                        *n += 1;
                        return Ok(());
                    }
                }
            }
        }
        if let Some(f) = json_face(o) {
            if let RefItem::Face(old) = from {
                if same_face(&f, old) {
                    match to {
                        RefItem::Face(nf) => {
                            *v = serde_json::to_value(nf).map_err(|e| e.to_string())?;
                            *n += 1;
                        }
                        _ => return Err(if plane_slot { "Hier wird eine Ebene erwartet.".into() } else { "Hier wird eine Fläche erwartet.".to_string() }),
                    }
                }
            }
            return Ok(());
        }
        if let Some(e) = json_edge(o) {
            if let RefItem::Edge(old) = from {
                if same_edge(&e, old) {
                    match to {
                        RefItem::Edge(ne) => {
                            *v = serde_json::to_value(ne).map_err(|e| e.to_string())?;
                            *n += 1;
                        }
                        _ => return Err("Hier wird eine Kante erwartet.".into()),
                    }
                }
            }
            return Ok(());
        }
        for (_, c) in o.iter_mut() {
            walk(c, from, to, to_class, n, false)?;
        }
        Ok(())
    }
    let mut v = serde_json::to_value(kind).map_err(|e| e.to_string())?;
    let mut n = 0;
    walk(&mut v, from, to, to_class, &mut n, false)?;
    let k = serde_json::from_value(v).map_err(|e| e.to_string())?;
    Ok((k, n))
}

/// The leader's definition with the field at `path` changed by `delta`: a dimension (text)
/// becomes "(old) + delta", a plain number grows by delta.
pub fn bump_field(kind: &FeatureKind, path: &str, delta: f64) -> Result<FeatureKind, String> {
    let mut v = serde_json::to_value(kind).map_err(|e| e.to_string())?;
    let inner = v.as_object_mut().and_then(|o| o.values_mut().next()).ok_or("Feature ohne Definition")?;
    let mut cur = inner;
    for part in path.split('.') {
        cur = match cur {
            serde_json::Value::Object(o) => o.get_mut(part),
            serde_json::Value::Array(a) => part.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
            _ => None,
        }
        .ok_or_else(|| format!("Das Maß „{}“ gibt es im Ausgangs-KE nicht.", path))?;
    }
    match cur {
        serde_json::Value::String(s) => *s = format!("({}) + ({})", s, fmt_num(delta, 9)),
        serde_json::Value::Number(n) => *cur = serde_json::json!(n.as_f64().unwrap_or(0.0) + delta),
        _ => return Err(format!("„{}“ ist kein Maß.", path)),
    }
    serde_json::from_value(v).map_err(|e| format!("Maß „{}“: {}", path, e))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MirrorDef {
    pub plane: Option<PlaneRef>,
    pub features: Vec<u64>,
}

/// One face of imported geometry: vertices (x, y, z, nx, ny, nz) in mm and triangles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportFace {
    pub v: Vec<[f32; 6]>,
    pub t: Vec<[u32; 3]>,
}

/// Geometry read from a neutral file (STEP, STL, OBJ), stored in the part like Creo's import feature.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportDef {
    pub source: String,
    pub format: String,
    pub faces: Vec<ImportFace>,
    /// the exact solid, when the file had one; its face tags are indices into `faces`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<std::sync::Arc<crate::kernel::brep::Body>>,
}

/// Surface (Sammelfläche) features of the Formen / Editieren / Flächen groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfOp {
    Fill,
    Offset,
    Thicken,
    Solidify,
    Merge,
    Trim,
    Intersect,
    Project,
    Extend,
    Split,
    Copy,
    Replace,
    Boundary,
    Style,
    Freestyle,
    Remove,
}

impl SurfOp {
    pub fn name(&self) -> &'static str {
        match self {
            SurfOp::Fill => "Füllen",
            SurfOp::Offset => "Versatz",
            SurfOp::Thicken => "Aufdicken",
            SurfOp::Solidify => "Volumenkörper erzeugen",
            SurfOp::Merge => "Zusammenführen",
            SurfOp::Trim => "Trimmen",
            SurfOp::Intersect => "Schnittpunkt",
            SurfOp::Project => "Projizieren",
            SurfOp::Extend => "Verlängern",
            SurfOp::Split => "Teilen",
            SurfOp::Copy => "Bearbeitbare Kopie",
            SurfOp::Replace => "Ersetzen",
            SurfOp::Boundary => "Berandungsverbund",
            SurfOp::Style => "Stil",
            SurfOp::Freestyle => "Freistil",
            SurfOp::Remove => "Entfernen",
        }
    }
    /// operations whose result is a quilt (the others change the solid or make curves)
    pub fn makes_quilt(&self) -> bool {
        !matches!(self, SurfOp::Thicken | SurfOp::Solidify | SurfOp::Replace | SurfOp::Intersect | SurfOp::Project | SurfOp::Remove)
    }
    pub fn needs_sketch(&self) -> bool {
        matches!(self, SurfOp::Fill | SurfOp::Project)
    }
}

fn d_five() -> Dim {
    Dim::v(5.0)
}
fn style_size() -> [f64; 3] {
    [80.0, 60.0, 40.0]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceDef {
    pub op: SurfOp,
    /// sketch plane (Füllen, Projizieren, Stil, Freistil) or cutting plane (Trimmen, Schnittpunkt, Teilen, Ersetzen)
    #[serde(default)]
    pub plane: Option<PlaneRef>,
    #[serde(default)]
    pub sketch: Sketch,
    /// input quilts or curves (feature ids)
    #[serde(default)]
    pub inputs: Vec<u64>,
    /// solid faces (Versatz, Bearbeitbare Kopie, Ersetzen)
    #[serde(default)]
    pub faces: Vec<FaceRef>,
    #[serde(default = "d_five")]
    pub distance: Dim,
    #[serde(default)]
    pub flip: bool,
    /// Aufdicken / Volumenkörper erzeugen: remove material
    #[serde(default)]
    pub remove: bool,
    /// Stil: 4 × 4 control point heights
    #[serde(default)]
    pub heights: Vec<f64>,
    /// Stil: width, length; Freistil: box size
    #[serde(default = "style_size")]
    pub size: [f64; 3],
    /// Freistil: subdivision level
    #[serde(default)]
    pub level: u32,
}

/// Körper features: a new body, a Boolean between bodies, or a body split by a plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyOp {
    New,
    Union,
    Subtract,
    Intersect,
    Split,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyDef {
    pub op: BodyOp,
    /// body acted on (0 = Körper 1, else the id of the feature that made the body)
    #[serde(default)]
    pub target: u64,
    /// body combined into the target (Boolesche Operationen)
    #[serde(default)]
    pub tool: u64,
    /// Körper teilen: splitting plane
    #[serde(default)]
    pub plane: Option<PlaneRef>,
    #[serde(default)]
    pub flip: bool,
}

/// Flexible Modellierung: direct edits of the solid's faces, regenerated like any feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlexOp {
    /// Verschieben: translate (and rotate) the faces, the neighbours follow
    Move,
    /// Versatz: offset the faces along their normals
    Offset,
    /// Analytische Geometrie ändern: plane position or cylinder radius
    Modify,
    /// Formfläche ersetzen: the faces lie on the target plane
    Replace,
    /// Entfernen: the island / cut disappears, its neighbours close the gap
    Remove,
    /// Spiegeln: a mirrored copy of the island / cut
    Mirror,
    /// Muster: copies of the island / cut along a direction
    Pattern,
}

impl FlexOp {
    pub fn name(self) -> &'static str {
        match self {
            FlexOp::Move => "Verschieben",
            FlexOp::Offset => "Versatz",
            FlexOp::Modify => "Analytisch ändern",
            FlexOp::Replace => "Formfläche ersetzen",
            FlexOp::Remove => "Entfernen",
            FlexOp::Mirror => "Flex-Spiegeln",
            FlexOp::Pattern => "Flex-Muster",
        }
    }
}

/// Direction of a flexible move or pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlexDir {
    /// normal of the first selected face
    Normal,
    X,
    Y,
    Z,
}

impl FlexDir {
    pub const ALL: [FlexDir; 4] = [FlexDir::Normal, FlexDir::X, FlexDir::Y, FlexDir::Z];
    pub fn name(self) -> &'static str {
        match self {
            FlexDir::Normal => "Flächennormale",
            FlexDir::X => "X-Achse",
            FlexDir::Y => "Y-Achse",
            FlexDir::Z => "Z-Achse",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlexDef {
    pub op: FlexOp,
    /// the faces acted on (an island, a cut or single faces)
    pub faces: Vec<FaceRef>,
    /// Verschieben / Muster direction
    pub dir: FlexDir,
    /// Verschieben: distance; Versatz: offset; Analytisch: new offset or radius; Muster: spacing
    pub distance: Dim,
    /// Verschieben: rotation about this axis through the faces' centre (None: no rotation)
    #[serde(default)]
    pub rot_axis: Option<FlexDir>,
    #[serde(default = "flex_zero")]
    pub angle: Dim,
    /// Formfläche ersetzen: target plane; Spiegeln: mirror plane
    #[serde(default)]
    pub target: Option<PlaneRef>,
    /// Muster: number of instances including the original
    #[serde(default = "flex_three")]
    pub count: Dim,
}

fn flex_zero() -> Dim {
    Dim::v(0.0)
}
fn flex_three() -> Dim {
    Dim::v(3.0)
}

impl FlexDef {
    pub fn new(op: FlexOp) -> FlexDef {
        FlexDef { op, faces: vec![], dir: FlexDir::Normal, distance: Dim::v(5.0), rot_axis: None, angle: Dim::v(0.0), target: None, count: Dim::v(3.0) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FeatureKind {
    DatumPlane(DatumPlaneDef),
    DatumAxis(DatumAxisDef),
    DatumPoint(DatumPointDef),
    Csys,
    Sketch(SketchDef),
    Extrude(ExtrudeDef),
    Revolve(RevolveDef),
    Sweep(SweepDef),
    Blend(BlendDef),
    Hole(HoleDef),
    Round(RoundDef),
    Chamfer(ChamferDef),
    Shell(ShellDef),
    Draft(DraftDef),
    Pattern(PatternDef),
    Mirror(MirrorDef),
    Import(ImportDef),
    DatumCsys(CsysDef),
    Rib(RibDef),
    Helix(HelixDef),
    Thread(ThreadDef),
    Curve(CurveDef),
    Surface(SurfaceDef),
    Body(BodyDef),
    Flex(FlexDef),
    /// Blech: sheet metal features (see `model::sheet`)
    Sheet(super::sheet::SheetDef),
}

impl FeatureKind {
    pub fn new_extrude() -> Self {
        FeatureKind::Extrude(ExtrudeDef {
            plane: None,
            sketch: Sketch::default(),
            depth_type: DepthType::Blind,
            depth: Dim::v(20.0),
            side2: Side2::None,
            depth2: Dim::v(10.0),
            flip: false,
            remove: false,
            taper: Dim::v(0.0),
            thin: false,
            thickness: Dim::v(2.0),
            to_ref: None,
            to_point: None,
            to_ref2: None,
            to_point2: None,
            until_face: None,
            surface: false,
            capped: false,
            twist: Dim::v(0.0),
        })
    }
    pub fn new_revolve() -> Self {
        FeatureKind::Revolve(RevolveDef { plane: None, sketch: Sketch::default(), symmetric: false, angle: Dim::v(360.0), angle2: None, flip: false, remove: false, surface: false, capped: false, axis: None, thin: false, thickness: default_revolve_thickness(), axis_edge: None, to_ref: None, to_point: None, to_ref2: None, to_point2: None, thin_side: ThinSide::Both })
    }
    pub fn new_sweep() -> Self {
        FeatureKind::Sweep(SweepDef { plane: None, trajectory: Sketch::default(), section: Sketch::default(), remove: false, mode: SweepMode::Normal, section2: Sketch::default(), surface: false, capped: false, trajectories: vec![], orient: SweepOrient::NormalToTrajectory, orient_dir: None, orient_plane: None, x_traj: None })
    }
    pub fn new_blend() -> Self {
        FeatureKind::Blend(BlendDef { plane: None, sections: vec![Sketch::default()], offsets: vec![], flip: false, remove: false, rotational: false, surface: false, capped: false })
    }
    pub fn new_rotational_blend() -> Self {
        FeatureKind::Blend(BlendDef { plane: None, sections: vec![Sketch::default()], offsets: vec![], flip: false, remove: false, rotational: true, surface: false, capped: false })
    }
    pub fn new_csys() -> Self {
        let z = || Dim::v(0.0);
        FeatureKind::DatumCsys(CsysDef { x: z(), y: z(), z: z(), rx: z(), ry: z(), rz: z() })
    }
    pub fn new_rib() -> Self {
        FeatureKind::Rib(RibDef { plane: None, sketch: Sketch::default(), thickness: Dim::v(4.0), flip: false, side: 0, trajectory: false })
    }
    pub fn new_trajectory_rib() -> Self {
        FeatureKind::Rib(RibDef { plane: None, sketch: Sketch::default(), thickness: Dim::v(4.0), flip: false, side: 0, trajectory: true })
    }
    pub fn new_helix() -> Self {
        FeatureKind::Helix(HelixDef { plane: None, profile: Sketch::default(), section: Sketch::default(), pitch: Dim::v(5.0), left_handed: false, remove: false, pitch_points: vec![], volume: false })
    }
    pub fn new_thread() -> Self {
        FeatureKind::Thread(ThreadDef { face: None, diameter: Dim::v(10.0), pitch: Dim::v(1.5), length: Dim::v(10.0), flip: false })
    }
    pub fn new_surface(op: SurfOp) -> Self {
        FeatureKind::Surface(SurfaceDef {
            op,
            plane: None,
            sketch: Sketch::default(),
            inputs: vec![],
            faces: vec![],
            distance: Dim::v(if op == SurfOp::Extend { 10.0 } else { 5.0 }),
            flip: false,
            remove: false,
            heights: vec![0.0; 16],
            size: style_size(),
            level: 2,
        })
    }
    pub fn new_body(op: BodyOp) -> Self {
        FeatureKind::Body(BodyDef { op, target: 0, tool: 0, plane: None, flip: false })
    }
    pub fn new_curve() -> Self {
        FeatureKind::Curve(CurveDef { points: vec![], spline: true })
    }
    pub fn new_sketch() -> Self {
        FeatureKind::Sketch(SketchDef { plane: None, sketch: Sketch::default() })
    }
    pub fn new_hole() -> Self {
        FeatureKind::Hole(HoleDef {
            plane: None,
            x: Dim::v(0.0),
            y: Dim::v(0.0),
            ty: HoleType::Simple,
            diameter: Dim::v(10.0),
            through_all: false,
            depth: Dim::v(20.0),
            drill_tip: true,
            cb_diameter: Dim::v(18.0),
            cb_depth: Dim::v(6.0),
            cs_diameter: Dim::v(20.0),
            cs_angle: Dim::v(90.0),
            flip: false,
            standard: ThreadStd::Iso,
            size: "M6".into(),
            tapped: true,
            fit: HoleFit::Medium,
            thread_depth: Dim::v(12.0),
            offset_x: None,
            offset_y: None,
            depth_type: DepthType::Blind,
            depth_ref: None,
            sketched: false,
            sketch: Sketch::default(),
            lightweight: false,
            placement: HolePlacement::Linear,
            axis_ref: None,
            angle_ref: None,
            angle: Dim::v(0.0),
            point_ref: None,
            orient_ref: None,
            orient_normal: false,
            note: true,
        })
    }
    pub fn new_round() -> Self {
        FeatureKind::Round(RoundDef { sets: vec![RoundSet::new(3.0)], transitions: vec![], surface: false, fine: false })
    }
    pub fn new_chamfer() -> Self {
        FeatureKind::Chamfer(ChamferDef {
            primary: ChamferSet::new(2.0),
            additional_sets: vec![],
            corner: false,
            transitions: vec![],
            surface: false,
        })
    }
    pub fn new_shell() -> Self {
        FeatureKind::Shell(ShellDef::new(vec![], Dim::v(2.0)))
    }
    pub fn new_draft() -> Self {
        FeatureKind::Draft(DraftDef { faces: vec![], hinge: None, angle: Dim::v(5.0), flip: false, angle2: None })
    }
    pub fn new_pattern() -> Self {
        FeatureKind::Pattern(PatternDef {
            features: vec![],
            kind: PatternKind::Direction,
            dir1: AxisRef::WorldX,
            count1: Dim::v(3.0),
            spacing1: Dim::v(20.0),
            use_dir2: false,
            dir2: AxisRef::WorldZ,
            count2: Dim::v(2.0),
            spacing2: Dim::v(20.0),
            axis: AxisRef::WorldY,
            axis_count: Dim::v(6.0),
            axis_angle: Dim::v(60.0),
            sketch_plane: None,
            sketch: Sketch::default(),
            fill_grid: FillGrid::Square,
            fill_spacing: Dim::v(20.0),
            fill_margin: Dim::v(0.0),
            fill_rotation: Dim::v(0.0),
            curve_count: Dim::v(5.0),
            curve_by_spacing: false,
            curve_spacing: Dim::v(20.0),
            curve_follow: false,
            excluded: vec![],
            dim_incs: vec![],
            point_ids: vec![],
            ref_pattern: None,
            table: vec![[20.0, 0.0, 0.0], [40.0, 0.0, 0.0]],
        })
    }
    pub fn new_mirror() -> Self {
        FeatureKind::Mirror(MirrorDef { plane: None, features: vec![] })
    }
    pub fn new_plane() -> Self {
        FeatureKind::DatumPlane(DatumPlaneDef::builtin(PlaneKind::Offset))
    }
    pub fn new_axis() -> Self {
        FeatureKind::DatumAxis(DatumAxisDef::new(AxisKind::TwoPlanes))
    }
    pub fn new_point() -> Self {
        FeatureKind::DatumPoint(DatumPointDef::xyz(0.0, 0.0, 0.0))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            FeatureKind::DatumPlane(_) => "Bezugsebene",
            FeatureKind::DatumAxis(_) => "Bezugsachse",
            FeatureKind::DatumPoint(_) => "Bezugspunkt",
            FeatureKind::Csys => "Koordinatensystem",
            FeatureKind::Sketch(_) => "Skizze",
            FeatureKind::Extrude(d) => {
                if d.remove {
                    "Profil (Schnitt)"
                } else {
                    "Profil"
                }
            }
            FeatureKind::Revolve(d) => {
                if d.remove {
                    "Drehen (Schnitt)"
                } else {
                    "Drehen"
                }
            }
            FeatureKind::Sweep(d) => {
                if d.remove {
                    "Zug (Schnitt)"
                } else {
                    "Zug"
                }
            }
            FeatureKind::Blend(d) => match (d.rotational, d.remove) {
                (false, false) => "Verbund",
                (false, true) => "Verbund (Schnitt)",
                (true, false) => "Rotationsverbund",
                (true, true) => "Rotationsverbund (Schnitt)",
            },
            FeatureKind::Hole(_) => "Bohrung",
            FeatureKind::Round(_) => "Rundung",
            FeatureKind::Chamfer(_) => "Fase",
            FeatureKind::Shell(_) => "Schale",
            FeatureKind::Draft(_) => "Formschräge",
            FeatureKind::Pattern(_) => "Muster",
            FeatureKind::Mirror(_) => "Spiegeln",
            FeatureKind::Import(_) => "Import-KE",
            FeatureKind::DatumCsys(_) => "Koordinatensystem",
            FeatureKind::Rib(_) => "Profilrippe",
            FeatureKind::Helix(d) => {
                if d.remove {
                    "Spiralzug (Schnitt)"
                } else {
                    "Spiralzug"
                }
            }
            FeatureKind::Thread(_) => "Kosmetisches Gewinde",
            FeatureKind::Curve(_) => "Bezugskurve",
            FeatureKind::Surface(d) => d.op.name(),
            FeatureKind::Body(d) => match d.op {
                BodyOp::New => "Körper",
                BodyOp::Split => "Körper teilen",
                _ => "Boolesche Operation",
            },
            FeatureKind::Flex(d) => d.op.name(),
            FeatureKind::Sheet(d) => d.op.name(),
        }
    }

    pub fn prefix(&self) -> &'static str {
        match self {
            FeatureKind::DatumPlane(_) => "DTM",
            FeatureKind::DatumAxis(_) => "A_",
            FeatureKind::DatumPoint(_) => "PNT",
            FeatureKind::Csys => "CS",
            FeatureKind::Sketch(_) => "Skizze ",
            FeatureKind::Extrude(_) => "Profil ",
            FeatureKind::Revolve(_) => "Drehen ",
            FeatureKind::Sweep(_) => "Zug ",
            FeatureKind::Blend(d) => {
                if d.rotational {
                    "Rotationsverbund "
                } else {
                    "Verbund "
                }
            }
            FeatureKind::Hole(_) => "Bohrung ",
            FeatureKind::Round(_) => "Rundung ",
            FeatureKind::Chamfer(_) => "Fase ",
            FeatureKind::Shell(_) => "Schale ",
            FeatureKind::Draft(_) => "Formschräge ",
            FeatureKind::Pattern(_) => "Muster ",
            FeatureKind::Mirror(_) => "Spiegeln ",
            FeatureKind::Import(_) => "Import ",
            FeatureKind::DatumCsys(_) => "CS",
            FeatureKind::Rib(_) => "Rippe ",
            FeatureKind::Helix(_) => "Spiralzug ",
            FeatureKind::Thread(_) => "Gewinde ",
            FeatureKind::Curve(_) => "Kurve ",
            FeatureKind::Surface(d) => match d.op {
                SurfOp::Fill => "Füllen ",
                SurfOp::Offset => "Versatz ",
                SurfOp::Thicken => "Aufdicken ",
                SurfOp::Solidify => "Volumenkörper erzeugen ",
                SurfOp::Merge => "Zusammenführen ",
                SurfOp::Trim => "Trimmen ",
                SurfOp::Intersect => "Schnittpunkt ",
                SurfOp::Project => "Projizieren ",
                SurfOp::Extend => "Verlängern ",
                SurfOp::Split => "Teilen ",
                SurfOp::Copy => "Kopie ",
                SurfOp::Replace => "Ersetzen ",
                SurfOp::Remove => "Entfernen ",
                SurfOp::Boundary => "Berandungsverbund ",
                SurfOp::Style => "Stil ",
                SurfOp::Freestyle => "Freistil ",
            },
            FeatureKind::Body(d) => match d.op {
                BodyOp::New => "Körper ",
                BodyOp::Split => "Körper teilen ",
                _ => "Boolesche Operation ",
            },
            FeatureKind::Flex(d) => match d.op {
                FlexOp::Move => "Verschieben ",
                FlexOp::Offset => "Versatz ",
                FlexOp::Modify => "Analytisch ändern ",
                FlexOp::Replace => "Formfläche ersetzen ",
                FlexOp::Remove => "Entfernen ",
                FlexOp::Mirror => "Flex-Spiegeln ",
                FlexOp::Pattern => "Flex-Muster ",
            },
            FeatureKind::Sheet(d) => d.op.prefix(),
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            FeatureKind::DatumPlane(_) => "▱",
            FeatureKind::DatumAxis(_) => "╱",
            FeatureKind::DatumPoint(_) => "✕",
            FeatureKind::Csys => "⌖",
            FeatureKind::Sketch(_) => "✎",
            FeatureKind::Extrude(_) => "▣",
            FeatureKind::Revolve(_) => "⟳",
            FeatureKind::Sweep(_) => "∿",
            FeatureKind::Blend(_) => "⧈",
            FeatureKind::Hole(_) => "◎",
            FeatureKind::Round(_) => "◜",
            FeatureKind::Chamfer(_) => "◸",
            FeatureKind::Shell(_) => "☐",
            FeatureKind::Draft(_) => "⏢",
            FeatureKind::Pattern(_) => "⁙",
            FeatureKind::Mirror(_) => "⇋",
            FeatureKind::Import(_) => "⇩",
            FeatureKind::DatumCsys(_) => "⌖",
            FeatureKind::Rib(_) => "◢",
            FeatureKind::Helix(_) => "⌇",
            FeatureKind::Thread(_) => "≋",
            FeatureKind::Curve(_) => "∼",
            FeatureKind::Surface(_) => "◇",
            FeatureKind::Body(_) => "■",
            FeatureKind::Flex(_) => "⇲",
            FeatureKind::Sheet(_) => "⌐",
        }
    }

    pub fn produces_tool(&self) -> bool {
        matches!(
            self,
            FeatureKind::Extrude(_) | FeatureKind::Revolve(_) | FeatureKind::Sweep(_) | FeatureKind::Blend(_) | FeatureKind::Hole(_) | FeatureKind::Rib(_) | FeatureKind::Helix(_)
        )
    }

    pub fn is_datum(&self) -> bool {
        matches!(
            self,
            FeatureKind::DatumPlane(_)
                | FeatureKind::DatumAxis(_)
                | FeatureKind::DatumPoint(_)
                | FeatureKind::Csys
                | FeatureKind::Sketch(_)
                | FeatureKind::DatumCsys(_)
                | FeatureKind::Curve(_)
        )
    }

    /// Profil and Drehen can also take an existing sketch as their section.
    pub fn accepts_sketch(&self) -> bool {
        matches!(self, FeatureKind::Extrude(_) | FeatureKind::Revolve(_))
    }

    pub fn has_sketch(&self) -> bool {
        matches!(
            self,
            FeatureKind::Sketch(_)
                | FeatureKind::Extrude(_)
                | FeatureKind::Revolve(_)
                | FeatureKind::Sweep(_)
                | FeatureKind::Blend(_)
                | FeatureKind::Rib(_)
                | FeatureKind::Helix(_)
        ) || matches!(self, FeatureKind::Surface(d) if d.op.needs_sketch())
    }

    pub fn sketch_plane(&self) -> Option<PlaneRef> {
        match self {
            FeatureKind::Extrude(d) => d.plane,
            FeatureKind::Revolve(d) => d.plane,
            FeatureKind::Sweep(d) => d.plane,
            FeatureKind::Blend(d) => d.plane,
            FeatureKind::Sketch(d) => d.plane,
            FeatureKind::Rib(d) => d.plane,
            FeatureKind::Helix(d) => d.plane,
            FeatureKind::Pattern(d) if matches!(d.kind, PatternKind::Fill | PatternKind::Curve | PatternKind::Point) => d.sketch_plane,
            FeatureKind::Surface(d) if d.op.needs_sketch() => d.plane,
            _ => None,
        }
    }

    pub fn set_sketch_plane(&mut self, r: PlaneRef) {
        match self {
            FeatureKind::Extrude(d) => {
                d.plane = Some(r);
                if matches!(r, PlaneRef::Face(_)) && d.remove {
                    d.flip = true;
                }
            }
            FeatureKind::Revolve(d) => d.plane = Some(r),
            FeatureKind::Sweep(d) => d.plane = Some(r),
            FeatureKind::Blend(d) => d.plane = Some(r),
            FeatureKind::Sketch(d) => d.plane = Some(r),
            FeatureKind::Rib(d) => d.plane = Some(r),
            FeatureKind::Helix(d) => d.plane = Some(r),
            FeatureKind::Pattern(d) => d.sketch_plane = Some(r),
            FeatureKind::Surface(d) => d.plane = Some(r),
            FeatureKind::Body(d) => d.plane = Some(r),
            _ => {}
        }
    }

    /// Replaces the feature ids `references` lists (and the owners stored with faces and edges)
    /// by `f` of them: after a feature had to take another id.
    pub fn renumber(&mut self, f: &dyn Fn(u64) -> u64) {
        use serde_json::Value;
        // ids of generated axes are feature · 1000 + number
        fn axis(id: u64, f: &dyn Fn(u64) -> u64) -> u64 {
            if id >= 1000 {
                f(id / 1000) * 1000 + id % 1000
            } else {
                f(id)
            }
        }
        const IDS: [&str; 16] = ["point_ref", "d_ref", "features", "points", "inputs", "point_ids", "csys", "target", "tool", "to_point", "to_point2", "ref_pattern", "sketch_ref", "owner", "owners", "Point"];
        fn walk(v: &mut Value, f: &dyn Fn(u64) -> u64) {
            match v {
                // a sketch numbers its own points and lines
                Value::Object(o) if o.contains_key("entities") && o.contains_key("constraints") => {}
                Value::Object(o) => {
                    for (k, x) in o.iter_mut() {
                        let key = k.as_str();
                        match x {
                            Value::Number(n) if n.is_u64() => {
                                let id = n.as_u64().unwrap();
                                if key == "Axis" {
                                    *x = axis(id, f).into();
                                } else if key == "Datum" || key == "Plane" || IDS.contains(&key) {
                                    *x = f(id).into();
                                }
                            }
                            // lists of ids (the points of a sketch are objects, not numbers)
                            Value::Array(a) if IDS.contains(&key) && a.iter().all(|y| y.is_u64()) => a.iter_mut().for_each(|y| *y = f(y.as_u64().unwrap()).into()),
                            _ => walk(x, f),
                        }
                    }
                }
                Value::Array(a) => a.iter_mut().for_each(|x| walk(x, f)),
                _ => {}
            }
        }
        if let Ok(mut v) = serde_json::to_value(&*self) {
            walk(&mut v, f);
            if let Ok(k) = serde_json::from_value(v) {
                *self = k;
            }
        }
    }

    /// Feature ids this feature depends on.
    pub fn references(&self) -> Vec<u64> {
        let mut out = vec![];
        let plane = |p: &Option<PlaneRef>, out: &mut Vec<u64>| {
            if let Some(PlaneRef::Datum(id)) = p {
                out.push(*id)
            }
        };
        let axis = |a: &AxisRef, out: &mut Vec<u64>| {
            if let AxisRef::Axis(id) = a {
                out.push(if *id >= 1000 { id / 1000 } else { *id })
            }
        };
        match self {
            FeatureKind::DatumPlane(d) => {
                plane(&d.reference, &mut out);
                plane(&d.reference2, &mut out);
                if let Some(a) = &d.axis {
                    axis(a, &mut out)
                }
                out.extend(&d.points);
            }
            FeatureKind::DatumAxis(d) => {
                plane(&d.p1, &mut out);
                plane(&d.p2, &mut out);
                out.extend(&d.points);
            }
            FeatureKind::DatumPoint(d) => {
                out.extend(d.csys);
                plane(&d.plane, &mut out);
                if let Some(a) = &d.axis {
                    axis(a, &mut out)
                }
            }
            FeatureKind::Sketch(d) => plane(&d.plane, &mut out),
            FeatureKind::Extrude(d) => {
                plane(&d.plane, &mut out);
                // end references count only while the depth option uses them
                if d.depth_type == DepthType::ToSelected {
                    plane(&d.to_ref, &mut out);
                    out.extend(d.to_point);
                }
                if d.side2 == Side2::ToSelected && d.depth_type != DepthType::Symmetric {
                    plane(&d.to_ref2, &mut out);
                    out.extend(d.to_point2);
                }
            }
            FeatureKind::Revolve(d) => plane(&d.plane, &mut out),
            FeatureKind::Sweep(d) => plane(&d.plane, &mut out),
            FeatureKind::Blend(d) => plane(&d.plane, &mut out),
            FeatureKind::Hole(d) => {
                plane(&d.plane, &mut out);
                if d.depth_type == DepthType::ToSelected {
                    plane(&d.depth_ref, &mut out);
                }
                plane(&d.offset_x, &mut out);
                plane(&d.offset_y, &mut out);
            }
            FeatureKind::Draft(d) => plane(&d.hinge, &mut out),
            FeatureKind::Pattern(d) => {
                out.extend(&d.features);
                axis(&d.dir1, &mut out);
                axis(&d.dir2, &mut out);
                axis(&d.axis, &mut out);
                plane(&d.sketch_plane, &mut out);
                if d.kind == PatternKind::Point {
                    out.extend(&d.point_ids);
                }
                if d.kind == PatternKind::Reference {
                    out.extend(d.ref_pattern);
                }
            }
            FeatureKind::Mirror(d) => {
                plane(&d.plane, &mut out);
                out.extend(&d.features);
            }
            FeatureKind::Rib(d) => plane(&d.plane, &mut out),
            FeatureKind::Helix(d) => plane(&d.plane, &mut out),
            FeatureKind::Curve(d) => out.extend(&d.points),
            FeatureKind::Surface(d) => {
                plane(&d.plane, &mut out);
                out.extend(&d.inputs);
            }
            FeatureKind::Body(d) => {
                plane(&d.plane, &mut out);
                out.extend([d.target, d.tool].into_iter().filter(|b| *b != 0));
            }
            FeatureKind::Sheet(d) => {
                if let super::sheet::SheetOp::Wall(w) = &d.op {
                    plane(&w.plane, &mut out);
                    out.extend(w.sketch_ref);
                }
            }
            _ => {}
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    pub id: u64,
    pub name: String,
    pub suppressed: bool,
    pub hidden: bool,
    pub kind: FeatureKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Parameter {
    pub name: String,
    pub expr: String,
    pub note: String,
    /// Real (default), Ganzzahl, Text or Ja/Nein
    #[serde(default, skip_serializing_if = "ParamType::is_real")]
    pub kind: ParamType,
    /// Einheit eines Real-Parameters ("mm", "in", "deg", "kg", "N", "MPa" …): the value is given
    /// in it and used in the model's units (mmNs, degrees); empty: no unit
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
}

impl Parameter {
    pub fn new(name: &str, expr: &str) -> Parameter {
        Parameter { name: name.into(), expr: expr.into(), note: String::new(), kind: ParamType::Real, unit: String::new() }
    }
}

/// Type of a parameter, as Creo's Real Number / Integer / String / Yes No.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ParamType {
    #[default]
    Real,
    Integer,
    String,
    YesNo,
}

impl ParamType {
    pub const ALL: [(ParamType, &'static str); 4] = [(ParamType::Real, "Reelle Zahl"), (ParamType::Integer, "Ganzzahl"), (ParamType::String, "Zeichenkette"), (ParamType::YesNo, "Ja/Nein")];
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|k| k.0 == self).map(|k| k.1).unwrap_or("")
    }
    fn is_real(&self) -> bool {
        *self == ParamType::Real
    }
}

/// Result of evaluating parameters and relations.
#[derive(Clone, Debug, Default)]
pub struct Evaluated {
    pub vars: Vars,
    /// string parameters by upper-case name
    pub strings: expr::Strs,
    pub errors: Vec<String>,
}

/// A family table column: a parameter value or whether a feature is present.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FamilyColumn {
    Parameter(String),
    Feature(u64),
}

/// One row of the family table; a value of `*` keeps the generic's value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FamilyInstance {
    pub name: String,
    pub values: Vec<String>,
}

/// Creo's family table: instances of the generic part that differ in parameters and features.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FamilyTable {
    pub columns: Vec<FamilyColumn>,
    pub instances: Vec<FamilyInstance>,
    /// The instance shown in the graphics window (None = generic).
    #[serde(default)]
    pub active: Option<usize>,
}

impl FamilyTable {
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// True for the family table's "feature present" values (Creo's Y / German J).
pub fn family_yes(v: &str) -> bool {
    matches!(v.trim().to_uppercase().as_str(), "J" | "Y" | "JA" | "YES" | "1")
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    pub color: [f32; 3],
    pub opacity: f32,
    pub shininess: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { color: [0.74, 0.76, 0.79], opacity: 1.0, shininess: 0.45 }
    }
}

/// Publiziergeometrie: a named set of surfaces, edges and datum references of the part that
/// other models may copy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PublishedGeom {
    pub name: String,
    pub faces: Vec<crate::kernel::topology::FaceRef>,
    pub edges: usize,
    pub refs: Vec<u64>,
}

/// Target for augmented-reality publishing (Werkzeuge ▸ Ziel): a spatial target or a ThingMark
/// on one side of the model's bounding box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArTarget {
    pub thing: bool,
    pub side: u8,
    pub offset: f64,
    pub width: f64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelData {
    /// globally unique id of this document, kept when it is renamed or copied into an assembly
    /// (empty until it takes part in a collaboration session)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uid: String,
    pub name: String,
    pub features: Vec<Feature>,
    pub parameters: Vec<Parameter>,
    /// names (upper case) of the parameters marked "Ausweisen" / "Eingeschränkt"
    #[serde(default)]
    pub designated: Vec<String>,
    #[serde(default)]
    pub restricted: Vec<String>,
    #[serde(default)]
    pub ar_targets: Vec<ArTarget>,
    #[serde(default)]
    pub published: Vec<PublishedGeom>,
    pub relations: String,
    pub next_id: u64,
    pub appearance: Appearance,
    /// Material colours of imported component features in a populated board.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub feature_colors: std::collections::BTreeMap<u64, [f32; 3]>,
    /// kg/mm³
    pub density: f64,
    pub insert_index: Option<usize>,
    #[serde(default)]
    pub family: FamilyTable,
    /// Named orientations saved in the part (Ansicht ▸ Neu orientieren ▸ Gespeicherte Orientierungen).
    #[serde(default = "default_views")]
    pub views: Vec<SavedView>,
    /// Kombinations-Zustände (Anmerkungen erstellen): orientation and display kept together.
    #[serde(default)]
    pub combos: Vec<ComboState>,
    /// Standard Alle as last updated (None: standard orientation, fitted)
    #[serde(default)]
    pub combo_default: Option<ComboState>,
    /// 3D annotations (Anmerkungen erstellen) and the Anmerkungs-KEs grouping them.
    #[serde(default)]
    pub annots: Vec<Annot3>,
    #[serde(default)]
    pub annot_groups: Vec<AnnotGroup>,
    /// body each feature adds to (missing = Körper 1); new features go into `default_body`
    #[serde(default)]
    pub feature_body: std::collections::HashMap<u64, u64>,
    #[serde(default)]
    pub default_body: u64,
    /// Komponentenschnittstelle: placement references offered when the part is assembled
    #[serde(default)]
    pub interface: Vec<IfaceItem>,
    /// Live-Simulation studies and the one being worked on
    #[serde(default)]
    pub sims: Vec<super::sim::Study>,
    #[serde(default)]
    pub sim_active: usize,
    /// Anwendungen: weld seams, the embedded worksheet, tolerance stack-ups
    #[serde(default)]
    pub apps: crate::apps::AppsData,
}

/// One reference of the component interface and the constraint it takes part in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IfaceItem {
    pub ty: super::assembly::AsmCType,
    pub r: IfaceRef,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum IfaceRef {
    Plane(u64),
    Axis(u64),
    Point(u64),
    Surface { face: FaceRef, planar: bool },
}

/// What a 3D annotation is attached to, kept by geometry so it survives regeneration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ARef {
    /// a face, found again by a point on it and its normal
    Face {
        p: glam::DVec3,
        n: glam::DVec3,
    },
    /// an edge, found again as the one passing nearest this point
    Edge {
        p: glam::DVec3,
    },
    Plane(u64),
    Axis(u64),
    Point(u64),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AnnotKind {
    /// driven dimension (Bemaßung) or reference dimension (Referenzbemaßung), optional ± tolerance (upper, lower)
    Dim {
        reference: bool,
        tol: Option<(f64, f64)>,
    },
    /// ordinate dimension measured from a base plane
    Ordinate {
        base: ARef,
    },
    Note {
        text: String,
    },
    Finish {
        kind: super::drawing::FinishKind,
        value: String,
    },
    Datum {
        letter: String,
    },
    DatumTarget {
        label: String,
    },
    Gtol {
        ch: super::drawing::GChar,
        diameter: bool,
        value: f64,
        mat: super::drawing::MatCond,
        datums: Vec<String>,
    },
}

/// A 3D annotation: its kind, the geometry it refers to and where its text sits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annot3 {
    pub id: u64,
    pub kind: AnnotKind,
    pub refs: Vec<ARef>,
    pub pos: glam::DVec3,
    /// annotation plane it was placed on
    pub plane: String,
    /// Anmerkungs-KE it belongs to
    pub group: Option<u64>,
}

/// Anmerkungs-KE (or Bezugsziel-Anmerkungs-KE): a named group of annotations in the model tree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnnotGroup {
    pub id: u64,
    pub name: String,
    pub datum_target: bool,
}

/// A Kombinations-Zustand: the view (orientation, centre, zoom) and display settings it restores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComboState {
    pub name: String,
    pub rot: glam::DQuat,
    pub target: glam::DVec3,
    pub scale: f64,
    /// index into the app's display styles
    pub style: u8,
    pub transparent: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedView {
    pub name: String,
    pub rot: glam::DQuat,
}

/// The HTL start part ships with the saved orientation GOODVIEW (a trimetric view).
pub fn default_views() -> Vec<SavedView> {
    vec![SavedView {
        name: "GOODVIEW".into(),
        rot: glam::DQuat::from_axis_angle(glam::DVec3::Y, 30f64.to_radians()) * glam::DQuat::from_axis_angle(glam::DVec3::X, -(22f64.to_radians())),
    }]
}

pub const FRONT_ID: u64 = 1;
pub const TOP_ID: u64 = 2;
pub const RIGHT_ID: u64 = 3;
pub const CSYS_ID: u64 = 4;

impl ModelData {
    pub fn new_part(name: &str) -> ModelData {
        let f = |id, name: &str, kind| Feature { id, name: name.into(), suppressed: false, hidden: false, kind };
        ModelData {
            uid: String::new(),
            name: name.into(),
            features: vec![
                // names of the German Creo start part (HTL template)
                f(CSYS_ID, "BASIS", FeatureKind::Csys),
                f(RIGHT_ID, "RECHTS", FeatureKind::DatumPlane(DatumPlaneDef::builtin(PlaneKind::Right))),
                f(TOP_ID, "OBEN", FeatureKind::DatumPlane(DatumPlaneDef::builtin(PlaneKind::Top))),
                f(FRONT_ID, "VORNE", FeatureKind::DatumPlane(DatumPlaneDef::builtin(PlaneKind::Front))),
            ],
            parameters: vec![],
            relations: String::new(),
            designated: vec![],
            restricted: vec![],
            ar_targets: vec![],
            published: vec![],
            next_id: 10,
            appearance: Appearance::default(),
            feature_colors: Default::default(),
            density: 7.85e-6,
            insert_index: None,
            family: FamilyTable::default(),
            views: default_views(),
            combos: vec![],
            combo_default: None,
            annots: vec![],
            annot_groups: vec![],
            feature_body: Default::default(),
            default_body: 0,
            interface: vec![],
            sims: vec![],
            sim_active: 0,
            apps: Default::default(),
        }
    }

    /// A new part from the start-part template: the default datums plus the axes A_X, A_Y, A_Z
    /// through BASIS, like the HTL Creo template.
    pub fn new_part_template(name: &str) -> ModelData {
        let mut m = ModelData::new_part(name);
        for (i, n) in ["A_X", "A_Y", "A_Z"].iter().enumerate() {
            let kind = FeatureKind::DatumAxis(DatumAxisDef { world: i as u8, ..DatumAxisDef::new(AxisKind::World) });
            m.features.push(Feature { id: 5 + i as u64, name: n.to_string(), suppressed: false, hidden: false, kind });
        }
        m
    }

    /// What a datum id is (for Referenzen ersetzen): datum plane, datum axis or datum point;
    /// an id that is no feature (a hole's axis) counts as an axis.
    pub fn datum_class(&self, id: u64) -> Option<DatumClass> {
        match self.feature(id).map(|f| &f.kind) {
            Some(FeatureKind::DatumPlane(_)) => Some(DatumClass::Plane),
            Some(FeatureKind::DatumAxis(_)) => Some(DatumClass::Axis),
            Some(FeatureKind::DatumPoint(_)) => Some(DatumClass::Point),
            Some(_) => None,
            None => Some(DatumClass::Axis),
        }
    }

    /// Referenzen ersetzen: every use of `from` in the features `only` (all features when empty)
    /// becomes `to`. The new reference must come from a feature before each changed one (no
    /// reference to a later feature or to itself). Returns the changed features; an error when
    /// none uses `from` or a use cannot take `to`.
    pub fn replace_references(&mut self, from: &RefItem, to: &RefItem, only: &[u64]) -> Result<Vec<u64>, String> {
        if from == to {
            return Err("Alte und neue Referenz sind gleich.".into());
        }
        let to_class = match to {
            RefItem::Datum(id) => Some(self.datum_class(*id).ok_or("Die neue Referenz ist kein Bezugselement (Ebene, Achse, Punkt).")?),
            _ => None,
        };
        // features the new reference comes from
        let sources: Vec<u64> = match to {
            RefItem::Datum(id) => vec![*id],
            RefItem::Face(f) => f.owner.into_iter().collect(),
            RefItem::Edge(e) => e.owners.map(|o| o.to_vec()).unwrap_or_default(),
        };
        let index = |id: u64| self.features.iter().position(|f| f.id == id);
        let mut changed = vec![];
        let mut new_kinds = vec![];
        for (i, f) in self.features.iter().enumerate() {
            if !only.is_empty() && !only.contains(&f.id) {
                continue;
            }
            if !list_refs(&f.kind).iter().any(|r| match (r, from) {
                (RefItem::Datum(a), RefItem::Datum(b)) => a == b,
                (RefItem::Face(a), RefItem::Face(b)) => same_face(a, b),
                (RefItem::Edge(a), RefItem::Edge(b)) => same_edge(a, b),
                _ => false,
            }) {
                continue;
            }
            for s in &sources {
                match index(*s) {
                    Some(k) if k >= i => {
                        return Err(format!(
                            "{}: die neue Referenz stammt von „{}“, das {} kommt – das gäbe einen Bezug nach vorn.",
                            f.name,
                            self.features[k].name,
                            if k == i { "das KE selbst ist und nicht davor" } else { "erst danach" }
                        ))
                    }
                    _ => {}
                }
            }
            let (k, n) = replace_ref(&f.kind, from, to, to_class).map_err(|e| format!("{}: {}", f.name, e))?;
            if n > 0 {
                changed.push(f.id);
                new_kinds.push((i, k));
            }
        }
        if changed.is_empty() {
            return Err("Kein KE verwendet die alte Referenz.".into());
        }
        for (i, k) in new_kinds {
            self.features[i].kind = k;
        }
        Ok(changed)
    }

    /// A short readable name of a reference.
    pub fn ref_label(&self, r: &RefItem) -> String {
        let owner = |id: Option<u64>| id.and_then(|i| self.feature(i)).map(|f| format!(" von {}", f.name)).unwrap_or_default();
        match r {
            RefItem::Datum(id) => match self.feature(*id) {
                Some(f) => format!("{} {}", self.datum_class(*id).map(|c| c.label()).unwrap_or("Bezug"), f.name),
                None => format!("Achse {}", id),
            },
            RefItem::Face(f) => format!("Fläche ({:.1}, {:.1}, {:.1}){}", f.point.x, f.point.y, f.point.z, owner(f.owner)),
            RefItem::Edge(e) => format!("Kante ({:.1}, {:.1}, {:.1}){}", e.m.x, e.m.y, e.m.z, owner(e.owners.map(|o| o[0]))),
        }
    }

    pub fn feature(&self, id: u64) -> Option<&Feature> {
        self.features.iter().find(|f| f.id == id)
    }
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.features.iter().position(|f| f.id == id)
    }

    pub fn next_name(&self, kind: &FeatureKind) -> String {
        let p = kind.prefix();
        (1..).map(|n| format!("{}{}", p, n)).find(|c| !self.features.iter().any(|f| &f.name == c)).unwrap()
    }

    /// The part as instance `i` of its family table: parameters and feature suppression taken
    /// from the instance row, without a family table of its own.
    pub fn instance(&self, i: usize) -> Result<ModelData, String> {
        let inst = self.family.instances.get(i).ok_or("Die Instanz existiert nicht.")?;
        let mut m = self.clone();
        m.family = FamilyTable::default();
        m.name = inst.name.clone();
        for (col, v) in self.family.columns.iter().zip(&inst.values) {
            let v = v.trim();
            if v.is_empty() || v == "*" {
                continue;
            }
            match col {
                FamilyColumn::Parameter(name) => {
                    let p = m.parameters.iter_mut().find(|p| p.name.eq_ignore_ascii_case(name)).ok_or(format!("Parameter {} fehlt.", name))?;
                    p.expr = v.to_string();
                }
                FamilyColumn::Feature(id) => {
                    if let Some(f) = m.features.iter_mut().find(|f| f.id == *id) {
                        f.suppressed = !family_yes(v);
                    }
                }
            }
        }
        Ok(m)
    }

    /// The model as shown: the active family table instance, or the generic.
    pub fn shown(&self) -> std::borrow::Cow<'_, ModelData> {
        match self.family.active.and_then(|i| self.instance(i).ok()) {
            Some(m) => std::borrow::Cow::Owned(m),
            None => std::borrow::Cow::Borrowed(self),
        }
    }

    /// Evaluate parameters, then relations, into a variable table.
    pub fn evaluate_parameters(&self) -> (Vars, Vec<String>) {
        let e = self.evaluate_all();
        (e.vars, e.errors)
    }

    /// The type a parameter is evaluated as: a Real whose value is quoted text (older files
    /// wrote string parameters so) counts as a string.
    fn param_type(p: &Parameter) -> ParamType {
        if p.kind == ParamType::Real && p.expr.trim_start().starts_with('"') {
            ParamType::String
        } else {
            p.kind
        }
    }

    /// Parameters (in dependency order, so they may refer to later ones; cycles are reported),
    /// then the relations in order.
    pub fn evaluate_all(&self) -> Evaluated {
        let mut vars = Vars::new();
        let mut strs = expr::Strs::new();
        let mut errors = vec![];
        let names: Vec<String> = self.parameters.iter().map(|p| p.name.to_uppercase()).collect();
        let deps: Vec<Vec<usize>> = self
            .parameters
            .iter()
            .map(|p| {
                if Self::param_type(p) == ParamType::String && !p.expr.trim_start().starts_with('"') {
                    return vec![];
                }
                expr::identifiers(&p.expr).iter().filter_map(|n| names.iter().position(|m| m == n)).collect()
            })
            .collect();
        let n = self.parameters.len();
        let mut done = vec![false; n];
        let mut order = vec![];
        loop {
            match (0..n).find(|&i| !done[i] && deps[i].iter().all(|&d| done[d])) {
                Some(i) => {
                    done[i] = true;
                    order.push(i);
                }
                None => break,
            }
        }
        if order.len() < n {
            // the rest lie on or behind a cycle: name one cycle
            let rest: Vec<usize> = (0..n).filter(|&i| !done[i]).collect();
            let mut path = vec![rest[0]];
            loop {
                let cur = *path.last().unwrap();
                let next = deps[cur].iter().copied().find(|d| !done[*d]).unwrap_or(cur);
                if let Some(k) = path.iter().position(|&x| x == next) {
                    let cyc: Vec<&str> = path[k..].iter().chain(std::iter::once(&next)).map(|&i| self.parameters[i].name.as_str()).collect();
                    errors.push(format!("Zyklische Abhängigkeit der Parameter: {}", cyc.join(" → ")));
                    break;
                }
                path.push(next);
            }
            for &i in &rest {
                errors.push(format!("{}: hängt von einem Zyklus ab und wurde nicht ausgewertet", self.parameters[i].name));
            }
        }
        // units: dimension of every parameter with a unit, for the unit check
        let mut dims: std::collections::HashMap<String, [i8; 4]> = std::collections::HashMap::new();
        let mut factors: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
        for (i, p) in self.parameters.iter().enumerate() {
            if p.unit.trim().is_empty() {
                continue;
            }
            if Self::param_type(p) != ParamType::Real {
                errors.push(format!("{}: nur reelle Parameter haben eine Einheit", p.name));
                continue;
            }
            match crate::eng::units::to_model(&p.unit) {
                Ok((f, d)) => {
                    dims.insert(names[i].clone(), d);
                    factors.insert(names[i].clone(), f);
                }
                Err(e) => errors.push(format!("{}: {}", p.name, e)),
            }
        }
        for i in order {
            let p = &self.parameters[i];
            let name = names[i].clone();
            let kind = Self::param_type(p);
            // a parameter's own formula: its terms must fit together; a formula with units must
            // give the parameter's unit
            if kind == ParamType::Real && !p.expr.trim_start().starts_with('"') {
                match expr::dimension(&p.expr, &dims) {
                    Ok(Some(d)) if d != [0; 4] => match dims.get(&name) {
                        Some(&own) if own != d => {
                            errors.push(format!("{}: die Formel ergibt {}, der Parameter ist {}", p.name, crate::eng::units::dim_name(d), crate::eng::units::dim_name(own)));
                            continue;
                        }
                        None => {
                            errors.push(format!("{}: die Formel ergibt {} – dem Parameter eine passende Einheit geben", p.name, crate::eng::units::dim_name(d)));
                            continue;
                        }
                        _ => {}
                    },
                    Err(e) => {
                        errors.push(format!("{}: {}", p.name, e));
                        continue;
                    }
                    _ => {}
                }
            }
            let value = if kind == ParamType::String && !p.expr.trim_start().starts_with('"') {
                Ok(expr::Val::Str(p.expr.trim().to_string()))
            } else if kind == ParamType::YesNo && matches!(p.expr.trim().to_uppercase().as_str(), "JA" | "NEIN" | "J" | "N" | "Y") {
                Ok(expr::Val::Num(if matches!(p.expr.trim().to_uppercase().as_str(), "JA" | "J" | "Y") { 1.0 } else { 0.0 }))
            } else {
                expr::eval_value(&p.expr, &vars, &strs)
            };
            // a formula of plain numbers is in the parameter's unit; one that uses parameters with
            // units is already in model units
            let plain = expr::dimension(&p.expr, &dims).ok().flatten().is_none_or(|d| d == [0; 4]) && !expr::identifiers(&p.expr).iter().any(|n| dims.contains_key(n));
            let factor = if plain { factors.get(&name).copied().unwrap_or(1.0) } else { 1.0 };
            match value.and_then(|v| typed(kind, v)) {
                Ok(expr::Val::Num(v)) => {
                    vars.insert(name, v * factor);
                }
                Ok(expr::Val::Str(s)) => {
                    strs.insert(name, s);
                }
                Err(e) => errors.push(format!("{}: {}", p.name, e)),
            }
        }
        // IF … ELSE … ENDIF blocks: (this branch runs, a branch of this block was taken)
        let mut blocks: Vec<(bool, bool)> = vec![];
        let active = |b: &Vec<(bool, bool)>| b.iter().all(|x| x.0);
        let keyword = |line: &str, k: &str| {
            let u = line.to_uppercase();
            u == k || (u.starts_with(k) && u[k.len()..].starts_with(|c: char| c.is_whitespace() || c == '('))
        };
        for (ln, raw) in self.relations.lines().enumerate() {
            let line = raw.split("/*").next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if keyword(line, "IF") {
                let outer = active(&blocks);
                let cond = if outer {
                    match expr::dimension(&line[2..], &dims).and_then(|_| expr::eval_value(&line[2..], &vars, &strs)).and_then(|v| match v {
                        expr::Val::Num(x) => Ok(x),
                        expr::Val::Str(_) => Err("die Bedingung ergibt Text".to_string()),
                    }) {
                        Ok(v) => v != 0.0,
                        Err(e) => {
                            errors.push(format!("Beziehungszeile {}: {}", ln + 1, e));
                            false
                        }
                    }
                } else {
                    false
                };
                blocks.push((cond, cond));
                continue;
            }
            if keyword(line, "ELSE") {
                if line.len() > 4 {
                    errors.push(format!("Beziehungszeile {}: nach ELSE steht nichts (für eine weitere Bedingung ein neues IF … ENDIF schachteln)", ln + 1));
                }
                match blocks.last_mut() {
                    Some(b) => {
                        b.0 = !b.1;
                        b.1 = true;
                    }
                    None => errors.push(format!("Beziehungszeile {}: ELSE ohne IF", ln + 1)),
                }
                continue;
            }
            if keyword(line, "ENDIF") {
                if blocks.pop().is_none() {
                    errors.push(format!("Beziehungszeile {}: ENDIF ohne IF", ln + 1));
                }
                continue;
            }
            if !active(&blocks) {
                continue;
            }
            // the assignment's `=` is the first one that is not part of a comparison
            let parts: Vec<&str> = match assignment_split(line) {
                Some((a, b)) => vec![a.trim(), b.trim()],
                None => vec![line],
            };
            if parts.len() != 2 || parts[0].is_empty() {
                errors.push(format!("Beziehungszeile {}: NAME = Ausdruck erwartet", ln + 1));
                continue;
            }
            let target = parts[0].to_uppercase();
            let declared = self.parameters.iter().find(|p| p.name.eq_ignore_ascii_case(&target)).map(Self::param_type);
            // unit check: the right side must give the target's unit
            match expr::dimension(parts[1], &dims) {
                Err(e) => {
                    errors.push(format!("Beziehungszeile {}: {}", ln + 1, e));
                    continue;
                }
                Ok(Some(d)) => {
                    if let Some(&own) = dims.get(&target) {
                        if d != own && d != [0; 4] {
                            errors.push(format!("Beziehungszeile {}: {} ist {}, der Ausdruck ergibt {}", ln + 1, parts[0], crate::eng::units::dim_name(own), crate::eng::units::dim_name(d)));
                            continue;
                        }
                    }
                }
                Ok(None) => {}
            }
            match expr::eval_value(parts[1], &vars, &strs).and_then(|v| match declared {
                Some(k) => typed(k, v),
                None => Ok(v),
            }) {
                Ok(expr::Val::Num(v)) => {
                    strs.remove(&target);
                    vars.insert(target, v);
                }
                Ok(expr::Val::Str(s)) => {
                    vars.remove(&target);
                    strs.insert(target, s);
                }
                Err(e) => errors.push(format!("Beziehungszeile {}: {}", ln + 1, e)),
            }
        }
        if !blocks.is_empty() {
            errors.push(format!("Beziehungen: {} IF ohne ENDIF", blocks.len()));
        }
        Evaluated { vars, strings: strs, errors }
    }
}

/// A value checked against a parameter type: integers must be whole, Ja/Nein becomes 1/0,
/// strings and numbers do not mix.
fn typed(kind: ParamType, v: expr::Val) -> Result<expr::Val, String> {
    use expr::Val;
    match (kind, v) {
        (ParamType::String, Val::Str(s)) => Ok(Val::Str(s)),
        (ParamType::String, Val::Num(x)) => Err(format!("Zeichenkette erwartet, Zahl {} gefunden (mit itos()/rtos() umwandeln)", x)),
        (_, Val::Str(s)) => Err(format!("Zahl erwartet, Text \"{}\" gefunden", s)),
        (ParamType::Integer, Val::Num(x)) if (x - x.round()).abs() > 1e-9 => Err(format!("Ganzzahl erwartet, {} gefunden", x)),
        (ParamType::Integer, Val::Num(x)) => Ok(Val::Num(x.round())),
        (ParamType::YesNo, Val::Num(x)) => Ok(Val::Num(if x != 0.0 { 1.0 } else { 0.0 })),
        (ParamType::Real, Val::Num(x)) => Ok(Val::Num(x)),
    }
}

/// `NAME = expr` split at the assignment: the first `=` that is not part of ==, !=, <=, >=, ~=.
fn assignment_split(line: &str) -> Option<(&str, &str)> {
    let b = line.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'=' {
            let prev = if i > 0 { b[i - 1] } else { 0 };
            let next = b.get(i + 1).copied().unwrap_or(0);
            if !matches!(prev, b'=' | b'!' | b'<' | b'>' | b'~') && next != b'=' {
                return Some((&line[..i], &line[i + 1..]));
            }
        }
    }
    None
}
