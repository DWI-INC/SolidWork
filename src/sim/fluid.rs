//! Incompressible flow by the lattice Boltzmann method (D3Q19, regularized collision with a
//! Smagorinsky sub-grid model) on a uniform grid around or inside the part.

use super::fea::Ctl;
use super::mesh::{par_chunks, Grid};
use crate::kernel::math::*;

pub const Q: usize = 19;
pub const C: [[i32; 3]; Q] = [
    [0, 0, 0],
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
    [1, 1, 0],
    [-1, -1, 0],
    [1, -1, 0],
    [-1, 1, 0],
    [1, 0, 1],
    [-1, 0, -1],
    [1, 0, -1],
    [-1, 0, 1],
    [0, 1, 1],
    [0, -1, -1],
    [0, 1, -1],
    [0, -1, 1],
];
pub const OPP: [usize; Q] = [0, 2, 1, 4, 3, 6, 5, 8, 7, 10, 9, 12, 11, 14, 13, 16, 15, 18, 17];
pub const W: [f64; Q] = [
    1.0 / 3.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
];

pub const FLUID: u8 = 0;
pub const WALL: u8 = 1;
/// fixed velocity (inlet, far field)
pub const VELOCITY: u8 = 2;
/// outflow at ambient pressure
pub const OUTLET: u8 = 3;

// Store populations relative to the quiescent equilibrium W. In particular
// the gauge pressure comes directly from their sum at very low Mach numbers.
type Pop = [f64; Q];
fn equilibrium(delta: f64, u: V3) -> Pop {
    let usq = 1.5 * u.length_squared();
    std::array::from_fn(|q| {
        let c = C[q];
        let cu = 3.0 * (u.x * c[0] as f64 + u.y * c[1] as f64 + u.z * c[2] as f64);
        W[q] * (delta + (1.0 + delta) * (cu + 0.5 * cu * cu - usq))
    })
}
fn moments(f: &Pop) -> (f64, V3) {
    let delta = f.iter().sum::<f64>();
    let mut m = V3::ZERO;
    for q in (1..Q).step_by(2) {
        let diff = f[q] - f[OPP[q]];
        m += V3::from_array(C[q].map(f64::from)) * diff;
    }
    (delta, m / (1.0 + delta))
}

// Regularize the non-equilibrium populations by projecting onto the symmetric
// second-order Hermite tensor (Latt & Chopard, 2006). Higher kinetic moments
// are discarded while density, momentum and viscous stress are preserved.
fn collide(fin: Pop, tau: f64, smag: f64) -> Pop {
    let (delta, u) = moments(&fin);
    let eq = equilibrium(delta, u);
    let mut pi = [0.0; 6];
    for q in (1..Q).step_by(2) {
        let d = (fin[q] - eq[q]) + (fin[q + 1] - eq[q + 1]);
        let [x, y, z] = C[q].map(f64::from);
        for (v, t) in pi.iter_mut().zip([x * x, y * y, z * z, x * y, y * z, z * x]) {
            *v += d * t
        }
    }
    let [xx, yy, zz, xy, yz, zx] = pi;
    let stress = (xx * xx + yy * yy + zz * zz + 2.0 * (xy * xy + yz * yz + zx * zx)).sqrt();
    let effective = 0.5 * (tau + (tau * tau + 18.0 * std::f64::consts::SQRT_2 * smag * smag * stress / (1.0 + delta)).sqrt());
    let relax = 4.5 * (1.0 - 1.0 / effective);
    let trace = (xx + yy + zz) / 3.0;
    std::array::from_fn(|q| {
        let [x, y, z] = C[q].map(f64::from);
        let h = xx * x * x + yy * y * y + zz * z * z + 2.0 * (xy * x * y + yz * y * z + zx * z * x) - trace;
        eq[q] + W[q] * relax * h
    })
}
fn neighbor(n: [usize; 3], cell: usize, c: [i32; 3]) -> Option<usize> {
    let xyz = [cell % n[0], cell / n[0] % n[1], cell / (n[0] * n[1])];
    let mut p = [0; 3];
    for a in 0..3 {
        p[a] = xyz[a].checked_add_signed(c[a] as isize)?;
        if p[a] >= n[a] {
            return None;
        }
    }
    Some(p[0] + n[0] * (p[1] + n[1] * p[2]))
}

