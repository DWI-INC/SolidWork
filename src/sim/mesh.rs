//! Voxel mesh of a solid: the part is sampled on a regular grid of box cells (using cell-centre
//! classification). Each occupied cell becomes a 27-node quadratic brick.

use crate::kernel::math::*;
use crate::kernel::topology::Topology;
use std::collections::HashMap;

pub const NONE: u32 = u32::MAX;

pub fn threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 12)
}

/// Runs `f(start, chunk)` on slices of `data` in parallel; chunk lengths are multiples of `unit`.
pub fn par_chunks<T: Send>(data: &mut [T], unit: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let units = data.len() / unit.max(1);
    let t = threads().min(units.max(1));
    if t <= 1 || data.len() < 16_384 {
        f(0, data);
        return;
    }
    let per = units.div_ceil(t) * unit;
    std::thread::scope(|s| {
        for (i, c) in data.chunks_mut(per).enumerate() {
            let f = &f;
            s.spawn(move || f(i * per, c));
        }
    });
}

pub fn tris_of(topo: &Topology) -> Vec<[V3; 3]> {
    let mut out = vec![];
    for p in &topo.polys {
        for k in 1..p.len() - 1 {
            out.push([topo.positions[p[0]], topo.positions[p[k]], topo.positions[p[k + 1]]]);
        }
    }
    out
}

pub fn signed_volume(tris: &[[V3; 3]], origin: V3) -> f64 {
    tris.iter()
        .map(|tri| {
            let [a, b, c] = tri.map(|p| p - origin);
            a.dot(b.cross(c)) / 6.0
        })
        .sum()
}

/// Splits a triangle (longest edge first) until no edge is longer than `max_edge`.
pub fn subdivide(t: [V3; 3], max_edge: f64, depth: u32, f: &mut impl FnMut([V3; 3])) {
    let l = [(t[1] - t[0]).length_squared(), (t[2] - t[1]).length_squared(), (t[0] - t[2]).length_squared()];
    let k = if l[0] >= l[1] && l[0] >= l[2] {
        0
    } else if l[1] >= l[2] {
        1
    } else {
        2
    };
    if l[k] <= max_edge * max_edge || depth == 0 {
        f(t);
        return;
    }
    let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
    let m = (a + b) * 0.5;
    subdivide([a, m, c], max_edge, depth - 1, f);
    subdivide([m, b, c], max_edge, depth - 1, f);
}

#[derive(Clone)]
pub struct Grid {
    pub origin: V3,
    pub h: V3,
    pub n: [usize; 3],
    pub solid: Vec<bool>,
}

impl Grid {
    pub fn cell(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.n[0] * (j + self.n[1] * k)
    }
    pub fn cells(&self) -> usize {
        self.n[0] * self.n[1] * self.n[2]
    }
    pub fn center(&self, i: usize, j: usize, k: usize) -> V3 {
        self.origin + V3::new((i as f64 + 0.5) * self.h.x, (j as f64 + 0.5) * self.h.y, (k as f64 + 0.5) * self.h.z)
    }
    /// Cell containing `p`, if inside the grid.
    pub fn cell_at(&self, p: V3) -> Option<[usize; 3]> {
        let r = (p - self.origin) / self.h;
        if r.x < 0.0 || r.y < 0.0 || r.z < 0.0 {
            return None;
        }
        let c = [r.x as usize, r.y as usize, r.z as usize];
        (c[0] < self.n[0] && c[1] < self.n[1] && c[2] < self.n[2]).then_some(c)
    }

