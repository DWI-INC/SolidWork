//! Block inverse subspace iteration for K u = omega² M u. The mass matrix is
//! integrated with the same quadratic basis as the stiffness. Analytic rigid
//! motions are removed independently on each connected component.
use super::element::{Elastic, Scalars};
use super::fea::{supports, Ctl, StructIn};
use super::mesh::Mesh;
use super::system::{self, dot, NodeSpace, System};
use crate::kernel::math::{BBox, V3};
use faer::{Mat, Side};
use glam::DMat3;

type Six = [f64; 6];
fn orthogonal(v: &mut [f64], q: &[f64]) {
    let c = dot(v, q);
    for (a, b) in v.iter_mut().zip(q) {
        *a -= c * b
    }
}
fn append(mut v: Six, basis: &mut Vec<Six>) {
    for _ in 0..2 {
        for q in basis.iter() {
            orthogonal(&mut v, q)
        }
    }
    let norm = dot(&v, &v).sqrt();
    if norm > 1e-10 {
        basis.push(v.map(|x| x / norm))
    }
}

pub(super) struct Rigid {
    boxes: Vec<BBox>,
    null: Vec<Vec<Six>>,
}
impl Rigid {
    pub fn new(mesh: &Mesh, spaces: &[NodeSpace]) -> Self {
        let mut boxes = vec![BBox::default(); mesh.parts];
        for (&c, &p) in mesh.component.iter().zip(&mesh.nodes) {
            boxes[c].add(p)
        }
        let mut rows = vec![Vec::new(); mesh.parts];
        for (i, s) in spaces.iter().enumerate() {
            let c = mesh.component[i];
            let p = (mesh.nodes[i] - boxes[c].center()) / boxes[c].diagonal();
            for &d in s.normals() {
                let m = p.cross(d);
                append([d.x, d.y, d.z, m.x, m.y, m.z], &mut rows[c]);
            }
        }
        let null = rows
            .into_iter()
            .map(|mut span| {
                let rank = span.len();
                for j in 0..6 {
                    let mut unit = [0.0; 6];
                    unit[j] = 1.0;
                    append(unit, &mut span)
                }
                span.split_off(rank)
            })
            .collect();
        Self { boxes, null }
    }
    pub fn count(&self) -> usize {
        self.null.iter().map(Vec::len).sum()
    }
    fn vectors(&self, mesh: &Mesh, spaces: &[NodeSpace]) -> Vec<Vec<f64>> {
        let mut out = Vec::new();
        for (c, modes) in self.null.iter().enumerate() {
            for m in modes {
                let translation = V3::new(m[0], m[1], m[2]);
                let rotation = V3::new(m[3], m[4], m[5]);
                let u: Vec<_> = mesh
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| if mesh.component[i] == c { translation + rotation.cross((p - self.boxes[c].center()) / self.boxes[c].diagonal()) } else { V3::ZERO })
                    .collect();
                out.push(system::reduce(spaces, &u));
            }
        }
        out
    }
}

fn mass(mesh: &Mesh, spaces: &[NodeSpace], m: &Scalars, x: &[f64]) -> Vec<f64> {
    let u: Vec<_> = spaces.iter().map(|s| s.expand(x)).collect();
    let mut out = vec![V3::ZERO; u.len()];
    for en in &mesh.elems {
        for (a, &i) in en.iter().enumerate() {
            let mut r = V3::ZERO;
            for (b, &j) in en.iter().enumerate() {
                r += u[j as usize] * m[a][b]
            }
            out[i as usize] += r;
        }
    }
    system::reduce(spaces, &out)
}
struct Column {
    x: Vec<f64>,
    mx: Vec<f64>,
}
impl Column {
    fn orthonormalize(&mut self, rigid: &[Column], basis: &[Column]) -> Result<(), String> {
        for _ in 0..2 {
            for q in rigid.iter().chain(basis) {
                let c = dot(&q.x, &self.mx);
                for i in 0..self.x.len() {
                    self.x[i] -= c * q.x[i];
                    self.mx[i] -= c * q.mx[i]
                }
            }
        }
        let norm = dot(&self.x, &self.mx).sqrt();
        if !norm.is_finite() || norm <= 0.0 {
            return Err("Der modale Suchraum ist linear abhängig.".into());
        }
        for i in 0..self.x.len() {
            self.x[i] /= norm;
            self.mx[i] /= norm
        }
        Ok(())
    }
}

pub struct Mode {
    pub freq: f64,
    pub shape: Vec<V3>,
    pub resid: f64,
}
pub struct Spectrum {
    pub modes: Vec<Mode>,
    pub rigid: usize,
}