struct Boundary {
    index: usize,
    source: usize,
    velocity: Option<V3>,
}
pub struct Lbm {
    pub n: [usize; 3],
    pub kind: Vec<u8>,
    cells: Vec<usize>,
    interior: usize,
    sources: Vec<[u32; Q]>,
    boundaries: Vec<Boundary>,
    f: Vec<Pop>,
    next: Vec<Pop>,
    tau: f64,
    smag: f64,
}
impl Lbm {
    fn new(n: [usize; 3], kind: Vec<u8>, bc: Vec<[f64; 3]>, outlets: Vec<(u32, u32)>, tau: f64, smag: f64, initial: [f64; 3]) -> Self {
        let mut cells: Vec<_> = (0..kind.len()).filter(|&c| kind[c] == FLUID).collect();
        let interior = cells.len();
        cells.extend((0..kind.len()).filter(|&c| kind[c] == OUTLET || kind[c] == VELOCITY));
        let mut index = vec![u32::MAX; kind.len()];
        for (i, &c) in cells.iter().enumerate() {
            index[c] = i as u32
        }
        let sources = cells[..interior].iter().map(|&c| std::array::from_fn(|q| neighbor(n, c, C[OPP[q]]).map_or(u32::MAX, |j| index[j]))).collect();
        let mut donor = vec![None; kind.len()];
        for (c, d) in outlets {
            if kind[d as usize] == FLUID {
                donor[c as usize] = Some(d as usize)
            }
        }
        let mut boundaries = Vec::new();
        for (i, &c) in cells.iter().enumerate().skip(interior) {
            let vel = (kind[c] == VELOCITY).then(|| V3::from_array(bc[c]));
            let src = donor[c].or_else(|| {
                C[1..]
                    .iter()
                    .filter_map(|&offset| {
                        let j = neighbor(n, c, offset)?;
                        if kind[j] != FLUID {
                            return None;
                        }
                        let d = V3::from_array(offset.map(f64::from));
                        Some((vel.map_or(0.0, |v| v.normalize_or_zero().dot(d.normalize())) - 0.01 * d.length_squared(), j))
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|x| x.1)
            });
            if let Some(s) = src {
                boundaries.push(Boundary { index: i, source: index[s] as usize, velocity: vel })
            }
        }
        let f: Vec<_> = cells.iter().map(|&c| equilibrium(0.0, V3::from_array(if kind[c] == VELOCITY { bc[c] } else { initial }))).collect();
        Self { n, kind, cells, interior, sources, boundaries, next: f.clone(), f, tau, smag }
    }
    fn step(&mut self) {
        let old = &self.f;
        let sources = &self.sources;
        let (tau, smag) = (self.tau, self.smag);
        par_chunks(&mut self.next[..self.interior], 1, |start, chunk| {
            for (i, out) in chunk.iter_mut().enumerate() {
                let c = start + i;
                let fin = std::array::from_fn(|q| {
                    let j = sources[c][q];
                    if j == u32::MAX {
                        old[c][OPP[q]]
                    } else {
                        old[j as usize][q]
                    }
                });
                *out = collide(fin, tau, smag);
            }
        });
        // Extrapolate the post-collision non-equilibrium part from an interior
        // cell. Inlet density and outlet velocity can respond to the interior.
        for b in &self.boundaries {
            let source = self.next[b.source];
            let (dr, u) = moments(&source);
            let from = equilibrium(dr, u);
            let to = match b.velocity {
                Some(v) => equilibrium(dr, v),
                None => equilibrium(0.0, u),
            };
            self.next[b.index] = std::array::from_fn(|q| to[q] + (source[q] - from[q]));
        }
        std::mem::swap(&mut self.f, &mut self.next);
    }
    fn opening_links(&self) -> Vec<(usize, usize, usize, usize)> {
        let mut links = Vec::new();
        for (i, sources) in self.sources.iter().enumerate() {
            for (q, &src) in sources.iter().enumerate().skip(1) {
                if src == u32::MAX || (src as usize) < self.interior {
                    continue;
                }
                let src = src as usize;
                let group = usize::from(self.kind[self.cells[src]] == OUTLET);
                links.push((group, i, src, q));
            }
        }
        links
    }
    /// Net mass streamed through each open boundary per step. Equilibrium
    /// offsets W cancel between each incoming link and its outgoing opposite.
    fn mass_exchange(&self, links: &[(usize, usize, usize, usize)]) -> [f64; 2] {
        let mut net = [0.0; 2];
        for &(group, i, src, q) in links {
            net[group] += self.f[src][q] - self.f[i][OPP[q]];
        }
        [net[0], -net[1]]
    }
    fn wall_links(&self, body: &[bool]) -> Vec<(usize, usize)> {
        let mut links = Vec::new();
        for (i, &c) in self.cells[..self.interior].iter().enumerate() {
            for q in 1..Q {
                if neighbor(self.n, c, C[q]).is_some_and(|j| body[j]) {
                    links.push((i, q))
                }
            }
        }
        links
    }
    fn wall_force(&self, links: &[(usize, usize)]) -> V3 {
        // Gauge force relative to uniform ambient pressure, including on open wetted surfaces.
        links.iter().map(|&(i, q)| V3::from_array(C[q].map(f64::from)) * (2.0 * self.f[i][q])).sum()
    }
}

/// A flow problem ready to run, with the factors that turn lattice units into SI.
pub struct FlowSetup {
    pub origin: V3,
    /// cell size mm
    pub dx: f64,
    pub lbm: Lbm,
    /// cells of the part itself (walls added around a cavity are not part of it)
    pub body: Vec<bool>,
    /// m/s per lattice velocity unit
    pub u_scale: f64,
    /// fluid density kg/m³
    pub rho: f64,
    pub total_steps: usize,
    pub internal: bool,
    /// start points of the stream lines (mm)
    pub seeds: Vec<V3>,
    /// cells just inside each inlet, for the pressure drop
    pub inlet_cells: Vec<u32>,
    pub reynolds: f64,
}

pub struct FlowField {
    pub origin: V3,
    pub dx: f64,
    pub n: [usize; 3],
    pub kind: Vec<u8>,
    /// m/s
    pub u: Vec<[f64; 3]>,
    /// Pa relative to ambient
    pub p: Vec<f64>,
    /// N on the part
    pub force: V3,
    pub internal: bool,
    pub seeds: Vec<V3>,
    pub dp: f64,
    pub done: f32,
    pub mean_change: Option<f64>,
    pub peak_mach: f64,
    /// Net mass entering at the inlets and leaving at the outlets (kg/s).
    pub mass_flow: Option<[f64; 2]>,
}

impl FlowField {
    fn idx(&self, p: V3) -> Option<usize> {
        let r = (p - self.origin) / self.dx;
        if r.x < 0.0 || r.y < 0.0 || r.z < 0.0 {
            return None;
        }
        let c = [r.x as usize, r.y as usize, r.z as usize];
        (c[0] < self.n[0] && c[1] < self.n[1] && c[2] < self.n[2]).then(|| c[0] + self.n[0] * (c[1] + self.n[1] * c[2]))
    }
    /// Velocity at `p` (trilinear between cell centres; zero inside walls).
    pub fn velocity(&self, p: V3) -> Option<V3> {
        if self.kind[self.idx(p)?] == WALL {
            return None;
        }
        let r = (p - self.origin) / self.dx - V3::splat(0.5);
        let b = [r.x.floor(), r.y.floor(), r.z.floor()];
        if b[0] < 0.0 || b[1] < 0.0 || b[2] < 0.0 {
            return None;
        }
        let (i, j, k) = (b[0] as usize, b[1] as usize, b[2] as usize);
        if i + 1 >= self.n[0] || j + 1 >= self.n[1] || k + 1 >= self.n[2] {
            return None;
        }
        let t = [r.x - b[0], r.y - b[1], r.z - b[2]];
        let mut v = V3::ZERO;
        for a in 0..8 {
            let c = (i + (a & 1)) + self.n[0] * ((j + (a >> 1 & 1)) + self.n[1] * (k + (a >> 2 & 1)));
            let w = (if a & 1 == 1 { t[0] } else { 1.0 - t[0] }) * (if a >> 1 & 1 == 1 { t[1] } else { 1.0 - t[1] }) * (if a >> 2 & 1 == 1 { t[2] } else { 1.0 - t[2] });
            if self.kind[c] != WALL {
                let u = self.u[c];
                v += V3::from_array(u) * w;
            }
        }
        Some(v)
    }
    /// Pressure and speed in the fluid next to surface point `p` with outward normal `n`
    /// (for a cavity the fluid lies on the same side: the wall normal points into it).
    pub fn near_wall(&self, p: V3, n: V3) -> Option<(f32, f32)> {
        self.wall_sample(p, n).map(|(p, s)| (p as f32, s as f32))
    }
    pub(super) fn wall_sample(&self, p: V3, n: V3) -> Option<(f64, f64)> {
        for s in [0.8, 1.5, 2.3, 3.2] {
            if let Some(c) = self.idx(p + n * (self.dx * s)) {
                if self.kind[c] == FLUID {
                    let u = self.u[c];
                    return Some((self.p[c], (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()));
                }
            }
        }
        None
    }
    /// Stream lines from the seed points: polylines of (position mm, speed m/s).
    pub fn streamlines(&self) -> Vec<Vec<(V3, f32)>> {
        let mut out = vec![];
        let step = self.dx * 0.5;
        let vmax = self.u.iter().map(|u| u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).fold(0.0f64, f64::max).sqrt();
        if vmax <= 0.0 {
            return out;
        }
        for &seed in &self.seeds {
            let mut p = seed;
            let mut line = vec![];
            for _ in 0..(self.n[0] + self.n[1] + self.n[2]) * 6 {
                let Some(v1) = self.velocity(p) else { break };
                let s1 = v1.length();
                if s1 < vmax * 2e-3 {
                    break;
                }
                line.push((p, s1 as f32));
                let Some(v2) = self.velocity(p + v1 / s1 * (step * 0.5)) else { break };
                let s2 = v2.length();
                if s2 < vmax * 2e-3 {
                    break;
                }
                p += v2 / s2 * step;
            }
            if line.len() > 3 {
                out.push(line);
            }
        }
        out
    }
}

/// Runs the flow; `snapshot` receives the field a few times on the way and at the end.
pub fn run(setup: &mut FlowSetup, ctl: &Ctl, snapshot: &mut dyn FnMut(FlowField)) -> Result<(), String> {
    evolve(setup, ctl, snapshot, false).map(|_| ())
}

/// Momentum transferred to the solid at a halfway bounce-back link (mm and N).
pub(super) struct WallLoad {
    pub point: V3,
    pub outward: V3,
    pub force: V3,
}
pub(super) fn external_loading(setup: &mut FlowSetup, ctl: &Ctl) -> Result<(FlowField, Vec<WallLoad>), String> {
    let mut final_field = None;
    let loads = evolve(setup, ctl, &mut |field| final_field = Some(field), true)?;
    Ok((final_field.ok_or("Kein Windfeld berechnet.")?, loads))
}

fn evolve(setup: &mut FlowSetup, ctl: &Ctl, snapshot: &mut dyn FnMut(FlowField), wall_loading: bool) -> Result<Vec<WallLoad>, String> {
    let total = setup.total_steps;
    let avg_from = total * 2 / 3;
    let cells = setup.lbm.cells.len();
    let mut sum_u = vec![V3::ZERO; cells];
    let mut sum_p = vec![0.0; cells];
    let mut first = vec![V3::ZERO; cells];
    let mut count = 0usize;
    let mut early = 0usize;
    let links = setup.lbm.wall_links(&setup.body);
    let mut link_momentum = if wall_loading { vec![0.0; links.len()] } else { Vec::new() };
    let open_links = if setup.internal { setup.lbm.opening_links() } else { vec![] };
    let mut sum_flow = [0.0; 2];
    let mut sum_force = V3::ZERO;
    let mut peak_mach = 0.0_f64;
    for step in 1..=total {
        ctl.check()?;
        setup.lbm.step();
        let avg = step > avg_from && ((step - avg_from) % 4 == 0 || step == total);
        let picture = (!wall_loading && step % (total / 8).max(1) == 0) || step == total;
        if !avg && !picture && step % 32 != 0 {
            continue;
        }
        ctl.set(0.05 + (if wall_loading { 0.25 } else { 0.93 }) * step as f32 / total as f32);
        let mut u = if picture { vec![[0.0; 3]; setup.lbm.kind.len()] } else { vec![] };
        let mut p = if picture { vec![0.0; setup.lbm.kind.len()] } else { vec![] };
        for (i, (&c, f)) in setup.lbm.cells.iter().zip(&setup.lbm.f).enumerate() {
            let (dr, v) = moments(f);
            if !dr.is_finite() || 1.0 + dr <= 0.0 || !v.is_finite() || v.length_squared() >= 1.0 / 3.0 {
                return Err("Die Strömung ist numerisch instabil. Gitter oder Randbedingungen prüfen.".into());
            }
            peak_mach = peak_mach.max((3.0 * v.length_squared()).sqrt());
            if avg {
                sum_u[i] += v;
                sum_p[i] += dr;
                if step <= (total + avg_from) / 2 {
                    first[i] += v
                }
            }
            if picture {
                let (vel, pressure) = if step == total { (sum_u[i] / (count + 1) as f64, sum_p[i] / (count + 1) as f64) } else { (v, dr) };
                u[c] = (vel * setup.u_scale).to_array();
                p[c] = pressure * setup.rho * setup.u_scale.powi(2) / 3.0;
            }
        }
        let force = if avg || picture { setup.lbm.wall_force(&links) } else { V3::ZERO };
        let flow = if setup.internal && (picture || avg) { setup.lbm.mass_exchange(&open_links) } else { [0.0; 2] };
        if avg {
            for i in 0..2 {
                sum_flow[i] += flow[i]
            }
            count += 1;
            sum_force += force;
            for (sum, &(i, q)) in link_momentum.iter_mut().zip(&links) {
                *sum += 2.0 * setup.lbm.f[i][q];
            }
            if step <= (total + avg_from) / 2 {
                early += 1
            }
        }
        if picture {
            let mut change = None;
            if step == total && early > 0 && early < count {
                let (mut delta, mut scale) = (0.0, 0.0);
                for i in 0..setup.lbm.interior {
                    let a = first[i] / early as f64;
                    let b = (sum_u[i] - first[i]) / (count - early) as f64;
                    delta += (b - a).length_squared();
                    scale += b.length_squared();
                }
                change = Some((delta / scale.max(f64::MIN_POSITIVE)).sqrt());
            }
            let dp = setup.inlet_cells.iter().map(|&c| p[c as usize]).sum::<f64>() / setup.inlet_cells.len().max(1) as f64;
            let force = if step == total { sum_force / count as f64 } else { force };
            snapshot(FlowField {
                origin: setup.origin,
                dx: setup.dx,
                n: setup.lbm.n,
                kind: setup.lbm.kind.clone(),
                u,
                p,
                force: force * (setup.rho * (setup.dx * 1e-3 * setup.u_scale).powi(2)),
                internal: setup.internal,
                seeds: setup.seeds.clone(),
                dp,
                done: step as f32 / total as f32,
                mass_flow: setup.internal.then(|| {
                    let scale = setup.rho * (setup.dx * 1e-3).powi(2) * setup.u_scale;
                    if step == total {
                        sum_flow.map(|m| m * scale / count as f64)
                    } else {
                        flow.map(|m| m * scale)
                    }
                }),
                mean_change: change,
                peak_mach,
            });
        }
    }
    let n = setup.lbm.n;
    let scale = setup.rho * (setup.dx * 1e-3 * setup.u_scale).powi(2) / count as f64;
    Ok(link_momentum
        .into_iter()
        .zip(links)
        .map(|(sum, (i, q))| {
            let c = setup.lbm.cells[i];
            let ijk = V3::new((c % n[0]) as f64, (c / n[0] % n[1]) as f64, (c / (n[0] * n[1])) as f64);
            let dir = V3::from_array(C[q].map(f64::from));
            WallLoad { point: setup.origin + (ijk + V3::splat(0.5) + 0.5 * dir) * setup.dx, outward: -dir.normalize(), force: dir * (sum * scale) }
        })
        .collect())
}

/// dx and dt preserve the specified molecular viscosity at every grid size.
/// At very low speeds use a diffusive timestep so relaxation remains well scaled.
fn scales(speed: f64, dx: f64, nu: f64) -> Result<(f64, f64), String> {
    let scale = (speed / 0.045).max(6.0 * nu / (dx * 1e-3));
    let tau = 0.5 + 3.0 * nu / (scale * dx * 1e-3);
    if !tau.is_finite() || tau <= 0.5 || !scale.is_finite() {
        return Err("Die Strömungsparameter liegen außerhalb des auflösbaren Bereichs.".into());
    }
    Ok((scale, tau))
}
fn grid_shape(ext: V3, dx: f64, budget: usize) -> Result<[usize; 3], String> {
    let shape = (ext / dx).ceil();
    if !shape.is_finite() || shape.min_element() < 1.0 {
        return Err("Ungültige Abmessungen des Strömungsgebiets.".into());
    }
    let n = shape.to_array().map(|x| x as usize);
    if n.into_iter().try_fold(1usize, usize::checked_mul).is_none_or(|cells| cells > 8 * budget.max(64)) {
        return Err("Das Seitenverhältnis des Strömungsgebiets ist für dieses Gitter zu groß.".into());
    }
    Ok(n)
}

/// Wind tunnel around the part: `dir` is the flow direction, `speed` in m/s.
pub fn external(tris: &[[V3; 3]], bbox: &BBox, dir: V3, speed: f64, fl: &crate::model::sim::Fluid, cells: usize) -> Result<FlowSetup, String> {
    let d = dir.normalize_or_zero();
    if !d.is_finite() || d == V3::ZERO || !speed.is_finite() || speed <= 0.0 {
        return Err("Anströmung: Richtung und Geschwindigkeit müssen ungleich null sein.".into());
    }
    let size = bbox.size();
    let l = size.max_element();
    let (mut lo, mut hi) = (bbox.min, bbox.max);
    for a in 0..3 {
        let (up, down) = (l * (0.7 + 0.5 * d[a].abs()), l * (0.7 + 1.8 * d[a].abs()));
        if d[a] >= 0.0 {
            lo[a] -= up;
            hi[a] += down;
        } else {
            lo[a] -= down;
            hi[a] += up;
        }
    }
    let ext = hi - lo;
    let dx = (ext.x * ext.y * ext.z / cells as f64).cbrt();
    let n = grid_shape(ext, dx, cells)?;
    let g = Grid::voxelize(tris, lo, V3::splat(dx), n);
    if !g.solid.iter().any(|s| *s) {
        return Err("Das Modell ist für das Strömungsgitter zu klein.".into());
    }
    let total = g.cells();
    let mut kind: Vec<u8> = g.solid.iter().map(|s| if *s { WALL } else { FLUID }).collect();
    let (u_scale, tau) = scales(speed, dx, fl.nu)?;
    let ul = (d * (speed / u_scale)).to_array();
    let mut bc_u = vec![[0.0f64; 3]; total];
    let mut outlets = vec![];
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                let idx = [i, j, k];
                // inflow faces hold the free-stream velocity; all other faces are open
                // (ambient pressure, velocity taken from inside), so the flow can give way
                let mut open_axis = None;
                let mut inflow = false;
                for a in 0..3 {
                    let side = if idx[a] == 0 {
                        -1.0
                    } else if idx[a] == n[a] - 1 {
                        1.0
                    } else {
                        continue;
                    };
                    if d[a] * side < -1e-10 {
                        inflow = true;
                    } else if open_axis.is_none() {
                        open_axis = Some((a, side));
                    }
                }
                let c = g.cell(i, j, k);
                match (inflow, open_axis) {
                    (true, _) => {
                        kind[c] = VELOCITY;
                        bc_u[c] = ul;
                    }
                    (false, Some((a, side))) => {
                        let mut s = idx;
                        s[a] = (idx[a] as f64 - side) as usize;
                        kind[c] = OUTLET;
                        outlets.push((c as u32, g.cell(s[0], s[1], s[2]) as u32));
                    }
                    _ => {}
                }
            }
        }
    }
    // An external wind does not initialize flow inside sealed cavities.
    connected_passages(n, &mut kind)?;
    let re = speed * l * 1e-3 / fl.nu;
    let along = (0..3).map(|a| ext[a] * d[a].abs()).sum::<f64>() / dx;
    // stream-line seeds on a lattice upstream of the part
    let (t1, t2) = {
        let f = Frame::from_normal(V3::ZERO, d);
        (f.x, f.y)
    };
    let half = |t: V3| 0.5 * (size.x * t.x.abs() + size.y * t.y.abs() + size.z * t.z.abs());
    let start = bbox.center() - d * (half(d) + 0.45 * l);
    let mut seeds = vec![];
    let (na, nb) = (11, 9);
    for a in 0..na {
        for b in 0..nb {
            let (fa, fb) = (a as f64 / (na - 1) as f64 - 0.5, b as f64 / (nb - 1) as f64 - 0.5);
            seeds.push(start + t1 * (fa * 2.0 * (half(t1) + 0.12 * l) * 1.15) + t2 * (fb * 2.0 * (half(t2) + 0.12 * l) * 1.15));
        }
    }
    let body = g.solid.clone();
    Ok(FlowSetup {
        origin: lo,
        dx,
        lbm: Lbm::new(n, kind, bc_u, outlets, tau, if re > 4000.0 { 0.17 } else { 0.0 }, ul),
        body,
        u_scale,
        rho: fl.rho,
        total_steps: ((2.6 * along * u_scale / speed) as usize).clamp(600, 12_000),
        internal: false,
        seeds,
        inlet_cells: vec![],
        reynolds: re,
    })
}

