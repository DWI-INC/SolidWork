//! Assemble just the free coordinates. Each node can have its own orthonormal
//! basis, so an inclined roller or an intersection of rollers is imposed exactly.
use super::element::Blocks;
use super::fea::Ctl;
use super::mesh::Mesh;
use crate::kernel::math::V3;
use faer::prelude::Solve;
use faer::sparse::{linalg::solvers::Llt, SparseColMat, SymbolicSparseColMat};
use faer::{Mat, Side};
use glam::DMat3;

#[derive(Default, Clone)]
pub struct NodeSpace {
    normals: Vec<V3>,
    pub value: V3,
    pub axes: [V3; 3],
    pub dim: usize,
    pub start: usize,
}
impl NodeSpace {
    pub fn prescribe(&mut self, dir: V3, value: f64) -> Result<(), String> {
        let dir = dir.try_normalize().ok_or("Ungültige Richtung einer Randbedingung.")?;
        if !value.is_finite() {
            return Err("Ungültiger Wert einer Randbedingung.".into());
        }
        let mut v = dir;
        for &n in &self.normals {
            v -= n * n.dot(v)
        }
        let mismatch = value - dir.dot(self.value);
        if v.length() < 1e-10 {
            if mismatch.abs() > 1e-10 * (1.0 + value.abs() + self.value.length()) {
                return Err("Widersprüchliche Randbedingungen am selben Knoten.".into());
            }
        } else {
            let n = v.normalize();
            self.value += n * (mismatch / dir.dot(n));
            self.normals.push(n);
        }
        Ok(())
    }
    pub fn normals(&self) -> &[V3] {
        &self.normals
    }
    pub fn finish(nodes: &mut [Self], dimensions: usize) -> usize {
        let mut offset = 0;
        for node in nodes {
            node.start = offset;
            for axis in [V3::X, V3::Y, V3::Z].into_iter().take(dimensions) {
                let mut v = axis;
                for n in node.normals.iter().chain(&node.axes[..node.dim]) {
                    v -= *n * v.dot(*n)
                }
                if v.length() > 1e-10 && node.dim + node.normals.len() < dimensions {
                    node.axes[node.dim] = v.normalize();
                    node.dim += 1;
                }
            }
            offset += node.dim;
        }
        offset
    }
    pub fn expand(&self, x: &[f64]) -> V3 {
        (0..self.dim).fold(V3::ZERO, |u, c| u + self.axes[c] * x[self.start + c])
    }
}

/// Contributions that only arise on a surface, indexed by column node.
pub type Film = [Vec<(usize, f64)>];
pub struct System {
    matrix: SparseColMat<u32, f64>,
    factor: Option<Llt<u32, f64>>,
    diag: Vec<f64>,
}

pub fn dot(x: &[f64], y: &[f64]) -> f64 {
    x.iter().zip(y).map(|(a, b)| a * b).sum()
}

