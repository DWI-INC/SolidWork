//! Small-strain isotropic elasticity and Fourier heat conduction on quadratic bricks.
//! Geometry is in mm, stress in MPa, mass in tonnes and power in W.
use super::element::{self, outer, Elastic};
use super::mesh::{FacePatch, Mesh, NODES};
use super::system::{self, NodeSpace, System};
use crate::kernel::math::*;
use glam::DMat3;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub use super::modal::solve_modal;
pub struct Ctl<'a> {
    pub cancel: &'a AtomicBool,
    pub progress: &'a AtomicU32,
}
impl Ctl<'_> {
    pub fn set(&self, f: f32) {
        self.progress.fetch_max(f.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Result<(), String> {
        if self.cancelled() {
            Err("abgebrochen".into())
        } else {
            Ok(())
        }
    }
}

#[derive(Default)]
pub struct StructIn {
    pub e: f64,
    pub nu: f64,
    pub rho: f64,
    pub alpha: f64,
    pub fixed: Vec<(u32, [Option<f64>; 3])>,
    pub slide: Vec<(u32, V3)>,
    pub forces: Vec<(u32, V3)>,
    pub accel: V3,
    pub spins: Vec<(V3, V3, f64)>,
    pub dtemp: Option<Vec<f64>>,
}
pub struct StructOut {
    pub u: Vec<V3>,
    pub stress: Vec<[f64; 6]>,
    pub iters: usize,
    pub resid: f64,
    pub applied: V3,
    /// Resultant moments about the centre of the grid bounding box (N mm).
    pub applied_moment: V3,
    pub reaction_moment: V3,
    pub reaction: V3,
}

pub(super) fn supports(mesh: &Mesh, inp: &StructIn) -> Result<Vec<NodeSpace>, String> {
    if !inp.e.is_finite() || inp.e <= 0.0 || !(inp.nu > -1.0 && inp.nu < 0.5) || !inp.rho.is_finite() || inp.rho < 0.0 {
        return Err("Ungültige elastische Materialparameter.".into());
    }
    let mut nodes = vec![NodeSpace::default(); mesh.nodes.len()];
    for &(i, v) in &inp.fixed {
        for (c, dir) in [V3::X, V3::Y, V3::Z].into_iter().enumerate() {
            if let Some(value) = v[c] {
                nodes.get_mut(i as usize).ok_or("Ungültiger Lagerknoten.")?.prescribe(dir, value)?
            }
        }
    }
    for &(i, dir) in &inp.slide {
        nodes.get_mut(i as usize).ok_or("Ungültiger Lagerknoten.")?.prescribe(dir, 0.0)?
    }
    NodeSpace::finish(&mut nodes, 3);
    Ok(nodes)
}

pub fn solve_struct(mesh: &Mesh, inp: &StructIn, ctl: &Ctl) -> Result<StructOut, String> {
    ctl.check()?;
    if !inp.alpha.is_finite()
        || !inp.accel.is_finite()
        || inp.spins.iter().any(|(p, a, w)| !p.is_finite() || !a.is_normalized() || !w.is_finite())
        || inp.dtemp.as_ref().is_some_and(|t| t.len() != mesh.nodes.len() || t.iter().any(|v| !v.is_finite()))
    {
        return Err("Ungültige Körperlast oder Temperaturverteilung.".into());
    }
    let spaces = supports(mesh, inp)?;
    let rigid = super::modal::Rigid::new(mesh, &spaces);
    if rigid.count() > 0 {
        return Err(format!("Das Modell ist nicht ausreichend eingespannt ({} freie Starrkörperbewegungen).", rigid.count()));
    }
    let el = Elastic::new(mesh.grid.h, inp.e, inp.nu, inp.rho);
    let mut loads = vec![V3::ZERO; mesh.nodes.len()];
    for &(i, f) in &inp.forces {
        if !f.is_finite() {
            return Err("Ungültige Knotenlast.".into());
        }
        *loads.get_mut(i as usize).ok_or("Ungültiger Lastknoten.")? += f
    }
    if inp.accel != V3::ZERO || !inp.spins.is_empty() {
        let accel: Vec<_> = mesh
            .nodes
            .iter()
            .map(|p| {
                inp.spins.iter().fold(inp.accel, |a, (center, axis, w)| {
                    let r = *p - *center;
                    a + (r - *axis * r.dot(*axis)) * (w * w)
                })
            })
            .collect();
        for en in &mesh.elems {
            for (i, &a) in en.iter().enumerate() {
                for (j, &b) in en.iter().enumerate() {
                    loads[a as usize] += accel[b as usize] * el.mass[i][j]
                }
            }
        }
    }
    let applied = loads.iter().sum();
    let origin = mesh.grid.origin + 0.5 * mesh.grid.h * V3::from_array(mesh.grid.n.map(|v| v as f64));
    let applied_moment = mesh.nodes.iter().zip(&loads).map(|(&p, &f)| (p - origin).cross(f)).sum();
    if let Some(t) = &inp.dtemp {
        let coeff = (3.0 * el.lambda + 2.0 * el.mu) * inp.alpha;
        for en in &mesh.elems {
            for (i, &a) in en.iter().enumerate() {
                for (j, &b) in en.iter().enumerate() {
                    loads[a as usize] += el.expansion[i][j] * (coeff * t[b as usize])
                }
            }
        }
    }
    ctl.set(0.28);
    let sys = System::assemble(mesh, &spaces, &el.k, &[], ctl)?;
    let lift: Vec<_> = spaces.iter().map(|s| s.value).collect();
    let mut rhs = loads.clone();
    if lift.iter().any(|u| *u != V3::ZERO) {
        for (f, ku) in rhs.iter_mut().zip(system::apply_elements(mesh, &el.k, &lift)) {
            *f -= ku
        }
    }
    ctl.set(0.60);
    let (x, iters, resid) = sys.solve(&system::reduce(&spaces, &rhs), 1e-9, ctl)?;
    let u: Vec<_> = spaces.iter().map(|s| s.value + s.expand(&x)).collect();
    let mut reaction = V3::ZERO;
    let mut reaction_moment = V3::ZERO;
    for (i, ((s, ku), f)) in spaces.iter().zip(system::apply_elements(mesh, &el.k, &u)).zip(loads).enumerate() {
        for &dir in s.normals() {
            let force = dir * dir.dot(ku - f);
            reaction += force;
            reaction_moment += (mesh.nodes[i] - origin).cross(force);
        }
    }
    ctl.set(0.87);
    let g: Vec<_> = (0..NODES).map(|a| element::gradient(element::node_coords(a), mesh.grid.h)).collect();
    let mut stress = vec![[0.0; 6]; u.len()];
    for en in &mesh.elems {
        for (a, &i) in en.iter().enumerate() {
            let i = i as usize;
            let du = en.iter().enumerate().fold(DMat3::ZERO, |du, (b, &j)| du + outer(u[j as usize] - u[i], g[a][b]));
            let thermal = inp.dtemp.as_ref().map_or(0.0, |t| inp.alpha * t[i]);
            for (v, value) in stress[i].iter_mut().zip(el.stress(du, thermal)) {
                *v += value
            }
        }
    }
    for (v, adj) in stress.iter_mut().zip(&mesh.incident) {
        for s in v {
            *s /= adj.len() as f64
        }
    }
    Ok(StructOut { u, stress, iters, resid, applied, reaction, applied_moment, reaction_moment })
}

pub fn von_mises(s: &[f64; 6]) -> f64 {
    (0.5 * ((s[0] - s[1]).powi(2) + (s[1] - s[2]).powi(2) + (s[2] - s[0]).powi(2)) + 3.0 * (s[3] * s[3] + s[4] * s[4] + s[5] * s[5])).sqrt()
}
pub fn max_principal(s: &[f64; 6]) -> f64 {
    let (v, _) = crate::kernel::topology::sym_eigen3([[s[0], s[3], s[5]], [s[3], s[1], s[4]], [s[5], s[4], s[2]]]);
    v.into_iter().fold(f64::NEG_INFINITY, f64::max)
}

#[derive(Default)]
pub struct ThermalIn {
    pub k: f64,
    pub fixed: Vec<(u32, f64)>,
    pub heat: Vec<(u32, f64)>,
    /// Consistent face mass, film coefficient in W/(mm² K), ambient temperature.
    pub conv: Vec<(FacePatch, f64, f64)>,
}
pub struct ThermalOut {
    pub t: Vec<f64>,
    pub flux: Vec<V3>,
    pub iters: usize,
    pub resid: f64,
    pub heat_in: f64,
    pub thermostat: f64,
    pub conv_out: f64,
}
pub fn solve_thermal(mesh: &Mesh, inp: &ThermalIn, ctl: &Ctl, span: (f32, f32)) -> Result<ThermalOut, String> {
    ctl.check()?;
    if !inp.k.is_finite() || inp.k <= 0.0 {
        return Err("Ungültige Wärmeleitfähigkeit.".into());
    }
    let n = mesh.nodes.len();
    if inp.fixed.iter().chain(&inp.heat).any(|&(i, v)| i as usize >= n || !v.is_finite())
        || inp.conv.iter().any(|(p, h, t)| !h.is_finite() || !t.is_finite() || p.nodes.iter().any(|&i| i as usize >= n))
    {
        return Err("Ungültige thermische Randbedingung.".into());
    }
    let mut reference = vec![None; mesh.parts];
    for &(ref patch, h, t) in &inp.conv {
        if h < 0.0 {
            return Err("Der Wärmeübergangskoeffizient muss nichtnegativ sein.".into());
        }
        if h > 0.0 {
            reference[mesh.component[patch.nodes[0] as usize]] = Some(t)
        }
    }
    for &(i, t) in &inp.fixed {
        reference[mesh.component[i as usize]] = Some(t)
    }
    if reference.iter().any(Option::is_none) {
        return Err("Die Temperatur ist unbestimmt. Jeder Körper braucht eine Temperatur oder einen positiven Wärmeübergang.".into());
    }
    let base: Vec<_> = mesh.component.iter().map(|&c| reference[c].unwrap()).collect();
    let mut spaces = vec![NodeSpace::default(); n];
    for &(i, t) in &inp.fixed {
        spaces[i as usize].prescribe(V3::X, t - base[i as usize])?
    }
    NodeSpace::finish(&mut spaces, 1);
    let mut k = Box::new([[DMat3::ZERO; NODES]; NODES]);
    element::gauss(mesh.grid.h, |w, _, grad| {
        for a in 0..NODES {
            for b in 0..NODES {
                k[a][b].x_axis.x += w * inp.k * grad[a].dot(grad[b])
            }
        }
    });
    let mut q = vec![V3::ZERO; n];
    let mut film = vec![Vec::new(); n];
    for &(i, v) in &inp.heat {
        q[i as usize].x += v
    }
    let heat_in = q.iter().map(|v| v.x).sum();
    for (patch, h, t) in &inp.conv {
        for (a, &i) in patch.nodes.iter().enumerate() {
            for (b, &j) in patch.nodes.iter().enumerate() {
                let v = h * patch.mass[a][b];
                film[j as usize].push((i as usize, v));
                q[i as usize].x += v * (t - base[j as usize]);
            }
        }
    }
    let lift: Vec<_> = spaces.iter().map(|s| s.value).collect();
    let mut rhs = q.clone();
    for (f, ku) in rhs.iter_mut().zip(system::apply_elements(mesh, &k, &lift)) {
        *f -= ku
    }
    for (j, col) in film.iter().enumerate() {
        for &(i, h) in col {
            rhs[i].x -= h * lift[j].x
        }
    }
    ctl.set(span.0 + (span.1 - span.0) * 0.2);
    let sys = System::assemble(mesh, &spaces, &k, &film, ctl)?;
    let (x, iters, resid) = sys.solve(&system::reduce(&spaces, &rhs), 1e-10, ctl)?;
    let temp: Vec<_> = spaces.iter().map(|s| s.value + s.expand(&x)).collect();
    let mut internal = system::apply_elements(mesh, &k, &temp);
    for (j, col) in film.iter().enumerate() {
        for &(i, h) in col {
            internal[i].x += h * temp[j].x
        }
    }
    let thermostat = (0..n).filter(|&i| spaces[i].dim == 0).map(|i| internal[i].x - q[i].x).sum();
    let t: Vec<_> = temp.iter().zip(&base).map(|(v, b)| v.x + b).collect();
    let mut conv_out = 0.0;
    for (patch, h, ambient) in &inp.conv {
        for row in patch.mass {
            for (b, v) in row.into_iter().enumerate() {
                conv_out += h * v * (t[patch.nodes[b] as usize] - ambient)
            }
        }
    }
    let mut flux = vec![V3::ZERO; n];
    let grad: Vec<_> = (0..NODES).map(|a| element::gradient(element::node_coords(a), mesh.grid.h)).collect();
    for en in &mesh.elems {
        for (a, &i) in en.iter().enumerate() {
            for (b, &j) in en.iter().enumerate() {
                flux[i as usize] -= grad[a][b] * (inp.k * (temp[j as usize].x - temp[i as usize].x))
            }
        }
    }
    for (v, adj) in flux.iter_mut().zip(&mesh.incident) {
        *v /= adj.len() as f64
    }
    ctl.set(span.1);
    Ok(ThermalOut { t, flux, iters, resid, heat_in, thermostat, conv_out })
}
