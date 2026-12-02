//! Steady outdoor exposure in SI, transferred to the solid mesh in N, mm and W.
//! The axes are east (+X), up (+Y) and south (+Z). Weather is a saved observation.
use super::fea::{self, Ctl, StructIn, ThermalIn, ThermalOut};
use super::fluid::{self, FlowField};
use super::mesh::{basis, tris_of, FacePatch, Grid, Mesh, NONE};
use crate::kernel::math::V3;
use crate::kernel::topology::Topology;
use crate::model::sim::{Environment, Fluid};
use std::collections::VecDeque;

const KELVIN: f64 = 273.15;
const SIGMA: f64 = 5.670374419e-8;
const WATER_CP: f64 = 4182.0;

pub(super) struct Atmosphere {
    pub pressure: f64,
    pub gravity: f64,
    pub air: Fluid,
    pub sun: V3,
    pub film: f64,
}
impl Atmosphere {
    fn at(e: &Environment, length_m: f64) -> Result<Self, String> {
        let bounded = |x: f64, min: f64, max: f64, name: &str| -> Result<(), String> {
            if !(min..=max).contains(&x) {
                return Err(format!("Real World: {name} außerhalb des Modellbereichs ({min} bis {max})."));
            }
            Ok(())
        };
        bounded(e.latitude_deg, -90.0, 90.0, "Breitengrad")?;
        bounded(e.longitude_deg, -180.0, 180.0, "Längengrad")?;
        bounded(e.elevation_m, -500.0, 11000.0, "Höhe in m")?;
        bounded(e.air_c, -60.0, 60.0, "Lufttemperatur in °C")?;
        bounded(e.humidity_pct, 0.0, 100.0, "relative Feuchte in %")?;
        bounded(e.pressure_hpa, 100.0, 1200.0, "Luftdruck in hPa")?;
        bounded(e.reference_pressure_hpa, 0.0, 1200.0, "Bezugsdruck in hPa")?;
        bounded(e.still_air_h, 0.0, 1000.0, "Ruheluft-Wärmeübergang")?;
        bounded(e.emissivity, 0.0, 1.0, "Emissionsgrad")?;
        bounded(e.absorptivity, 0.0, 1.0, "Absorptionsgrad")?;
        bounded(e.solar_w_m2, 0.0, 1500.0, "direkte Normalstrahlung in W/m²")?;
        bounded(e.day_of_year as f64, 1.0, 365.0, "Tag im Jahr")?;
        bounded(e.utc_hour, 0.0, 24.0, "UTC-Stunde")?;
        bounded(e.radiant_c.unwrap_or(e.air_c), -100.0, 200.0, "Strahlungstemperatur in °C")?;
        bounded(e.rain_mm_h, 0.0, 1000.0, "Regen in mm/h")?;
        bounded(e.rain_c, 0.0, 60.0, "Regenwassertemperatur in °C")?;
        bounded(e.drop_speed_m_s, 0.1, 15.0, "Fallgeschwindigkeit in m/s")?;
        let wind = V3::from_array(e.wind_m_s);
        let t = e.air_c + KELVIN;
        if !wind.is_finite() || wind.length() >= 0.3 * (1.4 * 287.05 * t).sqrt() {
            return Err("Real World: Windgeschwindigkeit außerhalb des inkompressiblen Bereichs.".into());
        }
        let pressure = e.pressure_hpa * 100.0 * if e.sea_level_pressure { (1.0 - 0.0065 * e.elevation_m / 288.15).powf(9.80665 / (287.05 * 0.0065)) } else { 1.0 };
        // Buck (1996): relative humidity is specified with respect to liquid water.
        let vapor = e.humidity_pct * 0.01 * 611.21 * ((18.678 - e.air_c / 234.5) * e.air_c / (257.14 + e.air_c)).exp();
        if vapor >= pressure {
            return Err("Der Wasserdampf-Partialdruck muss unter dem örtlichen Luftdruck liegen.".into());
        }
        let rho = ((pressure - vapor) / 287.05 + vapor / 461.5) / t;
        let mu = 1.716e-5 * (t / 273.15).powf(1.5) * (273.15 + 110.4) / (t + 110.4);
        let air = Fluid { name: "Luft", rho, nu: mu / rho };
        let lat = e.latitude_deg.to_radians();
        let s2 = lat.sin().powi(2);
        let gravity = 9.7803253359 * (1.0 + 0.00193185265241 * s2) / (1.0 - 0.00669437999013 * s2).sqrt() - 3.086e-6 * e.elevation_m;
        // NOAA fractional-year solar declination and equation of time (365-day year).
        let y = std::f64::consts::TAU / 365.0 * (f64::from(e.day_of_year) - 1.0 + (e.utc_hour - 12.0) / 24.0);
        let equation = 229.18 * (0.000075 + 0.001868 * y.cos() - 0.032077 * y.sin() - 0.014615 * (2.0 * y).cos() - 0.040849 * (2.0 * y).sin());
        let decl =
            0.006918 - 0.399912 * y.cos() + 0.070257 * y.sin() - 0.006758 * (2.0 * y).cos() + 0.000907 * (2.0 * y).sin() - 0.002697 * (3.0 * y).cos() + 0.00148 * (3.0 * y).sin();
        let hour = (15.0 * (e.utc_hour - 12.0) + e.longitude_deg + equation / 4.0).to_radians();
        let sun = V3::new(-decl.cos() * hour.sin(), lat.sin() * decl.sin() + lat.cos() * decl.cos() * hour.cos(), lat.sin() * decl.cos() * hour.cos() - lat.cos() * decl.sin());
        // Plate-average forced convection. Use the extent along the wind for L.
        let re = wind.length() * length_m / air.nu;
        let pr = 0.71_f64;
        let nu = pr.cbrt() * if re <= 5e5 { 0.664 * re.sqrt() } else { 0.037 * re.powf(0.8) - 871.0 };
        let h_forced = (mu * 1006.0 / pr) * nu / length_m;
        let film = (e.still_air_h.powi(3) + h_forced.powi(3)).cbrt();
        Ok(Self { pressure, air, gravity, sun, film })
    }
}

