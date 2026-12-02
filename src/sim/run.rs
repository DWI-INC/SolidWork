//! Runs a study: meshes the part, turns loads and constraints into solver input, solves and
//! samples the results on a fine copy of the part's surface for display.

use super::fea::{self, Ctl, StructIn, ThermalIn};
use super::fluid;
use super::mesh::{tris_of, Mesh};
use crate::kernel::math::*;
use crate::kernel::topology::Topology;
use crate::model::sim::*;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub struct SimInput {
    pub topo: Arc<Topology>,
    pub study: Study,
    /// Leistungsoptionen: 0 = fast, 1 = accurate
    pub fidelity: f32,
}

/// A result quantity sampled at every vertex of the display surface.
pub struct Field {
    pub name: String,
    pub unit: String,
    pub vals: Vec<f32>,
    pub min: f32,
    pub max: f32,
    /// deformation shown with this field (index into `SimOutput::disps`)
    pub disp: Option<usize>,
    /// low values are the critical ones (Sicherheitsfaktor)
    pub low_is_bad: bool,
}

impl Field {
    pub fn new(name: &str, unit: &str, vals: Vec<f32>, disp: Option<usize>) -> Field {
        let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
        for v in &vals {
            if v.is_finite() {
                min = min.min(*v);
                max = max.max(*v);
            }
        }
        if min > max {
            min = 0.0;
            max = 0.0;
        }
        Field { name: name.into(), unit: unit.into(), vals, min, max, disp, low_is_bad: false }
    }
}

/// Displacement of the display surface and its edges (mm; mode shapes are scaled to 1).
pub struct DispSet {
    pub d: Vec<[f32; 3]>,
    pub edge_d: Vec<[f32; 3]>,
    pub max: f32,
    pub harmonic: bool,
}

#[derive(Default)]
pub struct Surface {
    /// triangles, three vertices each
    pub pos: Vec<[f32; 3]>,
    pub nrm: Vec<[f32; 3]>,
    /// line segments, two vertices each
    pub edges: Vec<[f32; 3]>,
}

pub struct SimOutput {
    pub kind: StudyKind,
    pub surface: Arc<Surface>,
    pub fields: Vec<Field>,
    pub disps: Vec<DispSet>,
    /// stream lines: (position, speed m/s)
    pub lines: Vec<Vec<(V3, f32)>>,
    pub summary: Vec<(String, String)>,
    pub warnings: Vec<String>,
    /// numeric results for export: column names and one row per mesh node / fluid cell
    pub table: (Vec<String>, Vec<Vec<f64>>),
    /// an intermediate picture of a run still going on
    pub partial: bool,
    pub seconds: f64,
    /// the part is drawn see-through (flow inside it)
    pub see_through: bool,
}

pub struct Shared {
    pub progress: AtomicU32,
    pub cancel: AtomicBool,
    pub stage: Mutex<String>,
    pub partial: Mutex<Option<SimOutput>>,
    pub done: Mutex<Option<Result<SimOutput, String>>>,
}

impl Shared {
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }
    fn stage(&self, s: &str) {
        *self.stage.lock().unwrap() = s.into();
    }
}

/// Starts the study on its own thread.
pub fn spawn(input: SimInput) -> Arc<Shared> {
    let sh =
        Arc::new(Shared { progress: AtomicU32::new(0), cancel: AtomicBool::new(false), stage: Mutex::new("Vernetzen".into()), partial: Mutex::new(None), done: Mutex::new(None) });
    let s2 = sh.clone();
    std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        let r = run(&input, &s2).map(|mut o| {
            o.seconds = t0.elapsed().as_secs_f64();
            o
        });
        *s2.done.lock().unwrap() = Some(r);
    });
    sh
}

/// Runs the study on the calling thread (tests, MCP).
pub fn run_blocking(input: &SimInput) -> Result<SimOutput, String> {
    let sh = Shared { progress: AtomicU32::new(0), cancel: AtomicBool::new(false), stage: Mutex::new(String::new()), partial: Mutex::new(None), done: Mutex::new(None) };
    let start = std::time::Instant::now();
    let mut out = run(input, &sh)?;
    out.seconds = start.elapsed().as_secs_f64();
    Ok(out)
}

/// Element budget for a fidelity setting.
pub fn budget(kind: StudyKind, fidelity: f32) -> usize {
    let f = fidelity.clamp(0.0, 1.0) as f64;
    if kind == StudyKind::Fluid {
        return (50_000.0 * 14_f64.powf(f)) as usize;
    }
    // A quadratic brick has eight times as many interior-grid unknowns as
    // a linear brick. Keep interactive settings responsive while retaining
    // the original finest geometric resolution for thin and curved features.
    let (quick, mid, finest): (f64, f64, f64) = match kind {
        StudyKind::Structural | StudyKind::RealWorld => (500.0, 3162.0, 140_000.0),
        StudyKind::Thermal => (1100.0, 6957.0, 320_000.0),
        StudyKind::Modal => (360.0, 1764.0, 60_000.0),
        StudyKind::Fluid => unreachable!(),
    };
    let (lo, hi, t) = if f <= 0.5 { (quick, mid, 2.0 * f) } else { (mid, finest, 2.0 * f - 1.0) };
    (lo * (hi / lo).powf(t)).round() as usize
}