    /// Cell counts for a box of `size` with about `target` cells. Thin directions get up to
    /// four layers as long as the cells stay within an aspect ratio of 4.
    pub fn plan(size: V3, target: usize, cubic: bool) -> [usize; 3] {
        let s = size.max(V3::splat(1e-6));
        let mut h = (s.x * s.y * s.z / target.max(1) as f64).cbrt();
        let mut n = [1usize; 3];
        for _ in 0..16 {
            for a in 0..3 {
                let min_l = if cubic { 1.0 } else { (s[a] / (h / 4.0)).ceil().clamp(1.0, 4.0) };
                n[a] = ((s[a] / h).round().max(min_l) as usize).clamp(1, 600);
            }
            let total = (n[0] * n[1] * n[2]) as f64;
            h *= (total / target.max(1) as f64).powf(1.0 / 3.0).clamp(0.7, 1.4);
        }
        n
    }

    /// Marks the cells whose centre lies inside the closed triangle mesh (ray parity along X).
    pub fn voxelize(tris: &[[V3; 3]], origin: V3, h: V3, n: [usize; 3]) -> Grid {
        // Work in local grid units. The half-open edge rule gives a shared
        // triangle edge to exactly one of its neighbours, including when a ray
        // falls on a diagonal. Odd-even fill handles inner cavity surfaces.
        let mut hits: Vec<Vec<f64>> = vec![Vec::new(); n[1] * n[2]];
        for tri in tris {
            let mut p = tri.map(|p| (p - origin) / h);
            let mut yz = p.map(|q| V2::new(q.y, q.z));
            let mut area = (yz[1] - yz[0]).perp_dot(yz[2] - yz[0]);
            if area == 0.0 {
                continue;
            }
            if area < 0.0 {
                yz.swap(1, 2);
                p.swap(1, 2);
                area = -area
            }
            let lo = (yz[0].min(yz[1]).min(yz[2]) - V2::splat(0.5)).ceil().max(V2::ZERO);
            let hi = (yz[0].max(yz[1]).max(yz[2]) - V2::splat(0.5)).floor();
            if hi.min_element() < 0.0 {
                continue;
            }
            for k in lo.y as usize..=(hi.y as usize).min(n[2] - 1) {
                for j in lo.x as usize..=(hi.x as usize).min(n[1] - 1) {
                    let point = V2::new(j as f64 + 0.5, k as f64 + 0.5);
                    let mut numerator = 0.0;
                    let inside = (0..3).all(|a| {
                        let from = yz[(a + 1) % 3];
                        let edge = yz[(a + 2) % 3] - from;
                        let value = edge.perp_dot(point - from);
                        numerator += value * (p[a].x - p[0].x);
                        value > 0.0 || (value == 0.0 && (edge.y > 0.0 || (edge.y == 0.0 && edge.x < 0.0)))
                    });
                    if inside {
                        hits[j + n[1] * k].push(p[0].x + numerator / area)
                    }
                }
            }
        }
        let mut solid = vec![false; n.iter().product()];
        for (j, row) in hits.iter_mut().enumerate() {
            row.sort_by(f64::total_cmp);
            for pair in row.chunks_exact(2) {
                let start = (pair[0] - 0.5).ceil().max(0.0) as usize;
                let end = ((pair[1] - 0.5).ceil().max(0.0) as usize).min(n[0]);
                if start < end {
                    solid[j * n[0] + start..j * n[0] + end].fill(true)
                }
            }
        }
        Grid { origin, h, n, solid }
    }
}

/// Tensor-product node order is x + 3y + 9z, from the low to the high corner.
pub const NODES: usize = 27;
const GAUSS5: [(f64, f64); 5] = [
    (0.046910077030668, 0.118463442528095),
    (0.230765344947158, 0.239314335249683),
    (0.5, 0.284444444444444),
    (0.769234655052842, 0.239314335249683),
    (0.953089922969332, 0.118463442528095),
];
pub struct Mesh {
    pub grid: Grid,
    pub elems: Vec<[u32; NODES]>,
    pub cell_elem: Vec<u32>,
    pub nodes: Vec<V3>,
    pub incident: Vec<Vec<(usize, usize)>>,
    pub component: Vec<usize>,
    pub parts: usize,
}

