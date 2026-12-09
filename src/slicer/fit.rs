//! Finding an orientation in which a part fits a build volume (3D printer) or a machine's
//! travels (CNC): the 24 right-angle orientations, each turned about Z in 5° steps.

use glam::{DMat3, DVec3};

/// What makes the part fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// it already fits as it is
    Already,
    /// it fits after `rot` (replaces the orientation) and a turn of `turn` degrees about Z
    Rotate { rot: DMat3, turn: f64 },
    /// it fits nowhere at full size: rotated like this, scaled down to `scale`
    Scale { rot: DMat3, turn: f64, scale: f64 },
    /// it fits nowhere (and scaling is not allowed)
    None,
}

/// The build volume: X × Y (a round bed: X = diameter, `round`) and the height Z.
#[derive(Clone, Copy, Debug)]
pub struct Volume {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub round: bool,
}

impl Volume {
    fn fits(&self, s: DVec3) -> bool {
        let e = 1e-6;
        if s.z > self.z + e {
            return false;
        }
        if self.round {
            // the footprint's bounding box inside the circle
            (s.x * s.x + s.y * s.y).sqrt() <= self.x + e
        } else {
            s.x <= self.x + e && s.y <= self.y + e
        }
    }
    /// Largest uniform scale at which size `s` fits.
    fn scale_for(&self, s: DVec3) -> f64 {
        let z = self.z / s.z.max(1e-9);
        let xy = if self.round { self.x / (s.x * s.x + s.y * s.y).sqrt().max(1e-9) } else { (self.x / s.x.max(1e-9)).min(self.y / s.y.max(1e-9)) };
        z.min(xy)
    }
}

/// The 24 rotations that map the axes onto axes.
pub fn orthogonal_rotations() -> Vec<DMat3> {
    let axes = [DVec3::X, DVec3::Y, DVec3::Z, -DVec3::X, -DVec3::Y, -DVec3::Z];
    let mut out = vec![];
    for a in axes {
        for b in axes {
            if a.dot(b).abs() > 0.5 {
                continue;
            }
            let c = a.cross(b);
            out.push(DMat3::from_cols(a, b, c));
        }
    }
    out
}

fn size(v: &[DVec3], m: DMat3) -> DVec3 {
    let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for p in v {
        let q = m * *p;
        lo = lo.min(q);
        hi = hi.max(q);
    }
    hi - lo
}

/// Points of the part that decide its bounding boxes: the corners of the convex outline are
/// enough, but a cheap thinning (unique points on a 0.05 mm grid) keeps it simple and exact.
fn points(v: &[DVec3]) -> Vec<DVec3> {
    let mut seen = std::collections::HashSet::new();
    v.iter().filter(|p| seen.insert(((p.x * 20.0).round() as i64, (p.y * 20.0).round() as i64, (p.z * 20.0).round() as i64))).copied().collect()
}

/// How to orient the part (`v`: its points, `cur`: its current orientation, Z up) so that it
/// fits `vol`. Keeps the side that is down now when it can (only a turn about Z), else the
/// lowest orientation. With `allow_scale`, a part that fits nowhere is scaled down instead.
pub fn find(v: &[DVec3], cur: DMat3, cur_turn: f64, vol: Volume, allow_scale: bool) -> Fit {
    if v.is_empty() {
        return Fit::Already;
    }
    let pts = points(v);
    if vol.fits(size(&pts, DMat3::from_rotation_z(cur_turn.to_radians()) * cur)) {
        return Fit::Already;
    }
    let turns: Vec<f64> = (0..36).map(|k| k as f64 * 5.0).collect();
    // 1. the same side down, turned
    let mut best: Option<(f64, f64)> = None;
    for &t in &turns {
        let s = size(&pts, DMat3::from_rotation_z(t.to_radians()) * cur);
        if vol.fits(s) {
            // the smallest turn from where it is now
            let d = (t - cur_turn).rem_euclid(180.0).min((cur_turn - t).rem_euclid(180.0));
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, t));
            }
        }
    }
    if let Some((_, t)) = best {
        return Fit::Rotate { rot: cur, turn: t };
    }
    // 2. any side down: the lowest one that fits
    let mut best: Option<(f64, DMat3, f64)> = None;
    let mut scale_best: Option<(f64, DMat3, f64)> = None;
    for o in orthogonal_rotations() {
        let base = o * cur;
        for &t in &turns {
            let s = size(&pts, DMat3::from_rotation_z(t.to_radians()) * base);
            if vol.fits(s) {
                if best.as_ref().is_none_or(|(h, _, _)| s.z < *h - 1e-6) {
                    best = Some((s.z, base, t));
                }
            } else if allow_scale {
                let k = vol.scale_for(s);
                if scale_best.as_ref().is_none_or(|(bk, _, _)| k > *bk + 1e-9) {
                    scale_best = Some((k, base, t));
                }
            }
        }
    }
    if let Some((_, rot, turn)) = best {
        return Fit::Rotate { rot, turn };
    }
    match scale_best {
        // a hair under the limit, rounded down to whole per mille
        Some((k, rot, turn)) => Fit::Scale { rot, turn, scale: ((k * 0.999) * 1000.0).floor() / 1000.0 },
        None => Fit::None,
    }
}