// Only face-connected exterior air receives weather. This also preserves the
// displaced volume of sealed cavities when integrating the hydrostatic traction.
fn exterior_air(g: &Grid) -> Vec<bool> {
    let mut outside = vec![false; g.cells()];
    let mut queue = VecDeque::new();
    let n = g.n;
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                if i == 0 || i + 1 == n[0] || j == 0 || j + 1 == n[1] || k == 0 || k + 1 == n[2] {
                    let c = g.cell(i, j, k);
                    if !g.solid[c] {
                        outside[c] = true;
                        queue.push_back(c)
                    }
                }
            }
        }
    }
    let stride = [1, n[0], n[0] * n[1]];
    while let Some(c) = queue.pop_front() {
        let xyz = [c % n[0], c / n[0] % n[1], c / stride[2]];
        for a in 0..3 {
            let mut visit = |j: usize| {
                if !g.solid[j] && !outside[j] {
                    outside[j] = true;
                    queue.push_back(j)
                }
            };
            if xyz[a] > 0 {
                visit(c - stride[a])
            }
            if xyz[a] + 1 < n[a] {
                visit(c + stride[a])
            }
        }
    }
    outside
}

/// Voxel ray traversal for shelter and self-shadowing. Coordinates start in
/// grid units, slightly outside the emitting face to avoid self-intersection.
fn clear_ray(grid: &Grid, p: V3, direction: V3) -> bool {
    let d = direction / grid.h;
    let start = p + d / d.abs().max_element() * 1e-7;
    let mut cell = start.floor().as_i64vec3().to_array();
    let delta = V3::ONE / d.abs();
    let mut next = V3::splat(f64::INFINITY);
    for a in 0..3 {
        if d[a] != 0.0 {
            let edge = cell[a] as f64 + if d[a] > 0.0 { 1.0 } else { 0.0 };
            next[a] = (edge - start[a]) / d[a];
        }
    }
    while (0..3).all(|a| cell[a] >= 0 && cell[a] < grid.n[a] as i64) {
        if grid.solid[grid.cell(cell[0] as usize, cell[1] as usize, cell[2] as usize)] {
            return false;
        }
        let t = next.min_element();
        for a in 0..3 {
            if next[a] <= t + 1e-12 * t.abs() {
                cell[a] += if d[a] > 0.0 { 1 } else { -1 };
                next[a] += delta[a]
            }
        }
    }
    true
}

