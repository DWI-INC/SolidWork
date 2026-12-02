//! Manufactured fields and refinement checks with independent continuum solutions.
use freo::kernel::math::V3;
use freo::sim::{
    fea::{self, Ctl, StructIn, ThermalIn},
    mesh::{Grid, Mesh},
};
use std::sync::atomic::{AtomicBool, AtomicU32};

fn block(n: [usize; 3], length: V3) -> Mesh {
    Mesh::from_grid(Grid { origin: V3::ZERO, h: length / V3::from_array(n.map(|x| x as f64)), n, solid: vec![true; n.iter().product()] }).unwrap()
}

#[test]
fn quadratic_harmonic_temperature_and_fourier_flux() {
    let mesh = block([3, 2, 2], V3::new(3.0, 4.0, 1.0));
    let temperature = |p: V3| 12.5 + p.x * p.x - p.y * p.y + p.x * p.y + 2.0 * p.z;
    let mut data = ThermalIn { k: 0.04, ..Default::default() };
    for (i, &p) in mesh.nodes.iter().enumerate() {
        if p.min_element() == 0.0 || p.x == 3.0 || p.y == 4.0 || p.z == 1.0 {
            data.fixed.push((i as u32, temperature(p)))
        }
    }
    let ctl = Ctl { cancel: &AtomicBool::new(false), progress: &AtomicU32::new(0) };
    let sol = fea::solve_thermal(&mesh, &data, &ctl, (0.0, 1.0)).unwrap();
    for (i, &p) in mesh.nodes.iter().enumerate() {
        assert!((sol.t[i] - temperature(p)).abs() < 1e-10);
        let grad = V3::new(2.0 * p.x + p.y, p.x - 2.0 * p.y, 2.0);
        assert!((sol.flux[i] + grad * data.k).length() < 1e-10);
    }
    assert!(sol.thermostat.abs() < 1e-10);
}

#[test]
fn a_linear_temperature_gradient_has_a_stress_free_quadratic_expansion() {
    let mesh = block([4, 2, 2], V3::new(8.0, 2.0, 4.0));
    let alpha = 1.2e-5;
    let mut s = StructIn { e: 210000.0, nu: 0.3, rho: 7.85e-9, alpha, dtemp: Some(mesh.nodes.iter().map(|p| 10.0 + 3.0 * p.x).collect()), ..Default::default() };
    for (i, &p) in mesh.nodes.iter().enumerate() {
        let v = if p == V3::ZERO {
            [Some(0.0); 3]
        } else if p == 8.0 * V3::X {
            [None, Some(0.0), Some(0.0)]
        } else if p == 2.0 * V3::Y {
            [None, None, Some(0.0)]
        } else {
            continue;
        };
        s.fixed.push((i as u32, v));
    }
    let ctl = Ctl { cancel: &AtomicBool::new(false), progress: &AtomicU32::new(0) };
    let sol = fea::solve_struct(&mesh, &s, &ctl).unwrap();
    for (i, &p) in mesh.nodes.iter().enumerate() {
        let exact = alpha * ((10.0 + 3.0 * p.x) * p - 1.5 * p.length_squared() * V3::X);
        assert!((sol.u[i] - exact).length() < 1e-11);
        assert!(sol.stress[i].iter().all(|v| v.abs() < 1e-7));
    }
}

