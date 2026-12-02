//! The original 8-node voxel solver, kept for the topology optimiser and the moldflow app.
//! Live-Simulation uses the 27-node solver in `sim::fea`; this copy drives the SIMP density
//! loop (per-element stiffness scaling) and the moldflow fill grid, which build on the
//! linear-brick mesh and its matrix-free operator.

pub mod fea;
pub mod mesh;

use crate::kernel::math::*;
use crate::kernel::topology::Topology;
use crate::model::sim::*;
use fea::StructIn;
use mesh::Mesh;

/// Loads and supports of a structural study on the 8-node mesh.
pub fn struct_input(mesh: &Mesh, topo: &Topology, study: &Study, mat: &Material, _warnings: &mut Vec<String>) -> Result<StructIn, String> {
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
                inp.spin = Some((V3::ZERO, ax, it.value * std::f64::consts::TAU / 60.0));
                continue;
            }
            _ => {}
        }
        let map = mesh.map_faces(topo, &super::run::item_faces(topo, it)?);
        let wsum: f64 = map.nodes.iter().map(|n| n.1).sum::<f64>().max(1e-300);
        match it.kind {
            ItemKind::Fixed => inp.fixed.extend(map.nodes.iter().map(|n| (n.0, [Some(0.0); 3]))),
            ItemKind::Displacement => {
                inp.fixed.extend(map.nodes.iter().map(|n| (n.0, [it.fixed[0].then_some(it.vec[0]), it.fixed[1].then_some(it.vec[1]), it.fixed[2].then_some(it.vec[2])])))
            }
            ItemKind::Frictionless | ItemKind::Symmetry => inp.slide.extend(map.nodes.iter().map(|n| (n.0, n.2))),
            ItemKind::Force => {
                let f = V3::from_array(it.vec);
                inp.forces.extend(map.nodes.iter().map(|n| (n.0, f * (n.1 / wsum))));
            }
            ItemKind::Pressure => inp.forces.extend(map.nodes.iter().map(|n| (n.0, n.2 * -it.value))),
            ItemKind::Moment => {
                let m = V3::from_array(it.vec);
                let ax = m.normalize_or_zero();
                let den: f64 = map.nodes.iter().map(|n| n.1 * ax.cross(mesh.nodes[n.0 as usize] - map.centroid).length_squared()).sum();
                if den > 1e-12 {
                    let a = m.length() / den;
                    inp.forces.extend(map.nodes.iter().map(|n| (n.0, ax.cross(mesh.nodes[n.0 as usize] - map.centroid) * (n.1 * a))));
                }
            }
            _ => {}
        }
    }
    Ok(inp)
}