pub fn fmt(v: f64) -> String {
    let a = v.abs();
    if a == 0.0 {
        "0".into()
    } else if a >= 1e5 || a < 1e-3 {
        format!("{:.3e}", v)
    } else if a >= 100.0 {
        format!("{:.1}", v)
    } else if a >= 1.0 {
        format!("{:.3}", v)
    } else {
        format!("{:.4}", v)
    }
}

fn f3(v: V3) -> [f32; 3] {
    [v.x as f32, v.y as f32, v.z as f32]
}

/// Fine triangles and edge pieces of the part (no edge longer than `max_edge`).
pub fn build_surface(topo: &Topology, mut max_edge: f64) -> (Surface, Vec<V3>, Vec<V3>, Vec<V3>) {
    fn split(p: [V3; 3], n: [V3; 3], max2: f64, depth: u32, out: &mut Surface, exact: &mut Vec<V3>) {
        let l = [(p[1] - p[0]).length_squared(), (p[2] - p[1]).length_squared(), (p[0] - p[2]).length_squared()];
        let k = if l[0] >= l[1] && l[0] >= l[2] {
            0
        } else if l[1] >= l[2] {
            1
        } else {
            2
        };
        if l[k] <= max2 || depth == 0 {
            for i in 0..3 {
                exact.push(p[i]);
                out.pos.push(f3(p[i]));
                out.nrm.push(f3(n[i]));
            }
            return;
        }
        let (a, b, c) = (k, (k + 1) % 3, (k + 2) % 3);
        let (pm, nm) = ((p[a] + p[b]) * 0.5, (n[a] + n[b]).normalize_or_zero());
        split([p[a], pm, p[c]], [n[a], nm, n[c]], max2, depth - 1, out, exact);
        split([pm, p[b], p[c]], [nm, n[b], n[c]], max2, depth - 1, out, exact);
    }
    let area: f64 = topo.faces.iter().map(|f| f.area).sum();
    // keep the display mesh below roughly 250 000 triangles
    max_edge = max_edge.max((area / 250_000.0 * 2.3).sqrt());
    let mut s = Surface::default();
    let mut face_n = vec![];
    let mut exact = vec![];
    let mut exact_edges = vec![];
    for (pi, p) in topo.polys.iter().enumerate() {
        for k in 1..p.len() - 1 {
            let before = s.pos.len();
            split(
                [topo.positions[p[0]], topo.positions[p[k]], topo.positions[p[k + 1]]],
                [topo.vnormals[pi][0], topo.vnormals[pi][k], topo.vnormals[pi][k + 1]],
                max_edge * max_edge,
                16,
                &mut s,
                &mut exact,
            );
            face_n.resize(face_n.len() + s.pos.len() - before, topo.planes[pi].n);
        }
    }
    for &(a, b) in &topo.draw_edges {
        let (pa, pb) = (topo.positions[a], topo.positions[b]);
        let n = (((pb - pa).length() / (max_edge * 1.5)).ceil() as usize).clamp(1, 400);
        for i in 0..n {
            for q in [i, i + 1] {
                let p = pa.lerp(pb, q as f64 / n as f64);
                exact_edges.push(p);
                s.edges.push(f3(p))
            }
        }
    }
    (s, face_n, exact, exact_edges)
}

/// Interpolation of nodal results at the display vertices.
struct Sampler<'a> {
    mesh: &'a Mesh,
    face: Vec<Option<(usize, [f64; 3])>>,
    edge: Vec<Option<(usize, [f64; 3])>>,
}
impl<'a> Sampler<'a> {
    fn new(mesh: &'a Mesh, face: &[V3], edge: &[V3], normals: &[V3]) -> Self {
        Self { mesh, face: face.iter().zip(normals).map(|(p, n)| mesh.locate(*p, *n)).collect(), edge: edge.iter().map(|p| mesh.locate(*p, V3::ZERO)).collect() }
    }
    fn scalar(&self, values: &[f64]) -> Vec<f32> {
        self.face
            .iter()
            .map(|s| {
                s.map_or(f32::NAN, |(e, l)| self.mesh.elems[e].iter().zip(Mesh::weights(l)).filter(|(_, w)| *w != 0.0).map(|(&i, w)| values[i as usize] * w).sum::<f64>() as f32)
            })
            .collect()
    }
    fn vectors(&self, values: &[V3], edges: bool) -> Vec<V3> {
        let samples = if edges { &self.edge } else { &self.face };
        samples
            .iter()
            .map(|s| s.map_or(V3::NAN, |(e, l)| self.mesh.elems[e].iter().zip(Mesh::weights(l)).filter(|(_, w)| *w != 0.0).map(|(&i, w)| values[i as usize] * w).sum()))
            .collect()
    }
    fn stress(&self, values: &[[f64; 6]]) -> Vec<[f64; 6]> {
        self.face
            .iter()
            .map(|s| {
                s.map_or([f64::NAN; 6], |(e, l)| {
                    let mut stress = [0.0; 6];
                    for (&i, w) in self.mesh.elems[e].iter().zip(Mesh::weights(l)) {
                        for (a, b) in stress.iter_mut().zip(values[i as usize]) {
                            *a += b * w
                        }
                    }
                    stress
                })
            })
            .collect()
    }
    fn disp(&self, u: &[V3], harmonic: bool) -> DispSet {
        DispSet {
            d: self.vectors(u, false).into_iter().map(f3).collect(),
            edge_d: self.vectors(u, true).into_iter().map(f3).collect(),
            max: u.iter().map(|v| v.length()).fold(0.0, f64::max) as f32,
            harmonic,
        }
    }
}
fn disp_magnitude(d: &DispSet) -> Vec<f32> {
    d.d.iter().map(|v| glam::Vec3::from_array(*v).length()).collect()
}

