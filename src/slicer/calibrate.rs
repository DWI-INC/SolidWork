//! Calibration prints: a tower in bands, each band printed with another nozzle temperature,
//! flow or retraction length. The G-code writer switches the value at every band.

use super::config::Settings;
use super::mesh::Mesh;
use glam::DVec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalibKind {
    Temperature,
    Flow,
    Retraction,
}

impl CalibKind {
    pub const ALL: [CalibKind; 3] = [CalibKind::Temperature, CalibKind::Flow, CalibKind::Retraction];
    pub fn name(&self) -> &'static str {
        match self {
            CalibKind::Temperature => "Temperaturturm",
            CalibKind::Flow => "Flussturm",
            CalibKind::Retraction => "Retraktionstest",
        }
    }
    pub fn what(&self) -> &'static str {
        match self {
            CalibKind::Temperature => "Düsentemperatur",
            CalibKind::Flow => "Flussfaktor",
            CalibKind::Retraction => "Retraktionslänge",
        }
    }
    pub fn unit(&self) -> &'static str {
        match self {
            CalibKind::Temperature => "°C",
            CalibKind::Flow => "",
            CalibKind::Retraction => "mm",
        }
    }
    pub fn look_for(&self) -> &'static str {
        match self {
            CalibKind::Temperature => "Das Band mit glatten Wänden, sauberer Brücke und ohne Fäden wählen – im Zweifel das kühlere.",
            CalibKind::Flow => "Das Band mit geschlossener, glatter Oberseite ohne Wulst an den Kanten wählen.",
            CalibKind::Retraction => "Das unterste Band ohne Fäden zwischen den Säulen wählen – kürzer ist besser.",
        }
    }
}

/// A calibration print: `bands` bands of `band_h` mm on a `base` mm plate, the first at
/// `start`, each next one `step` further.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub kind: CalibKind,
    pub start: f64,
    pub step: f64,
    pub bands: u32,
    pub band_h: f64,
    pub base: f64,
}

impl Calibration {
    /// Sensible ranges around the current settings.
    pub fn suggest(kind: CalibKind, s: &Settings) -> Calibration {
        let f = &s.filament;
        let (start, step, bands) = match kind {
            // hottest at the bottom: the tower cools on its way up
            CalibKind::Temperature => ((f.nozzle_temp / 5.0).round() * 5.0 + 15.0, -5.0, 7),
            CalibKind::Flow => (0.90, 0.025, 9),
            CalibKind::Retraction => {
                let bowden = s.printer.retract_length > 2.5;
                if bowden {
                    (1.0, 1.0, 7)
                } else {
                    (0.2, 0.2, 8)
                }
            }
        };
        Calibration { kind, start, step, bands, band_h: if kind == CalibKind::Retraction { 6.0 } else { 8.0 }, base: 1.0 }
    }

    pub fn value(&self, band: usize) -> f64 {
        self.start + self.step * band.min(self.bands.max(1) as usize - 1) as f64
    }

    /// The band printed at height `z` (top of the layer); None on the base plate.
    pub fn band_at(&self, z: f64) -> Option<usize> {
        (z > self.base + 1e-6).then(|| (((z - self.base - 1e-6) / self.band_h).floor().max(0.0) as usize).min(self.bands.max(1) as usize - 1))
    }

    pub fn height(&self) -> f64 {
        self.base + self.band_h * self.bands as f64
    }

    pub fn label(&self, band: usize) -> String {
        let v = self.value(band);
        match self.kind {
            CalibKind::Temperature => format!("{:.0} °C", v),
            CalibKind::Flow => format!("{:.3}", v).replace('.', ","),
            CalibKind::Retraction => format!("{:.1} mm", v).replace('.', ","),
        }
    }

    /// Writes the chosen band's value into the settings (the filament profile).
    pub fn apply(&self, band: usize, s: &mut Settings) {
        let v = self.value(band);
        match self.kind {
            CalibKind::Temperature => {
                s.filament.nozzle_temp = v;
                s.filament.nozzle_temp_first = v + 5.0;
            }
            CalibKind::Flow => s.filament.flow_ratio = (s.filament.flow_ratio * v * 1000.0).round() / 1000.0,
            CalibKind::Retraction => s.filament.retract_length = Some(v),
        }
    }