struct PointRule {
    uv: [f64; 2],
    n: [f64; 9],
    w: f64,
}
fn surface_rule() -> [PointRule; 9] {
    let r = (3.0_f64 / 5.0).sqrt() * 0.5;
    let points = [0.5 - r, 0.5, 0.5 + r];
    let weights = [5.0 / 18.0, 4.0 / 9.0, 5.0 / 18.0];
    std::array::from_fn(|q| {
        let (u, v) = (points[q % 3], points[q / 3]);
        let (bu, bv) = (basis(u), basis(v));
        PointRule { uv: [u, v], n: std::array::from_fn(|i| bu[i % 3] * bv[i / 3]), w: weights[q % 3] * weights[q / 3] }
    })
}
struct Exposure {
    nodes: [u32; 9],
    area: f64,
    rain_h: [f64; 9],
}
pub(super) struct ResultFields {
    pub heat: ThermalOut,
    pub flow: Option<FlowField>,
    pub pressure: Vec<f64>,
    pub speed: Vec<f64>,
    pub solar: Vec<f64>,
}

fn add_wind(mesh: &Mesh, dx: f64, links: Vec<fluid::WallLoad>, loads: &mut [V3], ctl: &Ctl) -> Result<(), String> {
    for (i, link) in links.into_iter().enumerate() {
        if i % 1024 == 0 {
            ctl.check()?
        }
        // The flow and solid voxels straddle the CAD surface at different
        // resolutions. Search along the bounce-back link when they disagree.
        let mut target = mesh.locate(link.point, link.outward);
        let step = (mesh.grid.h.min_element() * 0.5).min(dx * 0.5);
        for j in 1..=(2.0 * dx / step).ceil() as usize {
            if target.is_some() {
                break;
            }
            target = [-1.0, 1.0].into_iter().find_map(|sign| mesh.locate(link.point + sign * (j as f64 * step) * link.outward, link.outward));
        }
        let (e, l) = target.ok_or("Windlast ist am Strukturmodell nicht aufgelöst. Geometrie und Netzauflösung prüfen.")?;
        for (&node, w) in mesh.elems[e].iter().zip(Mesh::weights(l)) {
            loads[node as usize] += w * link.force
        }
    }
    Ok(())
}