/// Every referenced face must resolve before distributing a total load.
pub(crate) fn item_faces(topo: &Topology, it: &SimItem) -> Result<Vec<usize>, String> {
    if it.faces.is_empty() {
        return Err(format!("{}: keine Fläche gewählt.", it.name));
    }
    let mut ids =
        it.faces.iter().map(|f| f.resolve(topo).ok_or_else(|| format!("{}: eine Flächenreferenz fehlt nach der Regenerierung.", it.name))).collect::<Result<Vec<_>, _>>()?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn thermal_input(mesh: &Mesh, topo: &Topology, study: &Study, mat: &Material) -> Result<ThermalIn, String> {
    let mut inp = ThermalIn { k: mat.k * 1e-3, ..Default::default() };
    for it in study.items.iter().filter(|i| i.kind.is_thermal()) {
        let map = mesh.map_faces(topo, &item_faces(topo, it)?, it.kind == ItemKind::Convection)?;
        let wsum: f64 = map.nodes.iter().map(|n| n.1).sum::<f64>().max(1e-300);
        match it.kind {
            ItemKind::Temperature => inp.fixed.extend(map.supports.iter().map(|n| (n.0, it.value))),
            ItemKind::Convection => inp.conv.extend(map.patches.into_iter().map(|patch| (patch, it.value * 1e-6, it.value2))),
            ItemKind::HeatFlow => inp.heat.extend(map.nodes.iter().map(|&(n, w, _)| (n, it.value * w / wsum))),
            ItemKind::HeatFlux => inp.heat.extend(map.nodes.iter().map(|&(n, w, _)| (n, it.value * w))),
            _ => {}
        }
    }
    Ok(inp)
}

pub fn struct_input(mesh: &Mesh, topo: &Topology, study: &Study, mat: &Material) -> Result<StructIn, String> {
    let mut inp = StructIn { e: mat.e, nu: mat.nu, rho: mat.rho * 1e-12, alpha: mat.alpha, ..Default::default() };
    for it in &study.items {
        if it.kind.is_thermal() || it.kind.is_fluid() {
            continue;
        }
        match it.kind {
            ItemKind::Gravity => {
                inp.accel += V3::from_array(it.vec);
                continue;
            }
            // the body is accelerated: its inertia loads it the other way
            ItemKind::LinAccel => {
                inp.accel -= V3::from_array(it.vec);
                continue;
            }
            ItemKind::Centrifugal => {
                let ax = V3::from_array(it.vec).normalize_or_zero();
                if ax == V3::ZERO {
                    return Err(format!("{}: die Drehachse hat keine Richtung.", it.name));
                }
                inp.spins.push((V3::ZERO, ax, it.value * std::f64::consts::TAU / 60.0));
                continue;
            }
            _ => {}
        }
        let faces = item_faces(topo, it)?;
        if matches!(it.kind, ItemKind::Frictionless | ItemKind::Symmetry) {
            // Intersect all selected face normals at shared edge nodes.
            for f in faces {
                let map = mesh.map_faces(topo, &[f], false)?;
                inp.slide.extend(map.supports.into_iter().map(|n| (n.0, n.2)));
            }
            continue;
        }
        let map = mesh.map_faces(topo, &faces, false)?;
        let wsum: f64 = map.nodes.iter().map(|n| n.1).sum::<f64>().max(1e-300);
        match it.kind {
            ItemKind::Fixed => inp.fixed.extend(map.supports.iter().map(|n| (n.0, [Some(0.0); 3]))),
            ItemKind::Displacement => {
                inp.fixed.extend(map.supports.iter().map(|n| (n.0, [it.fixed[0].then_some(it.vec[0]), it.fixed[1].then_some(it.vec[1]), it.fixed[2].then_some(it.vec[2])])))
            }
            ItemKind::Force => {
                let f = V3::from_array(it.vec);
                inp.forces.extend(map.nodes.iter().map(|n| (n.0, f * (n.1 / wsum))));
            }
            ItemKind::Pressure => inp.forces.extend(map.nodes.iter().map(|n| (n.0, n.2 * -it.value))),
            ItemKind::Moment => {
                let m = V3::from_array(it.vec);
                if m == V3::ZERO {
                    continue;
                }
                let area: f64 = map.supports.iter().map(|n| n.1).sum();
                let origin = mesh.nodes[map.supports[0].0 as usize];
                let center = origin + map.supports.iter().map(|n| (mesh.nodes[n.0 as usize] - origin) * (n.1 / area)).sum::<V3>();
                let mut inertia = glam::DMat3::ZERO;
                for &(n, w, _) in &map.supports {
                    let r = mesh.nodes[n as usize] - center;
                    inertia += (glam::DMat3::IDENTITY * r.length_squared() - super::element::outer(r, r)) * w;
                }
                let omega = inertia.inverse() * m;
                if !omega.is_finite() {
                    return Err(format!("{}: Moment auf dieser Fläche nicht darstellbar.", it.name));
                }
                inp.forces.extend(map.supports.iter().map(|&(n, w, _)| (n, omega.cross(mesh.nodes[n as usize] - center) * w)));
            }
            _ => {}
        }
    }
    Ok(inp)
}

fn mesh_info(mesh: &Mesh, topo: &Topology, summary: &mut Vec<(String, String)>, warnings: &mut Vec<String>) {
    summary
        .push(("Netz".into(), format!("{} Elemente, {} Knoten ({} × {} × {} mm)", mesh.elems.len(), mesh.nodes.len(), fmt(mesh.grid.h.x), fmt(mesh.grid.h.y), fmt(mesh.grid.h.z))));
    let cad = super::mesh::signed_volume(&tris_of(topo), topo.bbox.center()).abs();
    if cad > 0.0 {
        let error = mesh.elems.len() as f64 * mesh.elem_volume() / cad - 1.0;
        summary.push(("Netzvolumen gegenüber CAD".into(), format!("{:+.3} %", error * 100.0)));
        if error.abs() > 0.02 {
            warnings.push("Das Netzvolumen weicht um mehr als 2 % vom CAD-Volumen ab. Die Geometrieauflösung beeinflusst das Ergebnis.".into())
        }
    }
    if mesh.parts > 1 {
        warnings.push(format!("{} getrennte Körper werden unabhängig berechnet.", mesh.parts));
    }
}

fn node_table(mesh: &Mesh, cols: &[(&str, Vec<f64>)]) -> (Vec<String>, Vec<Vec<f64>>) {
    let mut head: Vec<String> = vec!["x_mm".into(), "y_mm".into(), "z_mm".into()];
    head.extend(cols.iter().map(|c| c.0.to_string()));
    let rows = mesh
        .nodes
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut r = vec![p.x, p.y, p.z];
            r.extend(cols.iter().map(|c| c.1[i]));
            r
        })
        .collect();
    (head, rows)
}

