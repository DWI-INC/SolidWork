//! Fully integrated tensor-product Lagrange brick. Natural coordinates are in [0,1].
//! Three-point Gauss integration is exact for the stiffness, mass and thermal coupling
//! integrands of this affine, homogeneous element.
use super::mesh::{basis, Mesh, NODES};
use crate::kernel::math::V3;
use glam::DMat3;

pub type Blocks = [[DMat3; NODES]; NODES];
pub type Scalars = [[f64; NODES]; NODES];

pub fn gradient(l: [f64; 3], h: V3) -> [V3; NODES] {
    let b = l.map(basis);
    let d = l.map(|t| [4.0 * t - 3.0, 4.0 - 8.0 * t, 4.0 * t - 1.0]);
    std::array::from_fn(|a| {
        let (i, j, k) = (a % 3, a / 3 % 3, a / 9);
        V3::new(d[0][i] * b[1][j] * b[2][k], b[0][i] * d[1][j] * b[2][k], b[0][i] * b[1][j] * d[2][k]) / h
    })
}

pub fn node_coords(a: usize) -> [f64; 3] {
    [a % 3, a / 3 % 3, a / 9].map(|i| i as f64 * 0.5)
}

pub fn gauss(h: V3, mut visit: impl FnMut(f64, [f64; NODES], [V3; NODES])) {
    let t = (3.0_f64 / 5.0).sqrt();
    let points = [(1.0 - t) * 0.5, 0.5, (1.0 + t) * 0.5];
    let weights = [5.0 / 18.0, 4.0 / 9.0, 5.0 / 18.0];
    for a in 0..NODES {
        let (i, j, k) = (a % 3, a / 3 % 3, a / 9);
        let l = [points[i], points[j], points[k]];
        visit(h.x * h.y * h.z * weights[i] * weights[j] * weights[k], Mesh::weights(l), gradient(l, h));
    }
}

pub fn outer(a: V3, b: V3) -> DMat3 {
    DMat3::from_cols(a * b.x, a * b.y, a * b.z)
}

pub struct Elastic {
    pub k: Box<Blocks>,
    pub mass: Scalars,
    /// Integral of grad(N_i) N_j, multiplied by the thermal modulus when loading.
    pub expansion: [[V3; NODES]; NODES],
    pub lambda: f64,
    pub mu: f64,
}
impl Elastic {
    pub fn new(h: V3, e: f64, nu: f64, rho: f64) -> Self {
        let mu = e / (2.0 * (1.0 + nu));
        let lambda = 2.0 * mu * nu / (1.0 - 2.0 * nu);
        let mut k = Box::new([[DMat3::ZERO; NODES]; NODES]);
        let mut mass = [[0.0; NODES]; NODES];
        let mut expansion = [[V3::ZERO; NODES]; NODES];
        gauss(h, |w, n, g| {
            for i in 0..NODES {
                for j in 0..NODES {
                    k[i][j] += (DMat3::IDENTITY * (mu * g[i].dot(g[j])) + outer(g[i], g[j]) * lambda + outer(g[j], g[i]) * mu) * w;
                    mass[i][j] += rho * w * n[i] * n[j];
                    expansion[i][j] += g[i] * (w * n[j]);
                }
            }
        });
        Self { k, mass, expansion, lambda, mu }
    }
    pub fn stress(&self, du: DMat3, thermal_strain: f64) -> [f64; 6] {
        let strain = (du + du.transpose()) * 0.5 - DMat3::IDENTITY * thermal_strain;
        let trace = strain.x_axis.x + strain.y_axis.y + strain.z_axis.z;
        let stress = strain * (2.0 * self.mu) + DMat3::IDENTITY * (self.lambda * trace);
        [stress.x_axis.x, stress.y_axis.y, stress.z_axis.z, stress.x_axis.y, stress.y_axis.z, stress.z_axis.x]
    }
}