    /// The print: a base plate with the bands on it. Temperature and flow: one block per band
    /// with a groove between bands and a 45° overhang on one side; retraction: two pillars
    /// 30 mm apart, so every layer travels across the gap.
    pub fn mesh(&self) -> Mesh {
        let mut m = Mesh::default();
        let n = self.bands.max(1) as usize;
        match self.kind {
            CalibKind::Retraction => {
                add_box(&mut m, DVec3::new(0.0, 0.0, 0.0), DVec3::new(45.0, 12.0, self.base));
                for x in [3.0, 35.0] {
                    add_box(&mut m, DVec3::new(x, 3.0, self.base - 0.01), DVec3::new(x + 7.0, 9.0, self.height()));
                }
            }
            _ => {
                add_box(&mut m, DVec3::new(0.0, 0.0, 0.0), DVec3::new(34.0, 16.0, self.base));
                for b in 0..n {
                    let z0 = self.base + b as f64 * self.band_h;
                    let groove = 0.6_f64.min(self.band_h * 0.2);
                    // the block, set in a little at its bottom edge to mark the band
                    add_box(&mut m, DVec3::new(3.0, 3.0, z0 - 0.01), DVec3::new(31.0, 13.0, z0 + groove + 0.01));
                    add_box(&mut m, DVec3::new(2.0, 2.0, z0 + groove), DVec3::new(22.0, 14.0, z0 + self.band_h + 0.01));
                    // 45° overhang to the right
                    add_ramp(&mut m, 22.0, 2.0, 14.0, z0 + groove, z0 + self.band_h + 0.01);
                }
            }
        }
        m
    }
}

/// Axis-aligned box as 12 triangles, outward facing.
fn add_box(m: &mut Mesh, lo: DVec3, hi: DVec3) {
    let c = |i: u32| DVec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
    let base = m.v.len() as u32;
    m.v.extend((0..8).map(c));
    for q in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
        m.t.push([base + q[0], base + q[1], base + q[2]]);
        m.t.push([base + q[0], base + q[2], base + q[3]]);
    }
}

/// A wedge on the +X side of x0: zero wide at z0, (z1 − z0) wide at z1.
fn add_ramp(m: &mut Mesh, x0: f64, y0: f64, y1: f64, z0: f64, z1: f64) {
    let d = z1 - z0;
    let b = m.v.len() as u32;
    m.v.extend([
        DVec3::new(x0, y0, z0),
        DVec3::new(x0, y1, z0),
        DVec3::new(x0, y0, z1),
        DVec3::new(x0, y1, z1),
        DVec3::new(x0 + d, y0, z1),
        DVec3::new(x0 + d, y1, z1),
    ]);
    for t in [[0, 2, 1], [1, 2, 3], [2, 4, 3], [3, 4, 5], [0, 1, 5], [0, 5, 4], [0, 4, 2], [1, 3, 5]] {
        m.t.push([b + t[0], b + t[1], b + t[2]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_values_and_apply() {
        let s = Settings::default();
        let c = Calibration::suggest(CalibKind::Temperature, &s);
        assert_eq!(c.band_at(0.5), None);
        assert_eq!(c.band_at(c.base + 0.2), Some(0));
        assert_eq!(c.band_at(c.base + c.band_h + 0.2), Some(1));
        assert_eq!(c.band_at(1000.0), Some(c.bands as usize - 1));
        assert!(c.value(0) > c.value(1));
        let mut s2 = s.clone();
        c.apply(3, &mut s2);
        assert_eq!(s2.filament.nozzle_temp, c.value(3));
        let r = Calibration::suggest(CalibKind::Retraction, &s);
        r.apply(2, &mut s2);
        assert_eq!(s2.filament.retract_length, Some(r.value(2)));
    }

    #[test]
    fn meshes_are_as_tall_as_the_bands() {
        for k in CalibKind::ALL {
            let c = Calibration::suggest(k, &Settings::default());
            let (lo, hi) = c.mesh().bbox();
            assert!(lo.z.abs() < 1e-6 && (hi.z - c.height()).abs() < 0.02, "{:?} {:?}", k, hi);
        }
    }
}
