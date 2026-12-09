//! Case for a circuit board: a printable box with screw posts under the mounting holes,
//! openings in the walls for every connector that has a "Ports" shape, and a lid with a
//! locating lip. Built from ordinary features, so the parts stay editable.
//!
//! Board coordinates (x, y) become world X and Z; the case stands on its floor with Y up.

use super::Project;
use crate::kernel::math::V2;
use crate::kernel::topology::FaceRef;
use crate::model::features::*;
use crate::sketch::sketch::Sketch;
use glam::DVec3;

#[derive(Clone, Debug, PartialEq)]
pub struct CaseOptions {
    /// wall and floor thickness
    pub wall: f64,
    /// air between board edge and wall
    pub gap: f64,
    /// height of the screw posts (board underside above the floor)
    pub standoff: f64,
    /// room above the tallest part
    pub headroom: f64,
    /// screw hole in the posts (for self-tapping M2.5 screws: 2.2)
    pub screw: f64,
}

impl Default for CaseOptions {
    fn default() -> Self {
        CaseOptions { wall: 2.0, gap: 1.0, standoff: 5.0, headroom: 3.0, screw: 2.2 }
    }
}

/// What was made, for the message and the tests.
#[derive(Clone, Debug, PartialEq)]
pub struct CaseReport {
    pub outer: [f64; 3],
    pub posts: usize,
    /// connector reference and its opening
    pub openings: Vec<(String, String)>,
    /// connectors with a port shape that sit too far from any edge for an opening
    pub inside: Vec<String>,
}