#[test]
fn axial_frequency_converges_with_mesh_refinement() {
    // A rod with zero Poisson ratio has an exact longitudinal quarter-wave.
    let (length, e, rho) = (100.0, 210000.0_f64, 7.85e-9);
    let exact = (e / rho).sqrt() / (4.0 * length);
    let ctl = Ctl { cancel: &AtomicBool::new(false), progress: &AtomicU32::new(0) };
    let mut errors = Vec::new();
    for elements in [1, 2, 4] {
        let mesh = block([elements, 1, 1], V3::new(length, 2.0, 2.0));
        let mut s = StructIn { e, nu: 0.0, rho, ..Default::default() };
        for (i, p) in mesh.nodes.iter().enumerate() {
            s.fixed.push((i as u32, [(p.x == 0.0).then_some(0.0), Some(0.0), Some(0.0)]))
        }
        let spec = fea::solve_modal(&mesh, &s, 1, &ctl).unwrap();
        let err = (spec.modes[0].freq / exact - 1.0).abs();
        errors.push(err);
    }
    eprintln!("Axial mode relative errors (1, 2, 4 quadratic elements): {errors:?}");
    assert!(errors[0] < 0.005 && errors[1] < errors[0] / 10.0 && errors[2] < errors[1] / 10.0 && errors[2] < 2e-5);
}

#[test]
fn inclined_roller_enforces_normal_motion_and_balances_the_load() {
    let mesh = block([2, 2, 2], V3::splat(2.0));
    let mut s = StructIn { e: 1e5, nu: 0.25, rho: 1e-9, ..Default::default() };
    let normal = V3::new(2.0, 1.0, -3.0).normalize();
    for (i, &p) in mesh.nodes.iter().enumerate() {
        if p.x == 0.0 {
            s.fixed.push((i as u32, [Some(0.0); 3]))
        }
        if p.x == 2.0 {
            s.slide.push((i as u32, normal));
            s.forces.push((i as u32, normal + V3::Y))
        }
    }
    let ctl = Ctl { cancel: &AtomicBool::new(false), progress: &AtomicU32::new(0) };
    let sol = fea::solve_struct(&mesh, &s, &ctl).unwrap();
    assert!((sol.applied + sol.reaction).length() < 1e-8);
    for &(i, n) in &s.slide {
        assert!(n.dot(sol.u[i as usize]).abs() < 1e-14)
    }
}

#[test]
fn rigid_modes_are_counted_per_body_even_when_the_load_is_zero() {
    let mesh = Mesh::from_grid(Grid { n: [3, 1, 1], origin: V3::ZERO, h: V3::ONE, solid: vec![true, false, true] }).unwrap();
    assert_eq!(mesh.parts, 2);
    let mut s = StructIn { e: 1e5, nu: 0.3, rho: 1e-9, ..Default::default() };
    for (i, p) in mesh.nodes.iter().enumerate() {
        if p.x == 0.0 {
            s.fixed.push((i as u32, [Some(0.0); 3]))
        }
    }
    let ctl = Ctl { cancel: &AtomicBool::new(false), progress: &AtomicU32::new(0) };
    assert!(fea::solve_struct(&mesh, &s, &ctl).err().unwrap().contains("6 freie"));
    let spec = fea::solve_modal(&mesh, &s, 2, &ctl).unwrap();
    assert_eq!(spec.rigid, 6);
    assert!(spec.modes.iter().all(|m| m.freq > 0.0 && m.resid < 1e-6));
}

#[test]
fn thermal_islands_and_conflicting_prescriptions_are_diagnosed() {
    let mesh = Mesh::from_grid(Grid { n: [3, 1, 1], origin: V3::ZERO, h: V3::ONE, solid: vec![true, false, true] }).unwrap();
    let mut s = ThermalIn { k: 0.05, fixed: vec![(0, 20.0)], ..Default::default() };
    let ctl = Ctl { cancel: &AtomicBool::new(false), progress: &AtomicU32::new(0) };
    assert!(fea::solve_thermal(&mesh, &s, &ctl, (0.0, 1.0)).is_err());
    s.fixed.push((mesh.elems[1][0], 35.0));
    let sol = fea::solve_thermal(&mesh, &s, &ctl, (0.0, 1.0)).unwrap();
    assert!(sol.t.iter().zip(&mesh.component).all(|(&t, &c)| t == [20.0, 35.0][c]));
    s.fixed.push((0, 42.0));
    assert!(fea::solve_thermal(&mesh, &s, &ctl, (0.0, 1.0)).err().unwrap().contains("Widersprüchliche"));
}