fn structural_results(
    sampler: &Sampler,
    mat: &Material,
    r: &fea::StructOut,
    out: &mut SimOutput,
    summary: &mut Vec<(String, String)>,
    warnings: &mut Vec<String>,
) -> Vec<(&'static str, Vec<f64>)> {
    let vm: Vec<f64> = r.stress.iter().map(fea::von_mises).collect();
    let p1: Vec<_> = r.stress.iter().map(fea::max_principal).collect();
    let stress = sampler.stress(&r.stress);
    let vm_surface: Vec<_> = stress.iter().map(fea::von_mises).map(|v| v as f32).collect();
    let sf = vm_surface.iter().map(|v| mat.yield_mpa as f32 / v).collect();
    let disp = sampler.disp(&r.u, false);
    out.fields.push(Field::new("Von-Mises-Spannung", "MPa", vm_surface, Some(0)));
    out.fields.push(Field::new("Verschiebung (Betrag)", "mm", disp_magnitude(&disp), Some(0)));
    for (c, n) in ["Verschiebung X", "Verschiebung Y", "Verschiebung Z"].iter().enumerate() {
        out.fields.push(Field::new(n, "mm", disp.d.iter().map(|v| v[c]).collect(), Some(0)));
    }
    out.disps.push(disp);
    out.fields.push(Field::new("Max. Hauptspannung", "MPa", stress.iter().map(fea::max_principal).map(|v| v as f32).collect(), Some(0)));
    let vmax = vm.iter().copied().fold(out.fields[0].max as f64, f64::max);
    let mut fs = Field::new("Sicherheitsfaktor", "", sf, Some(0));
    fs.low_is_bad = true;
    out.fields.push(fs);
    let cols = vec![
        ("ux_mm", r.u.iter().map(|u| u.x).collect::<Vec<f64>>()),
        ("uy_mm", r.u.iter().map(|u| u.y).collect()),
        ("uz_mm", r.u.iter().map(|u| u.z).collect()),
        ("von_mises_MPa", vm),
        ("max_hauptspannung_MPa", p1),
    ];
    let umax = r.u.iter().map(|v| v.length()).fold(out.fields[1].max as f64, f64::max);
    summary.push(("Max. Von-Mises-Spannung".into(), format!("{} MPa", fmt(vmax))));
    summary.push(("Max. Verschiebung".into(), format!("{} mm", fmt(umax))));
    summary.push(("Min. Sicherheitsfaktor".into(), if vmax > 1e-9 { format!("{} (Streckgrenze {} MPa)", fmt(mat.yield_mpa / vmax), fmt(mat.yield_mpa)) } else { "–".into() }));
    summary.push(("Aufgebrachte Last".into(), format!("{} N  ({}, {}, {})", fmt(r.applied.length()), fmt(r.applied.x), fmt(r.applied.y), fmt(r.applied.z))));
    summary.push(("Reaktionskraft".into(), format!("{} N  ({}, {}, {})", fmt(r.reaction.length()), fmt(r.reaction.x), fmt(r.reaction.y), fmt(r.reaction.z))));
    for (label, m) in [("Lastmoment", r.applied_moment), ("Reaktionsmoment", r.reaction_moment)] {
        summary.push((format!("{label} um Netzmitte"), format!("({}, {}, {}) N·mm", fmt(m.x), fmt(m.y), fmt(m.z))));
    }
    summary.push(("Löser".into(), format!("{} Iterationen, Restfehler {:.1e}", r.iters, r.resid)));
    if vmax > mat.yield_mpa {
        warnings.push(format!("Die Spannung überschreitet die Streckgrenze von {} ({} MPa): das lineare Ergebnis gilt dort nicht mehr.", mat.name, fmt(mat.yield_mpa)));
    }
    cols
}