struct Ids(u64);
impl Ids {
    fn next(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
}

fn feat(m: &mut ModelData, ids: &mut Ids, name: &str, kind: FeatureKind) -> u64 {
    let id = ids.next();
    m.features.push(Feature { id, name: name.into(), suppressed: false, hidden: false, kind });
    id
}

fn offset_plane(m: &mut ModelData, ids: &mut Ids, name: &str, base: u64, off: f64) -> u64 {
    let mut d = DatumPlaneDef::builtin(PlaneKind::Offset);
    d.reference = Some(PlaneRef::Datum(base));
    d.offset = Dim::v(off);
    feat(m, ids, name, FeatureKind::DatumPlane(d))
}

fn rect(s: &mut Sketch, lo: V2, hi: V2) {
    let p = [lo, V2::new(hi.x, lo.y), hi, V2::new(lo.x, hi.y)].map(|q| s.add_point(q));
    for k in 0..4 {
        s.add_line(p[k], p[(k + 1) % 4]);
    }
}

fn extrude(plane: PlaneRef, sketch: Sketch, depth: f64, remove: bool, symmetric: bool) -> FeatureKind {
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.sketch = sketch;
    e.remove = remove;
    let mut k = FeatureKind::Extrude(e);
    k.set_sketch_plane(plane);
    let FeatureKind::Extrude(mut e) = k else { unreachable!() };
    e.depth = Dim::v(depth);
    if symmetric {
        e.depth_type = DepthType::Symmetric;
    }
    FeatureKind::Extrude(e)
}

/// The board's extent in board coordinates.
fn board_box(pr: &Project) -> Option<(V2, V2)> {
    pr.board.size()
}

/// A port opening shape by name from the sketch palette.
fn port_shape(name: &str) -> Option<Sketch> {
    crate::sketch::palette::tabs().iter().flat_map(|t| t.items.iter()).find(|i| i.name == name).map(|i| i.sketch.clone())
}

fn moved(mut s: Sketch, by: V2, k: f64) -> Sketch {
    for p in &mut s.points {
        p.p = p.p * k + by;
    }
    for e in &mut s.entities {
        e.r *= k;
    }
    // construction and centre lines are no use in a cut
    s
}

/// Builds the case (base) and lid parts for the board of `pr`.
pub fn build(pr: &Project, name: &str, o: &CaseOptions) -> Result<(ModelData, ModelData, CaseReport), String> {
    let (lo, hi) = board_box(pr).ok_or("Die Leiterplatte hat noch keinen Umriss.")?;
    let b = &pr.board;
    let t = b.thickness.max(0.4);
    let w = o.wall;
    // tallest part on top (parts on the bottom hang into the posts' room)
    let top_h = b.footprints.iter().filter(|f| !f.bottom).map(|f| f.fp.height()).fold(0.0, f64::max).max(2.0);
    let inner_lo = lo - V2::splat(o.gap);
    let inner_hi = hi + V2::splat(o.gap);
    let board_bottom = w + o.standoff;
    let board_top = board_bottom + t;
    let height = board_top + top_h + o.headroom; // floor to rim
    let (olo, ohi) = (inner_lo - V2::splat(w), inner_hi + V2::splat(w));
    // board (x, y) → sketch on TOP: (x, -y)
    let sk = |q: V2| V2::new(q.x, -q.y);

    let mut base = ModelData::new_part(name);
    let mut ids = Ids(100);
    // the block, then hollowed out from the top
    let mut s = Sketch::default();
    rect(&mut s, sk(V2::new(olo.x, ohi.y)), sk(V2::new(ohi.x, olo.y)));
    feat(&mut base, &mut ids, "GEHÄUSE", extrude(PlaneRef::Datum(TOP_ID), s, height, false, false));
    let c = (olo + ohi) * 0.5;
    feat(&mut base, &mut ids, "SCHALE", FeatureKind::Shell(ShellDef { faces: vec![FaceRef { point: DVec3::new(c.x, height, c.y), normal: DVec3::Y }], thickness: Dim::v(w) }));

    // screw posts under the mounting holes: non-plated holes, or plated ones of 2.5 mm and up
    let mut holes: Vec<(V2, f64)> = vec![];
    for f in &b.footprints {
        for pad in &f.fp.pads {
            let mount = pad.npth || f.fp.id.to_lowercase().contains("mountinghole");
            if pad.drill >= 2.0 && mount {
                let at = f.xform(pad.pos);
                if !holes.iter().any(|(q, _)| (*q - at).length() < 0.5) {
                    holes.push((at, pad.drill));
                }
            }
        }
    }
    if !holes.is_empty() {
        let floor = offset_plane(&mut base, &mut ids, "BODEN", TOP_ID, w);
        let mut s = Sketch::default();
        for (at, d) in &holes {
            let r_out = (d * 0.5 + 1.6).max(2.8);
            let cpt = s.add_point(sk(*at));
            s.add_circle(cpt, r_out);
            let cpt = s.add_point(sk(*at));
            s.add_circle(cpt, o.screw * 0.5);
        }
        feat(&mut base, &mut ids, "SCHRAUBDOME", extrude(PlaneRef::Datum(floor), s, o.standoff, false, false));
    }

    // openings for the connectors, in the wall they are nearest to
    let mut openings = vec![];
    let mut inside = vec![];
    for f in &b.footprints {
        let Some(port) = &f.fp.port else { continue };
        let Some(shape) = port_shape(port) else { continue };
        let at = f.xform(V2::ZERO);
        // distance to each wall: -x, +x, -y, +y
        let d = [at.x - lo.x, hi.x - at.x, at.y - lo.y, hi.y - at.y];
        let (side, dist) = d.iter().copied().enumerate().min_by(|a, b| a.1.partial_cmp(&b.1).unwrap()).unwrap();
        // a connector must reach the edge (its courtyard within a few mm of it)
        let reach = f.courtyard().iter().map(|q| match side {
            0 => q.x - lo.x,
            1 => hi.x - q.x,
            2 => q.y - lo.y,
            _ => hi.y - q.y,
        }).fold(f64::INFINITY, f64::min);
        if reach > 4.0 && dist > 4.0 {
            inside.push(f.reference.clone());
            continue;
        }
        // the opening's centre: sitting on the board, a little proud of the connector shell
        let (mut slo, mut shi) = (V2::splat(f64::INFINITY), V2::splat(f64::NEG_INFINITY));
        for e in shape.entities.iter().filter(|e| !(e.centerline || e.construction)) {
            for q in shape.sample(e, 32) {
                slo = slo.min(q);
                shi = shi.max(q);
            }
        }
        let sh = (shi.y - slo.y).max(0.5);
        let yc = board_top + sh * 0.5 + 0.2;
        let k = 1.0 + 0.6 / (shi.x - slo.x).max(sh); // 0.3 mm play all round
        // planes through the middle of the wall; RIGHT's sketch x runs along −Z, FRONT's along X
        let (base_id, off, along) = match side {
            0 => (RIGHT_ID, olo.x + w * 0.5, -at.y),
            1 => (RIGHT_ID, ohi.x - w * 0.5, -at.y),
            2 => (FRONT_ID, olo.y + w * 0.5, at.x),
            _ => (FRONT_ID, ohi.y - w * 0.5, at.x),
        };
        let pl = offset_plane(&mut base, &mut ids, &format!("WAND_{}", f.reference), base_id, off);
        let mut s = moved(shape, V2::new(along, yc), k);
        s.entities.retain(|e| !(e.centerline || e.construction));
        feat(&mut base, &mut ids, &format!("ÖFFNUNG_{}", f.reference), extrude(PlaneRef::Datum(pl), s, w * 4.0, true, true));
        openings.push((f.reference.clone(), port.clone()));
    }

    // lid: a plate with a lip that drops inside the walls
    let mut lid = ModelData::new_part(&format!("{}_DECKEL", name));
    let mut ids = Ids(100);
    let mut s = Sketch::default();
    rect(&mut s, sk(V2::new(olo.x, ohi.y)), sk(V2::new(ohi.x, olo.y)));
    feat(&mut lid, &mut ids, "DECKEL", extrude(PlaneRef::Datum(TOP_ID), s, w, false, false));
    let top = offset_plane(&mut lid, &mut ids, "DECKEL_OBEN", TOP_ID, w);
    let play = 0.2;
    let mut s = Sketch::default();
    rect(&mut s, sk(V2::new(inner_lo.x + play, inner_hi.y - play)), sk(V2::new(inner_hi.x - play, inner_lo.y + play)));
    let FeatureKind::Extrude(mut e) = extrude(PlaneRef::Datum(top), s, 3.0, false, false) else { unreachable!() };
    e.thin = true;
    e.thickness = Dim::v(1.2);
    feat(&mut lid, &mut ids, "STEG", FeatureKind::Extrude(e));
    for m in [&mut base, &mut lid] {
        m.parameters.push(Parameter { name: "WAND".into(), expr: crate::model::features::Dim::v(w).0, note: "Wandstärke (mm)".into() });
    }

    let rep = CaseReport { outer: [ohi.x - olo.x, height, ohi.y - olo.y], posts: holes.len(), openings, inside };
    Ok((base, lid, rep))
}