/// Integral of the nine surface shape functions against one another on a CAD face.
pub struct FacePatch {
    pub nodes: [u32; 9],
    pub mass: [[f64; 9]; 9],
}
pub struct FaceMap {
    /// Node, integral of N, integral of N times the normal.
    pub nodes: Vec<(u32, f64, V3)>,
    /// Positive surface weights and normals for kinematic conditions and pure couples.
    pub supports: Vec<(u32, f64, V3)>,
    pub patches: Vec<FacePatch>,
}

pub fn basis(t: f64) -> [f64; 3] {
    [(1.0 - t) * (1.0 - 2.0 * t), 4.0 * t * (1.0 - t), t * (2.0 * t - 1.0)]
}

impl Mesh {
    /// Meshes `topo` with about `target` elements.
    pub fn build(topo: &Topology, target: usize) -> Result<Mesh, String> {
        if topo.polys.is_empty() || topo.bbox.is_empty() {
            return Err("Das Modell enthält kein Volumen.".into());
        }
        let tris = tris_of(topo);
        let (origin, size) = (topo.bbox.min, topo.bbox.size());
        if !size.is_finite() || size.min_element() <= 0.0 {
            return Err("Das Modell enthält kein dreidimensionales Volumen.".into());
        }
        let volume = signed_volume(&tris, topo.bbox.center()).abs();
        let fraction = volume / (size.x * size.y * size.z);
        if !fraction.is_finite() || fraction <= 0.0 {
            return Err("Das Modell hat kein messbares geschlossenes Volumen.".into());
        }
        // Target occupied elements. The CAD volume gives a resolution estimate
        // even for a thin-walled part which a preliminary coarse grid would miss.
        let want = (target.max(64) as f64 / fraction.clamp(0.025, 1.0)).ceil() as usize;
        let n = Grid::plan(size, want, false);
        let h = size / V3::from_array(n.map(|v| v as f64));
        Mesh::from_grid(Grid::voxelize(&tris, origin, h, n))
    }