fn thermal_results(sampler: &Sampler, r: fea::ThermalOut, disp: Option<usize>, out: &mut SimOutput, summary: &mut Vec<(String, String)>) -> Vec<(&'static str, Vec<f64>)> {
    // kW/m² = mW/mm²
    let q: Vec<f64> = r.flux.iter().map(|v| v.length() * 1e3).collect();
    out.fields.push(Field::new("Temperatur", "°C", sampler.scalar(&r.t), disp));
    out.fields.push(Field::new("Wärmefluss", "kW/m²", sampler.vectors(&r.flux, false).iter().map(|v| (1e3 * v.length()) as f32).collect(), disp));

    let (tmin, tmax) = r.t.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| (a.0.min(*v), a.1.max(*v)));
    summary.push(("Max. Temperatur".into(), format!("{} °C", fmt(tmax))));
    summary.push(("Min. Temperatur".into(), format!("{} °C", fmt(tmin))));
    summary.push(("Max. Wärmefluss".into(), format!("{} kW/m²", fmt(q.iter().cloned().fold(0.0, f64::max)))));
    summary.push(("Zugeführte Wärme".into(), format!("{} W", fmt(r.heat_in))));
    summary.push(("Wärme über Temperaturvorgaben".into(), format!("{} W", fmt(r.thermostat))));
    summary.push(("Wärmeabgabe durch Konvektion".into(), format!("{} W", fmt(r.conv_out))));
    summary.push(("Löser".into(), format!("{} Iterationen, Restfehler {:.1e}", r.iters, r.resid)));
    vec![("temperatur_C", r.t), ("waermefluss_kW_m2", q)]
}