/// Lays footprints of `sizes` (x, y) out on a bed of `bed_x` × `bed_y` in rows, biggest first,
/// `gap` apart, the whole block centred. Returns each footprint's centre, or None when they do
/// not all fit.
pub fn arrange(sizes: &[(f64, f64)], bed_x: f64, bed_y: f64, gap: f64) -> Option<Vec<[f64; 2]>> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|a, b| (sizes[*b].1, sizes[*b].0).partial_cmp(&(sizes[*a].1, sizes[*a].0)).unwrap());
    // shelves: (y of the shelf, its height, x where the next part goes)
    let mut at = vec![[0.0; 2]; sizes.len()];
    let (mut y, mut row_h, mut x, mut width) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    for &i in &order {
        let (w, h) = sizes[i];
        if w > bed_x + 1e-9 || h > bed_y + 1e-9 {
            return None;
        }
        if x > 0.0 && x + w > bed_x + 1e-9 {
            y += row_h + gap;
            x = 0.0;
            row_h = 0.0;
        }
        at[i] = [x + w / 2.0, y + h / 2.0];
        x += w + gap;
        width = width.max(x - gap);
        row_h = row_h.max(h);
    }
    let height = y + row_h;
    if height > bed_y + 1e-9 {
        return None;
    }
    let (dx, dy) = ((bed_x - width) / 2.0, (bed_y - height) / 2.0);
    Some(at.into_iter().map(|[a, b]| [a + dx, b + dy]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxy(x: f64, y: f64, z: f64) -> Vec<DVec3> {
        let mut v = vec![];
        for i in 0..8 {
            v.push(DVec3::new(if i & 1 == 0 { 0.0 } else { x }, if i & 2 == 0 { 0.0 } else { y }, if i & 4 == 0 { 0.0 } else { z }));
        }
        v
    }

    const BED: Volume = Volume { x: 200.0, y: 200.0, z: 200.0, round: false };

    #[test]
    fn arranging_keeps_parts_apart_and_on_the_bed() {
        let sizes = [(80.0, 60.0), (50.0, 50.0), (100.0, 30.0), (40.0, 40.0)];
        let c = arrange(&sizes, 200.0, 200.0, 5.0).unwrap();
        for i in 0..4 {
            let (w, h) = sizes[i];
            assert!(c[i][0] - w / 2.0 >= -1e-9 && c[i][0] + w / 2.0 <= 200.0 + 1e-9);
            assert!(c[i][1] - h / 2.0 >= -1e-9 && c[i][1] + h / 2.0 <= 200.0 + 1e-9);
            for j in 0..i {
                let (w2, h2) = sizes[j];
                let apart = (c[i][0] - c[j][0]).abs() >= (w + w2) / 2.0 + 5.0 - 1e-9 || (c[i][1] - c[j][1]).abs() >= (h + h2) / 2.0 + 5.0 - 1e-9;
                assert!(apart, "{} {}", i, j);
            }
        }
        assert!(arrange(&[(150.0, 150.0), (150.0, 150.0)], 200.0, 200.0, 5.0).is_none());
    }

    #[test]
    fn already_fits() {
        assert_eq!(find(&boxy(50.0, 50.0, 50.0), DMat3::IDENTITY, 0.0, BED, true), Fit::Already);
    }

    #[test]
    fn long_bar_is_turned_diagonally() {
        // 250 mm long: fits only along the diagonal (283 mm), on the same side
        let Fit::Rotate { rot, turn } = find(&boxy(250.0, 10.0, 10.0), DMat3::IDENTITY, 0.0, BED, true) else { panic!() };
        assert_eq!(rot, DMat3::IDENTITY);
        assert!(turn > 20.0 && turn < 70.0, "{}", turn);
    }

    #[test]
    fn tall_part_is_laid_down() {
        let Fit::Rotate { rot, turn } = find(&boxy(20.0, 20.0, 260.0), DMat3::IDENTITY, 0.0, BED, true) else { panic!() };
        let s = size(&boxy(20.0, 20.0, 260.0), DMat3::from_rotation_z(turn.to_radians()) * rot);
        assert!(s.z <= 20.0 + 1e-6, "{:?}", s);
    }

    #[test]
    fn huge_part_is_scaled() {
        let Fit::Scale { scale, .. } = find(&boxy(400.0, 400.0, 400.0), DMat3::IDENTITY, 0.0, BED, true) else { panic!() };
        assert!(scale > 0.45 && scale < 0.5, "{}", scale);
        assert_eq!(find(&boxy(400.0, 400.0, 400.0), DMat3::IDENTITY, 0.0, BED, false), Fit::None);
    }
}