pub fn solve_modal(mesh: &Mesh, inp: &StructIn, want: usize, ctl: &Ctl) -> Result<Spectrum, String> {
    ctl.check()?;
    if inp.rho <= 0.0 {
        return Err("Die Modalanalyse benötigt eine positive Dichte.".into());
    }
    let spaces = supports(mesh, inp)?;
    let n = spaces.last().map_or(0, |s| s.start + s.dim);
    let rigid = Rigid::new(mesh, &spaces);
    let available = n.saturating_sub(rigid.count());
    if available < want || want == 0 {
        return Err("Das Netz hat zu wenige freie Schwingungsfreiheitsgrade.".into());
    }
    let width = (want + 5).min(available);
    let mut el = Elastic::new(mesh.grid.h, inp.e, inp.nu, inp.rho);
    let shift = if rigid.count() == 0 {
        0.0
    } else {
        let length = rigid.boxes.iter().map(BBox::diagonal).fold(0.0, f64::max);
        inp.e / inp.rho / length.powi(2) * 1e-4
    };
    if shift != 0.0 {
        for (a, row) in el.k.iter_mut().enumerate() {
            for (b, k) in row.iter_mut().enumerate() {
                *k += DMat3::IDENTITY * (shift * el.mass[a][b])
            }
        }
    }
    let mut rigid_basis = Vec::new();
    for x in rigid.vectors(mesh, &spaces) {
        let mut v = Column { mx: mass(mesh, &spaces, &el.mass, &x), x };
        v.orthonormalize(&[], &rigid_basis)?;
        rigid_basis.push(v);
    }
    ctl.set(0.12);
    let sys = System::assemble(mesh, &spaces, &el.k, &[], ctl)?;
    let mut rng = 0x24fa6cc644e4a93bu64;
    let mut basis = Vec::new();
    for _ in 0..width {
        let x: Vec<_> = (0..n)
            .map(|_| {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                (rng >> 11) as f64 / (1u64 << 53) as f64 - 0.5
            })
            .collect();
        let mut v = Column { mx: mass(mesh, &spaces, &el.mass, &x), x };
        v.orthonormalize(&rigid_basis, &basis)?;
        basis.push(v);
    }
    for it in 0..180 {
        let mut search = Vec::new();
        for v in &basis {
            let (x, _, _) = sys.solve(&v.mx, 1e-9, ctl)?;
            let mut q = Column { mx: mass(mesh, &spaces, &el.mass, &x), x };
            q.orthonormalize(&rigid_basis, &search)?;
            search.push(q);
        }
        let mut kx = vec![0.0; n];
        let mut reduced = Mat::zeros(width, width);
        for j in 0..width {
            sys.apply(&search[j].x, &mut kx);
            for i in j..width {
                reduced[(i, j)] = dot(&search[i].x, &kx)
            }
        }
        let eig = reduced.self_adjoint_eigen(Side::Lower).map_err(|_| "Modale Eigenwertzerlegung fehlgeschlagen.")?;
        basis.clear();
        let mut residuals = Vec::new();
        for j in 0..width {
            let mut x = vec![0.0; n];
            let mut mx = vec![0.0; n];
            for (i, q) in search.iter().enumerate() {
                let coeff = eig.U()[(i, j)];
                for k in 0..n {
                    x[k] += coeff * q.x[k];
                    mx[k] += coeff * q.mx[k]
                }
            }
            if j < want {
                sys.apply(&x, &mut kx);
                let lam = eig.S()[j];
                let r = kx.iter().zip(&mx).map(|(k, m)| (k - lam * m).powi(2)).sum::<f64>().sqrt();
                let residual = r / ((lam - shift).abs() * dot(&mx, &mx).sqrt());
                if !residual.is_finite() {
                    return Err("Ungültiger modaler Restfehler.".into());
                }
                residuals.push(residual);
            }
            basis.push(Column { x, mx });
        }
        let worst = residuals.iter().copied().fold(0.0, f64::max);
        ctl.set(0.20 + 0.74 * (-worst.max(1e-8).log10() / 6.0).clamp(0.0, 1.0) as f32);
        if worst < 1e-6 {
            let mut modes = Vec::new();
            for (j, resid) in residuals.into_iter().enumerate() {
                let lam = eig.S()[j] - shift;
                if !(lam > 0.0) {
                    return Err("Nichtpositiver elastischer Eigenwert.".into());
                }
                let mut shape: Vec<_> = spaces.iter().map(|s| s.expand(&basis[j].x)).collect();
                let peak = shape.iter().copied().max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap();
                let sign = peak.to_array().into_iter().max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap().signum();
                for v in &mut shape {
                    *v *= sign / peak.length()
                }
                modes.push(Mode { freq: lam.sqrt() / std::f64::consts::TAU, shape, resid });
            }
            return Ok(Spectrum { modes, rigid: rigid.count() });
        }
        if it == 179 {
            return Err(format!("Die Eigenformen konvergieren nicht (relativer Restfehler {worst:.2e})."));
        }
    }
    unreachable!()
}