fn run(input: &SimInput, sh: &Shared) -> Result<SimOutput, String> {
    let (topo, study) = (&*input.topo, &input.study);
    let ctl = Ctl { cancel: &sh.cancel, progress: &sh.progress };
    if !input.fidelity.is_finite()
        || !study.ref_temp.is_finite()
        || study.items.iter().any(|it| !it.value.is_finite() || !it.value2.is_finite() || !V3::from_array(it.vec).is_finite())
    {
        return Err("Ungültiger Zahlenwert in der Studie.".into());
    }
    if study.kind != StudyKind::Fluid && !MATERIALS.iter().any(|m| m.name == study.material) {
        return Err(format!("Unbekanntes Material: {}", study.material));
    }
    let mat = material(&study.material);
    let mut warnings = vec![];
    let mut summary: Vec<(String, String)> = vec![];
    if study.kind == StudyKind::Fluid {
        return run_fluid(input, sh, &ctl);
    }
    sh.stage("Vernetzen");
    let mesh = Mesh::build(topo, budget(study.kind, input.fidelity))?;
    ctl.set(0.03);
    let (surface, face_n, exact, edges) = build_surface(topo, mesh.grid.h.min_element());
    let sampler = Sampler::new(&mesh, &exact, &edges, &face_n);
    summary.push(("Material".into(), mat.name.into()));
    mesh_info(&mesh, topo, &mut summary, &mut warnings);
    let mut out = SimOutput {
        kind: study.kind,
        surface: Arc::new(surface),
        fields: vec![],
        disps: vec![],
        lines: vec![],
        summary: vec![],
        warnings: vec![],
        table: (vec![], vec![]),
        partial: false,
        seconds: 0.0,
        see_through: false,
    };

    match study.kind {
        StudyKind::RealWorld => {
            if let Some(it) = study.items.iter().find(|i| !i.kind.fits(study.kind, true)) {
                return Err(format!("{}: Diese Randbedingung wird in Real World über die Umgebung vorgegeben.", it.name));
            }
            let mut mechanics = struct_input(&mesh, topo, study, &mat)?;
            let thermal = thermal_input(&mesh, topo, study, &mat)?;
            let world = super::world::solve(
                &mesh,
                topo,
                &study.environment,
                thermal,
                &mut mechanics,
                budget(StudyKind::Fluid, input.fidelity),
                &ctl,
                |stage| sh.stage(stage),
                &mut summary,
                &mut warnings,
            )?;
            let mut cols = Vec::new();
            let disp = if mechanics.fixed.is_empty() && mechanics.slide.is_empty() {
                warnings.push("Umwelt- und Wärmeergebnisse berechnet. Für statische Spannungen und Verformungen die tatsächlichen Lagerflächen festlegen.".into());
                None
            } else {
                mechanics.dtemp = Some(world.heat.t.iter().map(|t| t - study.ref_temp).collect());
                sh.stage("Mechanik mit Wetterlasten und Wärmedehnung lösen");
                let r = fea::solve_struct(&mesh, &mechanics, &ctl)?;
                cols.extend(structural_results(&sampler, &mat, &r, &mut out, &mut summary, &mut warnings));
                Some(0)
            };
            cols.extend(thermal_results(&sampler, world.heat, disp, &mut out, &mut summary));
            for (name, unit, key, values) in [
                ("Luftdruck außen (absolut)", "Pa", "aussenluft_Pa", world.pressure),
                ("Windgeschwindigkeit (wandnah)", "m/s", "wind_wandnah_m_s", world.speed),
                ("Absorbierte Sonnenstrahlung", "W/m²", "sonne_absorbiert_W_m2", world.solar),
            ] {
                out.fields.push(Field::new(name, unit, sampler.scalar(&values), None));
                cols.push((key, values));
            }
            if let Some(flow) = world.flow {
                out.lines = flow.streamlines();
                if let Some(speed) = out.fields.iter_mut().find(|f| f.unit == "m/s") {
                    speed.min = 0.0;
                    speed.max = flow.u.iter().map(|u| V3::from_array(*u).length()).fold(0.0, f64::max) as f32;
                }
            }
            out.table = node_table(&mesh, &cols);
        }
        StudyKind::Structural => {
            let mut inp = struct_input(&mesh, topo, study, &mat)?;
            let mut temp = None;
            if study.include_thermal && study.items.iter().any(|i| i.kind.is_thermal()) {
                sh.stage("Temperaturfeld lösen");
                let t = fea::solve_thermal(&mesh, &thermal_input(&mesh, topo, study, &mat)?, &ctl, (0.03, 0.2))?;
                inp.dtemp = Some(t.t.iter().map(|v| v - study.ref_temp).collect());
                temp = Some(t.t);
            }
            if inp.forces.is_empty()
                && inp.accel == V3::ZERO
                && inp.spins.is_empty()
                && inp.dtemp.is_none()
                && !inp.fixed.iter().any(|f| f.1.iter().any(|v| v.is_some_and(|x| x != 0.0)))
            {
                warnings.push("Es ist keine Last definiert: das Ergebnis ist null.".into());
            }
            sh.stage("Spannungen lösen");
            let r = fea::solve_struct(&mesh, &inp, &ctl)?;
            sh.stage("Ergebnisse aufbereiten");
            let mut cols = structural_results(&sampler, &mat, &r, &mut out, &mut summary, &mut warnings);
            if let Some(t) = temp {
                out.fields.push(Field::new("Temperatur", "°C", sampler.scalar(&t), Some(0)));
                cols.push(("temperatur_C", t));
            }
            out.table = node_table(&mesh, &cols);
        }
        StudyKind::Thermal => {
            sh.stage("Temperaturfeld lösen");
            let r = fea::solve_thermal(&mesh, &thermal_input(&mesh, topo, study, &mat)?, &ctl, (0.05, 0.9))?;
            sh.stage("Ergebnisse aufbereiten");
            let cols = thermal_results(&sampler, r, None, &mut out, &mut summary);
            out.table = node_table(&mesh, &cols);
        }
        StudyKind::Modal => {
            sh.stage("Eigenfrequenzen lösen");
            let inp = struct_input(&mesh, topo, study, &mat)?;
            let modes = fea::solve_modal(&mesh, &inp, study.modes.clamp(1, 10), &ctl)?;
            sh.stage("Ergebnisse aufbereiten");
            let mut cols = vec![];
            for (i, m) in modes.modes.iter().enumerate() {
                let mag: Vec<f64> = m.shape.iter().map(|u| u.length()).collect();
                out.disps.push(sampler.disp(&m.shape, true));
                out.fields.push(Field::new(&format!("Mode {}: {} Hz", i + 1, fmt(m.freq)), "normiert", disp_magnitude(&out.disps[i]), Some(i)));
                summary.push((format!("Mode {}", i + 1), format!("{} Hz", fmt(m.freq))));
                cols.push((format!("mode{}_{:.2}Hz", i + 1, m.freq), mag));
            }
            let cref: Vec<(&str, Vec<f64>)> = cols.iter().map(|c| (c.0.as_str(), c.1.clone())).collect();
            out.table = node_table(&mesh, &cref);
            summary.push(("Max. modaler Restfehler".into(), format!("{:.2e}", modes.modes.iter().map(|v| v.resid).fold(0.0, f64::max))));
            if modes.rigid > 0 {
                warnings.push(format!("{} Starrkörpermoden (0 Hz) sind ausgelassen.", modes.rigid));
            }
        }
        StudyKind::Fluid => unreachable!(),
    }
    ctl.set(1.0);
    out.summary = summary;
    out.warnings = warnings;
    Ok(out)
}