pub(super) fn solve(
    mesh: &Mesh,
    topo: &Topology,
    env: &Environment,
    mut thermal: ThermalIn,
    structure: &mut StructIn,
    cells: usize,
    ctl: &Ctl,
    stage: impl Fn(&str),
    summary: &mut Vec<(String, String)>,
    warnings: &mut Vec<String>,
) -> Result<ResultFields, String> {
    let wind = V3::from_array(env.wind_m_s);
    let length = if wind == V3::ZERO { topo.bbox.size().max_element() } else { topo.bbox.size().dot(wind.normalize().abs()) } * 1e-3;
    let air = Atmosphere::at(env, length)?;
    let nn = mesh.nodes.len();
    let mut loads = vec![V3::ZERO; nn];
    let flow = if wind != V3::ZERO {
        stage("Windfeld und Oberflächenkräfte lösen");
        let mut setup = fluid::external(&tris_of(topo), &topo.bbox, wind, wind.length(), &air.air, cells)?;
        let (field, links) = fluid::external_loading(&mut setup, ctl)?;
        add_wind(mesh, setup.dx, links, &mut loads, ctl)?;
        summary.push(("Windkraft (X, Y, Z)".into(), format!("({:.6}, {:.6}, {:.6}) N", field.force.x, field.force.y, field.force.z)));
        summary.push(("Strömungsgitter".into(), format!("{} × {} × {} · {:.3} mm", field.n[0], field.n[1], field.n[2], field.dx)));
        if let Some(d) = field.mean_change {
            summary.push(("Änderung der Wind-Mittelwerte".into(), format!("{:.2} %", 100.0 * d)));
            if d > 0.02 {
                warnings.push("Das zeitlich gemittelte Windfeld verändert sich noch.".into())
            }
        }
        if setup.reynolds > 4000.0 {
            warnings.push("Windlasten hängen bei hoher Reynolds-Zahl besonders von der Gitterauflösung ab.".into())
        }
        if field.peak_mach > 0.25 {
            warnings.push("Hohe lokale Gitter-Machzahl im Windfeld.".into())
        }
        Some(field)
    } else {
        None
    };
    stage("Wetterlasten auf Außenflächen integrieren");
    structure.accel -= V3::Y * (air.gravity * 1000.0);
    let center = topo.bbox.center();
    let rain_v = V3::new(wind.x, -env.drop_speed_m_s, wind.z);
    let rule = surface_rule();
    let outside = exterior_air(&mesh.grid);
    let g = &mesh.grid;
    let n = g.n;
    let stride = [1, n[0], n[0] * n[1]];
    let mut exposed = Vec::new();
    let mut heat_load = vec![0.0; nn];
    let mut weights = vec![0.0; nn];
    let mut solar = vec![0.0; nn];
    let mut speed = vec![0.0; nn];
    let mut pressure = vec![0.0; nn];
    let (mut solar_total, mut rain_mass) = (0.0, 0.0);
    let mut pressure_force = V3::ZERO;
    let mut rain_force = V3::ZERO;
    let mut missed_air = 0usize;
    for (cell, &e) in mesh.cell_elem.iter().enumerate() {
        if cell % 1024 == 0 {
            ctl.check()?
        }
        if e == NONE {
            continue;
        }
        let xyz = [cell % n[0], cell / n[0] % n[1], cell / stride[2]];
        let base = V3::from_array(xyz.map(|x| x as f64));
        for axis in 0..3 {
            for side in 0..2 {
                let neighbor = if side == 0 {
                    if xyz[axis] > 0 {
                        Some(cell - stride[axis])
                    } else {
                        None
                    }
                } else if xyz[axis] + 1 < n[axis] {
                    Some(cell + stride[axis])
                } else {
                    None
                };
                if neighbor.is_some_and(|j| !outside[j]) {
                    continue;
                }
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut normal = V3::ZERO;
                normal[axis] = if side == 0 { -1.0 } else { 1.0 };
                let ids = [1, 3, 9];
                let nodes = std::array::from_fn(|i| mesh.elems[e as usize][2 * side * ids[axis] + (i % 3) * ids[u] + (i / 3) * ids[v]]);
                let mut patch = Exposure { nodes, area: g.h[u] * g.h[v] * 1e-6, rain_h: [0.0; 9] };
                let sun_cos = if air.sun.y > 0.0 { normal.dot(air.sun).max(0.0) } else { 0.0 };
                let rain_flux = env.rain_mm_h / 3600.0 * (-normal.dot(rain_v) / env.drop_speed_m_s).max(0.0);
                for (j, q) in rule.iter().enumerate() {
                    let mut l = base;
                    l[axis] += side as f64;
                    l[u] += q.uv[0];
                    l[v] += q.uv[1];
                    let pos = g.origin + l * g.h;
                    let da = q.w * patch.area;
                    let light = if env.solar_w_m2 * sun_cos > 0.0 && clear_ray(g, l, air.sun) { env.solar_w_m2 * env.absorptivity * sun_cos } else { 0.0 };
                    let water = if rain_flux > 0.0 && clear_ray(g, l, -rain_v) { rain_flux } else { 0.0 };
                    patch.rain_h[j] = water * WATER_CP;
                    let absolute = air.pressure - air.air.rho * air.gravity * (pos.y - center.y) * 1e-3;
                    let pressure_load = -normal * (absolute - env.reference_pressure_hpa * 100.0);
                    let traction = pressure_load + rain_v * water;
                    pressure_force += pressure_load * da;
                    rain_force += rain_v * (water * da);
                    let ambient = flow.as_ref().map_or(Some((0.0, 0.0)), |f| f.wall_sample(pos, normal));
                    if ambient.is_none() {
                        missed_air += 1
                    }
                    for (a, &i) in nodes.iter().enumerate() {
                        let i = i as usize;
                        let w = q.n[a] * da;
                        loads[i] += traction * w;
                        heat_load[i] += light * w;
                        // Positive weights for display averages across incident exterior faces.
                        let w = q.n[a].powi(2) * da;
                        solar[i] += light * w;
                        weights[i] += w;
                        if let Some((p, s)) = ambient {
                            pressure[i] += (absolute + p) * w;
                            speed[i] += s * w
                        } else {
                            pressure[i] = f64::NAN;
                            speed[i] = f64::NAN
                        }
                    }
                    solar_total += light * da;
                    rain_mass += water * da;
                }
                exposed.push(patch);
            }
        }
    }
    if missed_air > 0 {
        warnings.push("Das Windgitter löst einzelne wandnahe Anzeigewerte nicht auf. Diese Stellen sind im Luftfeld grau.".into())
    }
    for i in 0..nn {
        if weights[i] > 0.0 {
            solar[i] /= weights[i];
            speed[i] /= weights[i];
            pressure[i] /= weights[i]
        } else {
            solar[i] = f64::NAN;
            speed[i] = f64::NAN;
            pressure[i] = f64::NAN
        }
        if loads[i] != V3::ZERO {
            structure.forces.push((i as u32, loads[i]))
        }
        if heat_load[i] != 0.0 {
            thermal.heat.push((i as u32, heat_load[i]))
        }
    }
    let weight = mesh.elems.len() as f64 * mesh.elem_volume() * structure.rho * air.gravity * 1000.0;
    let total_force = flow.as_ref().map_or(V3::ZERO, |f| f.force) + pressure_force + rain_force - V3::Y * weight;
    let force_string = |v: V3| format!("({:.6}, {:.6}, {:.6}) N", v.x, v.y, v.z);
    summary.extend([
        ("Eigengewicht (−Y)".into(), format!("{weight:.6} N")),
        ("Luftauftrieb (+Y)".into(), format!("{:.6} N", pressure_force.y)),
        ("Regenkraft (X, Y, Z)".into(), force_string(rain_force)),
        ("Umweltlast gesamt (X, Y, Z)".into(), force_string(total_force)),
        ("Standort".into(), format!("{:.3}° N, {:.3}° O, {:.1} m", env.latitude_deg, env.longitude_deg, env.elevation_m)),
        ("Örtlicher Luftdruck / Bezugsdruck".into(), format!("{:.3} / {:.3} hPa", air.pressure / 100.0, env.reference_pressure_hpa)),
        ("Außenluft".into(), format!("{:.2} °C, {:.1} % r. F., {:.6} kg/m³", env.air_c, env.humidity_pct, air.air.rho)),
        ("Fallbeschleunigung (−Y)".into(), format!("{:.6} m/s²", air.gravity)),
        ("Wind (X, Y, Z)".into(), format!("({:.2}, {:.2}, {:.2}) m/s", wind.x, wind.y, wind.z)),
        ("Luft-Wärmeübergang (Schätzung)".into(), format!("{:.3} W/(m²·K)", air.film)),
        ("Absorbierte Sonnenleistung".into(), format!("{solar_total:.6} W")),
        ("Auftreffender Regen".into(), format!("{:.6} kg/h", rain_mass * 3600.0)),
    ]);
    stage("Stationäre Wärmebilanz lösen");
    let heat = heat_balance(mesh, thermal, &exposed, &rule, env, &air, ctl, summary)?;
    Ok(ResultFields { heat, flow, pressure, speed, solar })
}