/// An opening of a cavity: the plane of the picked end face and the box around it.
pub struct Opening {
    pub point: V3,
    pub normal: V3,
    pub bbox: BBox,
    pub inlet: bool,
    /** m/s */
    pub speed: f64,
}

/// A prescribed inflow in one sealed passage cannot discharge through an
/// outlet in another. Ignore sealed voids that have no selected opening.
fn connected_passages(n: [usize; 3], kind: &mut [u8]) -> Result<(), String> {
    let mut seen = vec![false; kind.len()];
    for start in 0..kind.len() {
        if kind[start] != FLUID || seen[start] {
            continue;
        }
        let mut component = vec![start];
        seen[start] = true;
        let (mut inlet, mut outlet) = (false, false);
        let mut i = 0;
        while i < component.len() {
            let cell = component[i];
            i += 1;
            for &dir in &C[1..] {
                if let Some(j) = neighbor(n, cell, dir) {
                    match kind[j] {
                        FLUID if !seen[j] && dir.iter().filter(|&&d| d != 0).count() == 1 => {
                            component.push(j);
                            seen[j] = true
                        }
                        VELOCITY => inlet = true,
                        OUTLET => outlet = true,
                        _ => {}
                    }
                }
            }
        }
        if inlet != outlet {
            return Err("Jeder durchströmte Hohlraum braucht einen verbundenen Einlass und Auslass.".into());
        }
        if !inlet {
            for c in component {
                kind[c] = WALL
            }
        }
    }
    Ok(())
}