impl System {
    pub fn assemble(mesh: &Mesh, space: &[NodeSpace], k: &Blocks, film: &Film, ctl: &Ctl) -> Result<Self, String> {
        let n = space.last().map_or(0, |s| s.start + s.dim);
        let mut ptr = vec![0];
        let mut rows = Vec::new();
        let mut vals = Vec::new();
        let mut diag = vec![0.0; n];
        let mut blocks = vec![DMat3::ZERO; mesh.nodes.len()];
        let mut mark = vec![usize::MAX; mesh.nodes.len()];
        let mut touched = Vec::new();
        for (j, s) in space.iter().enumerate() {
            if j % 256 == 0 {
                ctl.check()?
            }
            if s.dim == 0 {
                continue;
            }
            touched.clear();
            let mut add = |i: usize, b: DMat3| {
                if i < j || space[i].dim == 0 {
                    return;
                }
                if mark[i] != j {
                    blocks[i] = b;
                    mark[i] = j;
                    touched.push(i)
                } else {
                    blocks[i] += b
                }
            };
            for &(e, b) in &mesh.incident[j] {
                for (a, &i) in mesh.elems[e].iter().enumerate() {
                    add(i as usize, k[a][b])
                }
            }
            if !film.is_empty() {
                for &(i, v) in &film[j] {
                    add(i, DMat3::from_diagonal(V3::new(v, 0.0, 0.0)))
                }
            }
            touched.sort_unstable();
            for b in 0..s.dim {
                let col = s.start + b;
                for &i in &touched {
                    let node = &space[i];
                    let load = blocks[i] * s.axes[b];
                    for a in 0..node.dim {
                        let row = node.start + a;
                        if row < col {
                            continue;
                        }
                        let v = node.axes[a].dot(load);
                        if row == col {
                            diag[col] = v
                        }
                        if v != 0.0 {
                            rows.push(row as u32);
                            vals.push(v)
                        }
                    }
                }
                ptr.push(u32::try_from(rows.len()).map_err(|_| "Das Netz ist zu groß.")?);
            }
        }
        if diag.iter().any(|d| !d.is_finite() || *d <= 0.0) {
            return Err("Die Systemmatrix hat eine ungültige Diagonale.".into());
        }
        let matrix = SparseColMat::new(SymbolicSparseColMat::new_checked(n, n, ptr, None, rows), vals);
        // Reuse the factor for repeated modal right-hand sides. Large meshes use
        // sparse PCG to avoid the memory growth of a three-dimensional factor.
        let factor =
            if n > 0 && n <= 65_000 { Some(matrix.sp_cholesky(Side::Lower).map_err(|_| "Die Systemmatrix ist singulär. Randbedingungen und Netz prüfen.")?) } else { None };
        ctl.check()?;
        Ok(Self { matrix, factor, diag })
    }
    pub fn apply(&self, x: &[f64], out: &mut [f64]) {
        out.fill(0.0);
        let (sym, val) = self.matrix.parts();
        let ptr = sym.col_ptr();
        let rows = sym.row_idx();
        for j in 0..x.len() {
            for i in ptr[j] as usize..ptr[j + 1] as usize {
                let r = rows[i] as usize;
                let a = val[i];
                out[r] += a * x[j];
                if r != j {
                    out[j] += a * x[r]
                }
            }
        }
    }
    pub fn solve(&self, b: &[f64], tol: f64, ctl: &Ctl) -> Result<(Vec<f64>, usize, f64), String> {
        ctl.check()?;
        let n = b.len();
        let norm = dot(b, b).sqrt();
        let mut x = vec![0.0; n];
        if norm == 0.0 {
            return Ok((x, 0, 0.0));
        }
        if !norm.is_finite() {
            return Err("Ungültige Last im Gleichungssystem.".into());
        }
        let mut r = b.to_vec();
        let mut z = vec![0.0; n];
        let mut p = vec![0.0; n];
        let mut ap = vec![0.0; n];
        let mut rz_prev = 0.0;
        let mut restart = true;
        for it in 1..=30_000 {
            ctl.check()?;
            if let Some(factor) = &self.factor {
                let correction = factor.solve(Mat::from_fn(n, 1, |i, _| r[i]));
                for i in 0..n {
                    x[i] += correction[(i, 0)]
                }
            } else {
                for i in 0..n {
                    z[i] = r[i] / self.diag[i]
                }
                let rz = dot(&r, &z);
                let beta = if restart { 0.0 } else { rz / rz_prev };
                for i in 0..n {
                    p[i] = z[i] + beta * p[i]
                }
                self.apply(&p, &mut ap);
                let alpha = rz / dot(&p, &ap);
                if !alpha.is_finite() || alpha <= 0.0 {
                    return Err("Der iterative Löser ist zusammengebrochen.".into());
                }
                for i in 0..n {
                    x[i] += alpha * p[i];
                    r[i] -= alpha * ap[i]
                }
                rz_prev = rz;
                restart = false;
            }
            if self.factor.is_some() || dot(&r, &r).sqrt() <= tol * norm {
                self.apply(&x, &mut ap);
                for i in 0..n {
                    r[i] = b[i] - ap[i]
                }
                let rel = dot(&r, &r).sqrt() / norm;
                if rel <= tol {
                    return Ok((x, it, rel));
                }
                if !rel.is_finite() || self.factor.is_some() && it >= 4 {
                    break;
                }
                restart = true;
            }
        }
        Err("Die geforderte Genauigkeit des Gleichungssystems wurde nicht erreicht.".into())
    }
}

pub fn apply_elements(mesh: &Mesh, k: &Blocks, x: &[V3]) -> Vec<V3> {
    let mut out = vec![V3::ZERO; x.len()];
    for en in &mesh.elems {
        for (a, &i) in en.iter().enumerate() {
            for (b, &j) in en.iter().enumerate() {
                out[i as usize] += k[a][b] * x[j as usize]
            }
        }
    }
    out
}

pub fn reduce(nodes: &[NodeSpace], x: &[V3]) -> Vec<f64> {
    nodes.iter().zip(x).flat_map(|(s, v)| s.axes[..s.dim].iter().map(|d| d.dot(*v))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{element, mesh::Grid};
    use std::sync::atomic::{AtomicBool, AtomicU32};

    #[test]
    fn iterative_solver_reaches_the_true_residual() {
        // Exercise the same branch selected for meshes too large to factor.
        let mesh = Mesh::from_grid(Grid { origin: V3::ZERO, h: V3::new(1.0, 0.8, 0.45), n: [3, 2, 2], solid: vec![true; 12] }).unwrap();
        let mut spaces = vec![NodeSpace::default(); mesh.nodes.len()];
        for (s, p) in spaces.iter_mut().zip(&mesh.nodes) {
            if p.x == 0.0 {
                for dir in [V3::X, V3::Y, V3::Z] {
                    s.prescribe(dir, 0.0).unwrap()
                }
            }
        }
        let n = NodeSpace::finish(&mut spaces, 3);
        let ctl = Ctl { cancel: &AtomicBool::new(false), progress: &AtomicU32::new(0) };
        let el = element::Elastic::new(mesh.grid.h, 210000.0, 0.3, 7.85e-9);
        let mut sys = System::assemble(&mesh, &spaces, &el.k, &[], &ctl).unwrap();
        sys.factor = None;
        let x: Vec<_> = (0..n).map(|i| (0.2 * i as f64).sin() * 1e-4).collect();
        let mut b = vec![0.0; n];
        sys.apply(&x, &mut b);
        let (solution, _, resid) = sys.solve(&b, 1e-11, &ctl).unwrap();
        assert!(resid <= 1e-11);
        assert!(solution.iter().zip(x).all(|(a, b)| (a - b).abs() < 1e-10));
    }
}