/// Newton linearization at all surface Gauss points of emissivity*sigma*(Ts⁴-Tr⁴).
/// Each tangent uses the same surface interpolation and integration as the flux.
fn heat_balance(
    mesh: &Mesh,
    mut input: ThermalIn,
    faces: &[Exposure],
    rule: &[PointRule; 9],
    env: &Environment,
    air: &Atmosphere,
    ctl: &Ctl,
    summary: &mut Vec<(String, String)>,
) -> Result<ThermalOut, String> {
    let manual_films = input.conv.len();
    let manual_loads = input.heat.len();
    let tr = env.radiant_c.unwrap_or(env.air_c) + KELVIN;
    let eps = env.emissivity * SIGMA;
    let mut prev = vec![env.air_c; mesh.nodes.len()];
    for iteration in 0..32 {
        ctl.check()?;
        input.conv.truncate(manual_films);
        input.heat.truncate(manual_loads);
        let mut corrections = vec![0.0; prev.len()];
        for face in faces {
            let mut patch = FacePatch { nodes: face.nodes, mass: [[0.0; 9]; 9] };
            for (j, q) in rule.iter().enumerate() {
                let ts = KELVIN + face.nodes.iter().zip(q.n).map(|(&i, n)| prev[i as usize] * n).sum::<f64>();
                if !ts.is_finite() || ts <= 0.0 {
                    return Err("Oberflächentemperatur außerhalb des Strahlungsmodells.".into());
                }
                let rad = eps * (ts - tr) * (ts + tr) * (ts * ts + tr * tr);
                let slope = 4.0 * eps * ts.powi(3);
                let h = air.film + face.rain_h[j] + slope;
                let source = face.rain_h[j] * (env.rain_c - env.air_c) + slope * (ts - KELVIN - env.air_c) - rad;
                let da = q.w * face.area;
                for (a, &node) in face.nodes.iter().enumerate() {
                    let w = da * q.n[a];
                    corrections[node as usize] += source * w;
                    for b in 0..9 {
                        patch.mass[a][b] += w * h * q.n[b]
                    }
                }
            }
            // The integrated matrix already has units W/K.
            if patch.mass[4][4] > 0.0 {
                input.conv.push((patch, 1.0, env.air_c));
            }
        }
        input.heat.extend(corrections.iter().enumerate().filter(|(_, v)| **v != 0.0).map(|(i, &v)| (i as u32, v)));
        let mut heat = fea::solve_thermal(mesh, &input, ctl, (0.34, 0.55))?;
        let change = heat.t.iter().zip(&prev).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        if eps == 0.0 || change < 1e-5 {
            let (mut conv, mut rain, mut radiation) = (0.0, 0.0, 0.0);
            for face in faces {
                for (j, q) in rule.iter().enumerate() {
                    let t = face.nodes.iter().zip(q.n).map(|(&i, n)| heat.t[i as usize] * n).sum::<f64>();
                    let tk = t + KELVIN;
                    if !tk.is_finite() || tk <= 0.0 {
                        return Err("Berechnete Temperatur unter dem absoluten Nullpunkt.".into());
                    }
                    let da = face.area * q.w;
                    conv += da * air.film * (t - env.air_c);
                    rain += da * face.rain_h[j] * (t - env.rain_c);
                    radiation += da * eps * (tk - tr) * (tk + tr) * (tk * tk + tr * tr);
                }
            }
            let manual: f64 = input.conv[..manual_films]
                .iter()
                .map(|(p, h, t)| p.mass.iter().flat_map(|r| r.iter().enumerate()).map(|(b, v)| h * v * (heat.t[p.nodes[b] as usize] - t)).sum::<f64>())
                .sum();
            heat.heat_in = input.heat[..manual_loads].iter().map(|v| v.1).sum();
            heat.conv_out = conv + manual;
            summary.extend([
                ("Langwellige Wärmeabgabe".into(), format!("{radiation:.6} W")),
                ("Wärmeabgabe an Regen".into(), format!("{rain:.6} W")),
                ("Rest der Wärmebilanz".into(), format!("{:.3e} W", heat.heat_in + heat.thermostat - heat.conv_out - radiation - rain)),
                ("Thermische Linearisierungen".into(), format!("{}", iteration + 1)),
            ]);
            return Ok(heat);
        }
        prev = heat.t;
    }
    Err("Die nichtlineare Strahlungsbilanz konvergiert nicht.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_pressure_gravity_and_humid_air() {
        let mut env = Environment { air_c: 15.0, humidity_pct: 0.0, latitude_deg: 0.0, ..Default::default() };
        let sea = Atmosphere::at(&env, 0.1).unwrap();
        assert!((sea.air.rho - 1.225).abs() < 1e-4);
        assert!((sea.gravity - 9.780325).abs() < 1e-6);
        env.elevation_m = 2000.0;
        let hill = Atmosphere::at(&env, 0.1).unwrap();
        assert!((hill.pressure - 79495.0).abs() < 5.0);
        assert!(hill.gravity < sea.gravity);
        env.sea_level_pressure = false;
        env.pressure_hpa = 830.0;
        env.humidity_pct = 100.0;
        let humid = Atmosphere::at(&env, 0.1).unwrap();
        assert_eq!(humid.pressure, 83000.0);
        assert!(humid.air.rho < 83000.0 / (287.05 * 288.15));
        env.humidity_pct = -1.0;
        assert!(Atmosphere::at(&env, 0.1).is_err());
    }

    #[test]
    fn cavity_and_shelter_follow_the_solid_geometry() {
        let mut g = Grid { origin: V3::ZERO, h: V3::ONE, n: [3; 3], solid: vec![true; 27] };
        let cavity = g.cell(1, 1, 1);
        g.solid[cavity] = false;
        assert!(!exterior_air(&g)[cavity]);
        let passage = g.cell(0, 1, 1);
        g.solid[passage] = false;
        assert!(exterior_air(&g)[cavity]);
        let floor = V3::new(1.5, 1.0, 1.5);
        assert!(!clear_ray(&g, floor, V3::Y));
        let roof = g.cell(1, 2, 1);
        g.solid[roof] = false;
        assert!(clear_ray(&g, floor, V3::Y));
    }
}