fn run_fluid(input: &SimInput, sh: &Shared, ctl: &Ctl) -> Result<SimOutput, String> {
    let (topo, study) = (&*input.topo, &input.study);
    if topo.polys.is_empty() {
        return Err("Das Modell enthält kein Volumen.".into());
    }
    // Older studies omit the fluid selection and use the original default, air.
    if !study.fluid.is_empty() && !FLUIDS.iter().any(|f| f.name == study.fluid) {
        return Err(format!("Unbekanntes Fluid: {}", study.fluid));
    }
    let fl = crate::model::sim::fluid(&study.fluid);
    let tris = tris_of(topo);
    let cells = budget(StudyKind::Fluid, input.fidelity);
    let mut warnings = vec![];
    let inlets: Vec<&SimItem> = study.items.iter().filter(|i| i.kind == ItemKind::Inlet).collect();
    let outlets: Vec<&SimItem> = study.items.iter().filter(|i| i.kind == ItemKind::Outlet).collect();
    let wind = study.items.iter().find(|i| i.kind == ItemKind::Wind);
    sh.stage("Strömungsgitter aufbauen");
    let mut setup = if !inlets.is_empty() || !outlets.is_empty() {
        if inlets.is_empty() {
            return Err("Für eine interne Strömung wird ein Einlass benötigt.".into());
        }
        let mut ops = vec![];
        let mut assigned = std::collections::HashSet::new();
        for it in inlets.iter().chain(outlets.iter()) {
            for f in item_faces(topo, it)? {
                if !assigned.insert(f) {
                    return Err(format!("{}: die Öffnung hat mehrere Strömungsrandbedingungen.", it.name));
                }
                let face = &topo.faces[f];
                if !face.planar {
                    return Err(format!("{}: Ein- und Auslässe brauchen ebene Flächen.", it.name));
                }
                let mut bb = BBox::default();
                for &pi in &face.polys {
                    for &v in &topo.polys[pi] {
                        bb.add(topo.positions[v]);
                    }
                }
                ops.push(fluid::Opening { point: face.center, normal: face.normal, bbox: bb, inlet: it.kind == ItemKind::Inlet, speed: it.value });
            }
        }
        if wind.is_some() {
            warnings.push("Die Anströmung wird ignoriert: mit Ein- und Auslass wird die interne Strömung gerechnet.".into());
        }
        fluid::internal(&tris, &topo.bbox, &ops, &fl, cells)?
    } else if let Some(w) = wind {
        if study.items.iter().filter(|it| it.kind == ItemKind::Wind).count() > 1 {
            return Err("Nur eine Anströmung kann den Fernfeldzustand festlegen.".into());
        }
        fluid::external(&tris, &topo.bbox, V3::from_array(w.vec), w.value, &fl, cells)?
    } else {
        return Err("Keine Strömung definiert: Einlass und Auslass (interne Strömung) oder eine Anströmung (externe Strömung) hinzufügen.".into());
    };
    let (surface, face_n, exact, _) = build_surface(topo, setup.dx);
    let surface = Arc::new(surface);
    let n = setup.lbm.n;
    let nfluid = setup.lbm.kind.iter().filter(|k| **k == fluid::FLUID).count();
    let (re, steps, internal) = (setup.reynolds, setup.total_steps, setup.internal);
    let dx = setup.dx;
    let dt = dx * 1e-3 / setup.u_scale;
    let make = |f: fluid::FlowField, warnings: &[String]| -> SimOutput {
        let (mut p, mut v) = (Vec::with_capacity(surface.pos.len()), Vec::with_capacity(surface.pos.len()));
        for (i, q) in exact.iter().enumerate() {
            let (a, b) = f.near_wall(*q, face_n[i]).unwrap_or((f32::NAN, f32::NAN));
            p.push(a);
            v.push(b);
        }
        let lines = f.streamlines();
        let vmax = f.u.iter().zip(&f.kind).filter(|x| *x.1 == fluid::FLUID).map(|(u, _)| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()).fold(0.0f64, f64::max);
        let mut fields = vec![Field::new("Geschwindigkeit (wandnah)", "m/s", v, None), Field::new("Druck (wandnah)", "Pa", p, None)];
        // the legend of the speed covers the stream lines too
        fields[0].min = 0.0;
        fields[0].max = vmax as f32;
        let mut summary = vec![
            ("Fluid".to_string(), format!("{} ({} kg/m³)", fl.name, fmt(fl.rho))),
            ("Strömung".into(), if internal { "intern".into() } else { "extern".into() }),
            ("Gitter".into(), format!("{} × {} × {} Zellen à {} mm, {} Fluidzellen", n[0], n[1], n[2], fmt(dx), nfluid)),
            ((if internal { "Reynolds-Zahl (hydraulischer Gitterdurchmesser)" } else { "Reynolds-Zahl (größte Bauteilabmessung)" }).into(), fmt(re)),
            ("Max. Geschwindigkeit".into(), format!("{} m/s", fmt(vmax))),
        ];
        if internal {
            summary.push(("Druckabfall Einlass → Auslass".into(), format!("{} Pa", fmt(f.dp))));
        }
        summary.push(("Kraft auf das Teil".into(), format!("{} N  ({}, {}, {})", fmt(f.force.length()), fmt(f.force.x), fmt(f.force.y), fmt(f.force.z))));
        summary.push(("Zeitschritte".into(), format!("{} von {}", (f.done * steps as f32) as usize, steps)));
        let mut warnings = warnings.to_vec();
        summary.push(("Simulierte Zeit".into(), format!("{} s", fmt(dt * steps as f64 * f.done as f64))));
        if let Some([inlet, outlet]) = f.mass_flow {
            summary.push(("Massenstrom Einlass / Auslass".into(), format!("{} / {} kg/s", fmt(inlet), fmt(outlet))));
            if f.done == 1.0 && (inlet - outlet).abs() > 0.02 * inlet.abs().max(outlet.abs()) {
                warnings.push("Ein- und ausströmende Masse weichen im zeitlichen Mittel um mehr als 2 % voneinander ab.".into())
            }
        }
        summary.push(("Max. Gitter-Machzahl".into(), fmt(f.peak_mach)));
        if fl.name == "Luft" && vmax > 0.3 * 343.0 {
            warnings.push("Die Luftgeschwindigkeit überschreitet Mach 0,3 bei 20 °C. Das inkompressible Modell vernachlässigt physikalische Dichteänderungen.".into());
        }
        if f.peak_mach > 0.25 {
            warnings.push("Hohe lokale Gitter-Machzahl. Kompressibilität kann die Strömungsergebnisse beeinflussen.".into())
        }
        if let Some(change) = f.mean_change {
            summary.push(("Änderung der zeitlichen Mittelwerte".into(), format!("{:.2} %", 100.0 * change)));
            if change > 0.02 {
                warnings.push("Die beiden Hälften des Mittelungsintervalls unterscheiden sich um mehr als 2 %. Die Strömung ist möglicherweise noch nicht eingeschwungen.".into())
            }
        }
        let mut rows = vec![];
        if f.done >= 1.0 {
            rows.reserve(nfluid);
            for k in 0..n[2] {
                for j in 0..n[1] {
                    for i in 0..n[0] {
                        let idx = i + n[0] * (j + n[1] * k);
                        if f.kind[idx] != fluid::FLUID {
                            continue;
                        }
                        let q = f.origin + V3::new(i as f64 + 0.5, j as f64 + 0.5, k as f64 + 0.5) * f.dx;
                        rows.push(vec![q.x, q.y, q.z, f.u[idx][0], f.u[idx][1], f.u[idx][2], f.p[idx]]);
                    }
                }
            }
        }
        SimOutput {
            kind: StudyKind::Fluid,
            surface: surface.clone(),
            fields,
            disps: vec![],
            lines,
            summary,
            warnings,
            table: (["x_mm", "y_mm", "z_mm", "u_m_s", "v_m_s", "w_m_s", "p_Pa"].iter().map(|s| s.to_string()).collect(), rows),
            partial: f.done < 1.0,
            seconds: 0.0,
            see_through: f.internal,
        }
    };
    if re > 4000.0 {
        warnings.push("Turbulente Strömung: das grobe Gitter löst die Grenzschicht nicht auf, die Werte sind Richtwerte.".into());
    }
    sh.stage("Strömung berechnen");
    let mut last = None;
    fluid::run(&mut setup, ctl, &mut |f| {
        let o = make(f, &warnings);
        if o.partial {
            *sh.partial.lock().unwrap() = Some(o);
        } else {
            last = Some(o);
        }
    })?;
    ctl.set(1.0);
    last.ok_or_else(|| "Die Strömungsberechnung lieferte kein Ergebnis.".into())
}