/// Flow through the cavity of the part, closed by the picked inlet and outlet faces.
pub fn internal(tris: &[[V3; 3]], bbox: &BBox, openings: &[Opening], fl: &crate::model::sim::Fluid, cells: usize) -> Result<FlowSetup, String> {
    let u_ref = openings.iter().filter(|o| o.inlet).map(|o| o.speed).fold(0.0, f64::max);
    if u_ref <= 0.0 || openings.iter().any(|o| o.inlet && (!o.speed.is_finite() || o.speed <= 0.0)) {
        return Err("Einlass: die Geschwindigkeit muss größer als null sein.".into());
    }
    if !openings.iter().any(|o| !o.inlet) {
        return Err("Für eine interne Strömung wird mindestens ein Auslass benötigt.".into());
    }
    let size = bbox.size();
    let dx = (size.x * size.y * size.z / cells as f64).cbrt();
    let (u_scale, tau) = scales(u_ref, dx, fl.nu)?;
    let pad = 4.0 * dx;
    let lo = bbox.min - V3::splat(pad);
    let ext = size + V3::splat(2.0 * pad);
    let n = grid_shape(ext, dx, cells)?;
    let g = Grid::voxelize(tris, lo, V3::splat(dx), n);
    let total = g.cells();
    const CAP: u8 = 100;
    let mut kind: Vec<u8> = g.solid.iter().map(|s| if *s { WALL } else { FLUID }).collect();
    let mut cap_of = vec![usize::MAX; total];
    for (oi, o) in openings.iter().enumerate() {
        for k in 0..n[2] {
            for j in 0..n[1] {
                for i in 0..n[0] {
                    let c = g.cell(i, j, k);
                    if g.solid[c] {
                        continue;
                    }
                    let q = g.center(i, j, k);
                    let hgt = (q - o.point).dot(o.normal);
                    if hgt <= 0.0 || hgt > 1.6 * dx {
                        continue;
                    }
                    let foot = q - o.normal * hgt;
                    if (0..3).all(|a| foot[a] >= o.bbox.min[a] - 0.6 * dx && foot[a] <= o.bbox.max[a] + 0.6 * dx) {
                        kind[c] = CAP;
                        cap_of[c] = oi;
                    }
                }
            }
        }
    }
    // everything reachable from outside without crossing a cap is not part of the cavity
    let mut outside = vec![false; total];
    let mut stack = vec![0usize];
    outside[0] = true;
    while let Some(c) = stack.pop() {
        let (i, j, k) = (c % n[0], (c / n[0]) % n[1], c / (n[0] * n[1]));
        let mut visit = |q: usize| {
            if kind[q] == FLUID && !outside[q] {
                outside[q] = true;
                stack.push(q);
            }
        };
        if i > 0 {
            visit(c - 1);
        }
        if i + 1 < n[0] {
            visit(c + 1);
        }
        if j > 0 {
            visit(c - n[0]);
        }
        if j + 1 < n[1] {
            visit(c + n[0]);
        }
        if k > 0 {
            visit(c - n[0] * n[1]);
        }
        if k + 1 < n[2] {
            visit(c + n[0] * n[1]);
        }
    }
    let nfluid = (0..total).filter(|&c| kind[c] == FLUID && !outside[c]).count();
    if nfluid < 8 {
        return Err("Kein geschlossenes Fluidvolumen gefunden: jede Öffnung des Hohlraums braucht einen Einlass oder Auslass (die ebene Stirnfläche um die Öffnung wählen).".into());
    }
    for c in 0..total {
        if outside[c] {
            kind[c] = WALL;
        }
    }
    let mut bc_u = vec![[0.0f64; 3]; total];
    let mut outlets = vec![];
    let mut inlet_cells = vec![];
    let mut seeds = vec![];
    let mut found = vec![false; openings.len()];
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                let c = g.cell(i, j, k);
                if kind[c] != CAP {
                    continue;
                }
                let o = &openings[cap_of[c] as usize];
                // Attach only the cap layer which touches a real interior cell.
                let donor = C[1..]
                    .iter()
                    .filter_map(|&dir| {
                        let j = neighbor(n, c, dir)?;
                        let d = V3::from_array(dir.map(f64::from));
                        let alignment = -d.normalize().dot(o.normal);
                        (kind[j] == FLUID && alignment > 0.0).then_some((alignment, j))
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0));
                let Some((_, back)) = donor else {
                    kind[c] = WALL;
                    continue;
                };
                found[cap_of[c]] = true;
                if o.inlet {
                    kind[c] = VELOCITY;
                    bc_u[c] = (-o.normal * (o.speed / u_scale)).to_array();
                    inlet_cells.push(back as u32);
                    seeds.push(g.center(i, j, k) - o.normal * (dx * 1.2));
                } else {
                    kind[c] = OUTLET;
                    outlets.push((c as u32, back as u32));
                }
            }
        }
    }
    if let Some(i) = found.iter().position(|f| !*f) {
        return Err(format!("{} liegt an keiner Öffnung des Hohlraums.", if openings[i].inlet { "Der Einlass" } else { "Ein Auslass" }));
    }
    connected_passages(n, &mut kind)?;
    inlet_cells.sort_unstable();
    inlet_cells.dedup();
    if seeds.len() > 70 {
        let st = seeds.len().div_ceil(70);
        seeds = seeds.into_iter().step_by(st).collect();
    }
    // Project each voxelized opening onto its best-resolved coordinate plane.
    // Count each projected column once, then lift area and edge lengths back
    // into the actual inlet plane to estimate the hydraulic diameter 4A/P.
    let mut footprints = vec![std::collections::HashSet::new(); openings.len()];
    let axes: Vec<_> = openings
        .iter()
        .map(|o| {
            let n = o.normal.abs();
            if n.x >= n.y && n.x >= n.z {
                0
            } else if n.y >= n.z {
                1
            } else {
                2
            }
        })
        .collect();
    for (c, &kind_c) in kind.iter().enumerate() {
        if kind_c == VELOCITY {
            let id = cap_of[c];
            let axis = axes[id];
            let xyz = [c % n[0], c / n[0] % n[1], c / (n[0] * n[1])];
            footprints[id].insert([xyz[(axis + 1) % 3] as isize, xyz[(axis + 2) % 3] as isize]);
        }
    }
    let mut re = 0.0_f64;
    for (i, points) in footprints.iter().enumerate().filter(|(_, p)| !p.is_empty()) {
        let axis = axes[i];
        let normal = openings[i].normal;
        let area = points.len() as f64 * dx * dx / normal[axis].abs();
        let mut perimeter = 0.0;
        for &p in points {
            for d in 0..2 {
                let tangent = (axis + 2 - d) % 3;
                let edge = dx * (normal[tangent] / normal[axis]).hypot(1.0);
                for sign in [-1, 1] {
                    let mut other = p;
                    other[d] += sign;
                    if !points.contains(&other) {
                        perimeter += edge
                    }
                }
            }
        }
        re = re.max(openings[i].speed * 4.0 * area / perimeter * 1e-3 / fl.nu);
    }
    let path = (n[0] + n[1] + n[2]) as f64;
    let body = g.solid.clone();
    Ok(FlowSetup {
        origin: lo,
        dx,
        lbm: Lbm::new(n, kind, bc_u, outlets, tau, if re > 4000.0 { 0.17 } else { 0.0 }, [0.0; 3]),
        body,
        u_scale,
        rho: fl.rho,
        total_steps: ((3.0 * path * u_scale / u_ref) as usize).clamp(800, 14_000),
        internal: true,
        seeds,
        inlet_cells,
        reynolds: re,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn duct_error(width: usize) -> (f64, f64) {
        // Exact fully developed solution of nu * Laplacian(u_x) = -G,
        // no slip on all four walls. Prescribe that velocity at the inlet
        // and ambient pressure at the outlet. Measure G independently inside.
        let n = [4 * width + 2, width + 2, width + 2];
        let cells = n.iter().product();
        let mut kind = vec![WALL; cells];
        let mut bc = vec![[0.0; 3]; cells];
        let mut outlets = Vec::new();
        let (nu, g) = (0.1, 1e-5);
        let cell = |i, j, k| i + n[0] * (j + n[1] * k);
        let exact = |j: usize, k: usize| {
            let y = (j as f64 - 0.5) / width as f64 - 0.5;
            let z = (k as f64 - 0.5) / width as f64 - 0.5;
            let pi = std::f64::consts::PI;
            let series = (0..40)
                .map(|m| {
                    let odd = (2 * m + 1) as f64;
                    (-1.0_f64).powi(m) * (pi * odd * y).cos() * (1.0 - (pi * odd * z).cosh() / (pi * odd * 0.5).cosh()) / odd.powi(3)
                })
                .sum::<f64>();
            4.0 * g * (width as f64).powi(2) / (nu * pi.powi(3)) * series
        };
        for k in 1..=width {
            for j in 1..=width {
                for i in 0..n[0] {
                    let c = cell(i, j, k);
                    if i == 0 {
                        kind[c] = VELOCITY;
                        bc[c][0] = exact(j, k)
                    } else if i == n[0] - 1 {
                        kind[c] = OUTLET;
                        outlets.push((c as u32, (c - 1) as u32))
                    } else {
                        kind[c] = FLUID
                    }
                }
            }
        }
        let mut lbm = Lbm::new(n, kind, bc, outlets, 0.5 + 3.0 * nu, 0.0, [0.0; 3]);
        for _ in 0..18 * width * width {
            lbm.step()
        }
        let mid = width / 2;
        let sample = |i| moments(&lbm.f[lbm.cells.iter().position(|&c| c == cell(i, mid, mid)).unwrap()]);
        let gradient = (sample(width).0 - sample(3 * width).0) / (6.0 * width as f64);
        let speed = sample(2 * width).1.x;
        eprintln!("Square duct: gradient {gradient} (exact {g}), centre velocity {speed} (exact {})", exact(mid, mid));
        ((gradient / g - 1.0).abs(), (speed / exact(mid, mid) - 1.0).abs())
    }

    #[test]
    fn laminar_square_duct_reproduces_the_pressure_gradient() {
        let coarse = duct_error(6);
        let fine = duct_error(10);
        assert!(fine.0 < 0.025 && fine.1 < 0.025);
        assert!(fine.0 < coarse.0 * 0.65 && fine.1 < coarse.1 * 0.65);
    }

    #[test]
    fn a_disconnected_outlet_cannot_relieve_a_sealed_inlet() {
        let n = [7, 1, 1];
        let mut kind = [VELOCITY, FLUID, FLUID, WALL, FLUID, FLUID, OUTLET];
        assert!(connected_passages(n, &mut kind).is_err());
        let mut sealed = [VELOCITY, FLUID, OUTLET, WALL, FLUID, FLUID, WALL];
        connected_passages(n, &mut sealed).unwrap();
        assert_eq!(sealed, [VELOCITY, FLUID, OUTLET, WALL, WALL, WALL, WALL]);
    }
    #[test]
    fn molecular_viscosity_survives_the_lattice_unit_conversion() {
        for speed in [1e-8, 0.01, 10.0] {
            for dx in [0.1, 2.0, 50.0] {
                for fluid in crate::model::sim::FLUIDS {
                    let (scale, tau) = scales(speed, dx, fluid.nu).unwrap();
                    let physical = (tau - 0.5) / 3.0 * scale * dx * 1e-3;
                    assert!((physical / fluid.nu - 1.0).abs() < 1e-8);
                }
            }
        }
    }
}