    pub fn from_grid(grid: Grid) -> Result<Mesh, String> {
        let n = grid.n;
        if n.contains(&0)
            || !grid.origin.is_finite()
            || !grid.h.is_finite()
            || grid.h.min_element() <= 0.0
            || n.into_iter().try_fold(1usize, usize::checked_mul) != Some(grid.solid.len())
        {
            return Err("Ungültiges Volumennetz.".into());
        }
        let total = grid.solid.iter().filter(|s| **s).count();
        if total == 0 {
            return Err("Das Modell ist für das Simulationsnetz zu dünn oder enthält kein Volumen.".into());
        }
        // Face-connected components have independent degrees of freedom, even at touching corners.
        let mut comp = vec![0u32; grid.cells()];
        let mut parts = 0usize;
        let mut stack = vec![];
        for start in 0..grid.cells() {
            if !grid.solid[start] || comp[start] != 0 {
                continue;
            }
            parts += 1;
            let id = parts as u32;
            comp[start] = id;
            stack.push(start);
            while let Some(c) = stack.pop() {
                let (i, j, k) = (c % n[0], (c / n[0]) % n[1], c / (n[0] * n[1]));
                let mut visit = |q: usize| {
                    if grid.solid[q] && comp[q] == 0 {
                        comp[q] = id;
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
        }
        let mut node_id = HashMap::new();
        let mut cell_elem = vec![NONE; grid.cells()];
        let mut elems = Vec::with_capacity(total);
        let (mut nodes, mut incident, mut component) = (Vec::new(), Vec::new(), Vec::new());
        for (c, &part) in comp.iter().enumerate() {
            if part == 0 {
                continue;
            }
            let ijk = [c % n[0], c / n[0] % n[1], c / (n[0] * n[1])];
            let e = elems.len();
            cell_elem[c] = e as u32;
            elems.push(std::array::from_fn(|a| {
                let xyz = [2 * ijk[0] + a % 3, 2 * ijk[1] + a / 3 % 3, 2 * ijk[2] + a / 9];
                let id = *node_id.entry((part, xyz)).or_insert_with(|| {
                    let id = nodes.len() as u32;
                    nodes.push(grid.origin + V3::from_array(xyz.map(|x| x as f64)) * grid.h * 0.5);
                    component.push(part as usize - 1);
                    incident.push(Vec::new());
                    id
                });
                incident[id as usize].push((e, a));
                id
            }));
        }
        Ok(Mesh { grid, elems, cell_elem, nodes, incident, component, parts })
    }

    pub fn elem_volume(&self) -> f64 {
        self.grid.h.x * self.grid.h.y * self.grid.h.z
    }

    /// The element that carries surface point `p` (outward normal `n`, zero if unknown) and
    /// the point's coordinates inside it (0..1 per axis, clamped).
    pub fn locate(&self, p: V3, n: V3) -> Option<(usize, [f64; 3])> {
        let g = &self.grid;
        let local = |c: [usize; 3]| {
            let r = (p - g.origin) / g.h;
            [(r.x - c[0] as f64).clamp(0.0, 1.0), (r.y - c[1] as f64).clamp(0.0, 1.0), (r.z - c[2] as f64).clamp(0.0, 1.0)]
        };
        if n != V3::ZERO {
            return self.boundary(p, n).map(|(e, axis, side, uv)| {
                let mut l = [0.0; 3];
                l[axis] = side as f64;
                l[(axis + 1) % 3] = uv[0];
                l[(axis + 2) % 3] = uv[1];
                (e, l)
            });
        }
        let r = (p - g.origin) / g.h;
        let base = [r.x.floor() as i64, r.y.floor() as i64, r.z.floor() as i64];
        let mut best: Option<(f64, [usize; 3])> = None;
        for dk in -2..=2i64 {
            for dj in -2..=2i64 {
                for di in -2..=2i64 {
                    let c = [base[0] + di, base[1] + dj, base[2] + dk];
                    if (0..3).any(|a| c[a] < 0 || c[a] >= g.n[a] as i64) {
                        continue;
                    }
                    let c = [c[0] as usize, c[1] as usize, c[2] as usize];
                    if self.cell_elem[g.cell(c[0], c[1], c[2])] == NONE {
                        continue;
                    }
                    let d: f64 = (0..3)
                        .map(|a| {
                            let x = r[a] - c[a] as f64;
                            let o = if x < 0.0 {
                                -x
                            } else if x > 1.0 {
                                x - 1.0
                            } else {
                                0.0
                            };
                            o * o
                        })
                        .sum();
                    if best.map_or(true, |b| d < b.0) {
                        best = Some((d, c));
                    }
                }
            }
        }
        best.map(|(_, c)| (self.cell_elem[g.cell(c[0], c[1], c[2])] as usize, local(c)))
    }

    pub fn weights(l: [f64; 3]) -> [f64; NODES] {
        let [x, y, z] = l.map(basis);
        std::array::from_fn(|a| x[a % 3] * y[a / 3 % 3] * z[a / 9])
    }

    /// Find an exposed voxel face facing the CAD normal. Return the projection in
    /// that face's local coordinates; an unresolved loaded surface is an error.
    fn boundary(&self, p: V3, normal: V3) -> Option<(usize, usize, usize, [f64; 2])> {
        let r = (p - self.grid.origin) / self.grid.h;
        let base = r.floor().as_i64vec3().to_array();
        let mut best = None;
        let mut best_score = f64::INFINITY;
        for k in -1..=1 {
            for j in -1..=1 {
                for i in -1..=1 {
                    let ijk = [base[0] + i, base[1] + j, base[2] + k];
                    if (0..3).any(|a| !(0..self.grid.n[a] as i64).contains(&ijk[a])) {
                        continue;
                    }
                    let [x, y, z] = ijk.map(|v| v as usize);
                    let e = self.cell_elem[self.grid.cell(x, y, z)];
                    if e == NONE {
                        continue;
                    }
                    let l = r - V3::from_array(ijk.map(|v| v as f64));
                    for axis in 0..3 {
                        if normal[axis].abs() < 1e-8 {
                            continue;
                        }
                        let side = usize::from(normal[axis] > 0.0);
                        let mut adj = ijk;
                        adj[axis] += if side == 1 { 1 } else { -1 };
                        if (0..self.grid.n[axis] as i64).contains(&adj[axis]) && self.grid.solid[self.grid.cell(adj[0] as usize, adj[1] as usize, adj[2] as usize)] {
                            continue;
                        }
                        let mut q = l.clamp(V3::ZERO, V3::ONE);
                        q[axis] = side as f64;
                        let score = (q - l).length_squared() + 1e-8 * (1.0 - normal[axis].abs());
                        if score < best_score {
                            best = Some((e as usize, axis, side, [q[(axis + 1) % 3], q[(axis + 2) % 3]]));
                            best_score = score;
                        }
                    }
                }
            }
        }
        best
    }

    /// Split an axis-aligned CAD triangle on the grid lines before integrating
    /// it. A five-point Gauss rule in each Duffy coordinate exactly integrates
    /// the degree-eight products of the quadratic face shape functions.
    fn aligned_triangle(&self, tri: [V3; 3], normal: V3, axis: usize, emit: &mut impl FnMut(usize, usize, usize, [f64; 2], f64)) -> Result<(), String> {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let r = tri.map(|p| (p - self.grid.origin) / self.grid.h);
        let xy = r.map(|p| V2::new(p[u], p[v]));
        let min = xy[0].min(xy[1]).min(xy[2]).floor().max(V2::ZERO);
        let max = xy[0].max(xy[1]).max(xy[2]).ceil();
        for j in min.y as usize..(max.y as usize).min(self.grid.n[v]) {
            for i in min.x as usize..(max.x as usize).min(self.grid.n[u]) {
                let origin = V2::new(i as f64, j as f64);
                let mut poly = xy.map(|p| p - origin).to_vec();
                for (dim, limit, sign) in [(0, 0.0, 1.0), (0, 1.0, -1.0), (1, 0.0, 1.0), (1, 1.0, -1.0)] {
                    let Some(mut start) = poly.last().copied() else { break };
                    let mut clipped = Vec::new();
                    for &end in &poly {
                        let ds = (start[dim] - limit) * sign;
                        let de = (end[dim] - limit) * sign;
                        if (ds > 0.0 && de < 0.0) || (ds < 0.0 && de > 0.0) {
                            clipped.push(start.lerp(end, ds / (ds - de)))
                        }
                        if de >= 0.0 {
                            clipped.push(end)
                        }
                        start = end;
                    }
                    poly = clipped;
                }
                if poly.len() < 3 {
                    continue;
                }
                let mid = poly.iter().sum::<V2>() / poly.len() as f64;
                let mut pos = r[0];
                pos[u] = mid.x + i as f64;
                pos[v] = mid.y + j as f64;
                let mut face = None;
                for k in 1..poly.len() - 1 {
                    let a = poly[0];
                    let ab = poly[k] - a;
                    let ac = poly[k + 1] - a;
                    let jac = ab.perp_dot(ac).abs() * self.grid.h[u] * self.grid.h[v];
                    if jac == 0.0 {
                        continue;
                    }
                    let &(e, ax, side, _) = match &face {
                        Some(f) => f,
                        None => face.insert(self.boundary(self.grid.origin + pos * self.grid.h, normal).ok_or("Eine Randfläche ist im Netz nicht aufgelöst.")?),
                    };
                    let corner = ((self.nodes[self.elems[e][0] as usize] - self.grid.origin) / self.grid.h).round();
                    let shift = origin - V2::new(corner[u], corner[v]);
                    for &(t, wt) in &GAUSS5 {
                        for &(s, ws) in &GAUSS5 {
                            let p = (a + ab * t + ac * ((1.0 - t) * s) + shift).clamp(V2::ZERO, V2::ONE);
                            emit(e, ax, side, p.to_array(), jac * wt * ws * (1.0 - t));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn map_faces(&self, topo: &Topology, faces: &[usize], film: bool) -> Result<FaceMap, String> {
        let mut acc: HashMap<u32, (f64, V3, f64, V3)> = HashMap::new();
        let mut patches = std::collections::BTreeMap::new();
        let mut missing = false;
        for &f in faces {
            for &pi in &topo.faces[f].polys {
                let polygon = &topo.polys[pi];
                let normal = topo.planes[pi].n;
                let mut emit = |e: usize, axis: usize, side: usize, [u, v]: [f64; 2], da: f64| {
                    let stride = [1, 3, 9];
                    let nodes: [u32; 9] = std::array::from_fn(|a| self.elems[e][2 * side * stride[axis] + a % 3 * stride[(axis + 1) % 3] + a / 3 * stride[(axis + 2) % 3]]);
                    let (bu, bv) = (basis(u), basis(v));
                    let w: [f64; 9] = std::array::from_fn(|a| bu[a % 3] * bv[a / 3]);
                    let positive = |t: f64| [(1.0 - t).powi(2), 2.0 * t * (1.0 - t), t * t];
                    let (pu, pv) = (positive(u), positive(v));
                    for a in 0..9 {
                        let v = acc.entry(nodes[a]).or_default();
                        let share = da * pu[a % 3] * pv[a / 3];
                        v.0 += da * w[a];
                        v.1 += normal * (da * w[a]);
                        v.2 += share;
                        v.3 += normal * share;
                    }
                    if film {
                        let patch = patches.entry((e, axis, side)).or_insert_with(|| FacePatch { nodes, mass: [[0.0; 9]; 9] });
                        for a in 0..9 {
                            for b in 0..9 {
                                patch.mass[a][b] += da * w[a] * w[b]
                            }
                        }
                    }
                };
                for k in 1..polygon.len() - 1 {
                    let tri = [polygon[0], polygon[k], polygon[k + 1]].map(|i| topo.positions[i]);
                    if let Some(axis) = (0..3).find(|&a| normal[(a + 1) % 3].abs() < 1e-13 && normal[(a + 2) % 3].abs() < 1e-13) {
                        self.aligned_triangle(tri, normal, axis, &mut emit)?;
                        continue;
                    }
                    subdivide(tri, self.grid.h.min_element() * 0.5, 20, &mut |t| {
                        let da = (t[1] - t[0]).cross(t[2] - t[0]).length() / 6.0;
                        if da == 0.0 {
                            return;
                        }
                        for a in 0..3 {
                            let p = t[a] + ((t[(a + 1) % 3] - t[a]) + (t[(a + 2) % 3] - t[a])) / 6.0;
                            if let Some((e, axis, side, uv)) = self.boundary(p, normal) {
                                emit(e, axis, side, uv, da)
                            } else {
                                missing = true
                            }
                        }
                    });
                }
            }
        }
        if missing || acc.is_empty() {
            return Err("Eine belastete oder gelagerte Fläche ist im Netz nicht aufgelöst. Netz verfeinern.".into());
        }
        let mut nodes = Vec::new();
        let mut supports = Vec::new();
        for (n, (area, normal, positive, direction)) in acc {
            nodes.push((n, area, normal));
            if positive > 0.0 {
                supports.push((n, positive, direction))
            }
        }
        nodes.sort_by_key(|v| v.0);
        supports.sort_by_key(|v| v.0);
        Ok(FaceMap { nodes, supports, patches: patches.into_values().collect() })
    }
}
