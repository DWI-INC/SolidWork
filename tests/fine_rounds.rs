//! Feine Rundungen: Rundungen über Kanten, die sich in einer Ecke unter einem Winkel treffen,
//! werden auf Gehrung geschnitten statt eckig zu enden (vorher blieben Keile und Kerben in den
//! Ecken stehen), und der Rundungsbogen hat 48 statt 16 Facetten (15 am Polygonkörper).
//! Referenz: das entfernte Volumen eines auf Gehrung gezogenen Profils ist Profilfläche ×
//! Länge der Schwerpunktbahn (Pappus für Prismen mit Gehrung, exakt); Profilfläche und
//! Schwerpunkt aus dem facettierten Bogen.

use freo::kernel::builders::ROUND_SEGMENTS_FINE;
use freo::kernel::csg::signed_volume;
use freo::model::features::*;
use freo::model::regen;
use freo::sketch::sketch::Sketch;
use glam::DVec2 as V2;

const R_HEX: f64 = 15.0;
const RAD: f64 = 2.0;
const PLATE: f64 = 60.0 * 60.0 * 10.0;

fn feat(id: u64, kind: FeatureKind) -> Feature {
    Feature { id, name: format!("F{id}"), suppressed: false, hidden: false, kind }
}

/// Plate 60 × 60 × 10 (z 0…10) with a hexagonal hole (circumradius 15) through it.
fn plate() -> ModelData {
    let mut s = Sketch::default();
    let mut lp = |pts: Vec<V2>| {
        let ids: Vec<i64> = pts.iter().map(|p| s.add_point(*p)).collect();
        for i in 0..ids.len() {
            s.add_line(ids[i], ids[(i + 1) % ids.len()]);
        }
    };
    lp(vec![V2::new(-30.0, -30.0), V2::new(30.0, -30.0), V2::new(30.0, 30.0), V2::new(-30.0, 30.0)]);
    lp((0..6).map(|k| {
        let a = (k as f64 * 60.0).to_radians();
        V2::new(R_HEX * a.cos(), R_HEX * a.sin())
    }).collect());
    let mut m = ModelData::new_part("H");
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(FRONT_ID));
    e.sketch = s;
    e.depth = Dim::v(10.0);
    m.features.push(feat(10, FeatureKind::Extrude(e)));
    m
}

/// The plate with the six top edges of the hole rounded.
fn rounded(fine: bool) -> (ModelData, regen::RegenResult) {
    rounded_ext(fine, false)
}

fn rounded_ext(fine: bool, extend: bool) -> (ModelData, regen::RegenResult) {
    let mut m = plate();
    let r = regen::run(&m);
    let t = &r.topo;
    let edges: Vec<_> = (0..t.chains.len())
        .filter(|&i| {
            let c = &t.chains[i];
            c.points.iter().all(|p| (p.z - 10.0).abs() < 1e-9 && V2::new(p.x, p.y).length() < R_HEX + 1e-6)
        })
        .map(|i| t.edge_ref(i))
        .collect();
    assert_eq!(edges.len(), 6, "the hole's top outline has six edges");
    let FeatureKind::Round(mut rd) = FeatureKind::new_round() else { unreachable!() };
    rd.sets[0].edges = edges;
    rd.sets[0].radius = Dim::v(RAD);
    rd.fine = fine;
    rd.sets[0].extend_surfaces = extend;
    m.features.push(feat(11, FeatureKind::Round(rd)));
    let r = regen::run(&m);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    (m, r)
}

/// Area and centroid distance (into the top face) of the material a faceted round removes:
/// the corner square minus the faceted quarter circle.
fn profile(segments: usize) -> (f64, f64) {
    let mut pts = vec![(0.0, 0.0), (RAD, 0.0)];
    for k in 1..segments {
        let a = std::f64::consts::FRAC_PI_2 * k as f64 / segments as f64;
        // centre (r, −r); from (r, 0) to (0, −r)
        pts.push((RAD - RAD * a.sin(), -RAD + RAD * a.cos()));
    }
    pts.push((0.0, -RAD));
    let (mut a2, mut cu) = (0.0, 0.0);
    for i in 0..pts.len() {
        let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
        let cr = p.0 * q.1 - q.0 * p.1;
        a2 += cr;
        cu += (p.0 + q.0) * cr;
    }
    let area = a2 / 2.0;
    (area.abs(), cu / (6.0 * area))
}

fn removed(r: &regen::RegenResult) -> f64 {
    let hole = 6.0 * 0.5 * R_HEX * R_HEX * (60f64).to_radians().sin() * 10.0;
    PLATE - hole - signed_volume(&r.polys)
}

#[test]
fn mitred_rounds_remove_the_exact_volume() {
    let (_, r) = rounded(true);
    let (area, delta) = profile(ROUND_SEGMENTS_FINE);
    // the centroid path: the hexagon offset outwards by delta (apothem a + delta)
    let apothem = R_HEX * (30f64).to_radians().cos();
    let path = 12.0 * (apothem + delta) * (30f64).to_radians().tan();
    let exact = area * path;
    let got = removed(&r);
    assert!((got - exact).abs() < 1e-7 * PLATE, "removed {got}, mitred profile {exact}");
}

#[test]
fn rounds_on_the_exact_solid_are_mitred_without_the_option() {
    // the exact corner needs no option; its arcs have 16 facets to a right angle
    let (_, r) = rounded(false);
    assert!(r.exact_booleans.contains(&11), "{:?}", r.exact_booleans);
    let (area, delta) = profile(16);
    let apothem = R_HEX * (30f64).to_radians().cos();
    let exact = area * 12.0 * (apothem + delta) * (30f64).to_radians().tan();
    let got = removed(&r);
    assert!((got - exact).abs() < 1e-7 * PLATE, "standard rounds remove {got}, mitred {exact}");
}

#[test]
fn fine_rounds_are_smoother_and_saved() {
    let (m, r) = rounded(true);
    let (_, rs) = rounded(false);
    // more facets on the round faces: count the distinct facet planes of the round
    let facets = |r: &regen::RegenResult| {
        let mut ns: Vec<[i64; 3]> = r
            .polys
            .iter()
            .filter(|p| r.tag_owner.get(&p.tag) == Some(&11))
            .map(|p| { let n = p.plane.n; [(n.x * 1e4).round() as i64, (n.y * 1e4).round() as i64, (n.z * 1e4).round() as i64] })
            .collect();
        ns.sort();
        ns.dedup();
        ns.len()
    };
    assert!(facets(&r) > 2 * facets(&rs), "{} vs {}", facets(&r), facets(&rs));
    // the option is saved; files without it read as off
    let FeatureKind::Round(rd) = &m.features[m.features.len() - 1].kind else { unreachable!() };
    let json = serde_json::to_string(rd).unwrap();
    assert!(json.contains("\"fine\":true"));
    let back: RoundDef = serde_json::from_str(&json).unwrap();
    assert!(back.fine);
    let mut off = rd.clone();
    off.fine = false;
    let json = serde_json::to_string(&off).unwrap();
    assert!(!json.contains("fine"));
    assert!(!serde_json::from_str::<RoundDef>(&json).unwrap().fine);
}

#[test]
fn mcp_fine_round() {
    let mut s = freo::mcp::Session::new();
    let mut call = |n: &str, a: serde_json::Value| s.call(n, a.as_object().unwrap()).map(|o| o.value).map_err(|e| format!("{n}: {e}"));
    call("new_part", serde_json::json!({ "name": "B" })).unwrap();
    call("add_extrude", serde_json::json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": 20, "height": 20 }], "depth": 10 })).unwrap();
    let out = call("add_round", serde_json::json!({ "edges": { "face_dir": "+Z" }, "radius": 2, "fine": true })).unwrap();
    let id = out["id"].clone();
    let def = call("get_feature", serde_json::json!({ "feature": id })).unwrap();
    assert!(def.to_string().contains("\"fine\":true"), "{def}");
}

#[test]
fn mitred_rounds_leave_a_closed_solid() {
    let (_, base) = rounded(false);
    let (_, r) = rounded(true);
    let open = freo::model::flex::open_edges(&r.polys);
    assert!(open <= freo::model::flex::open_edges(&base.polys), "open edges {open}");
    assert_eq!(open, 0);
}

#[test]
fn mitred_rounds_with_extended_surfaces() {
    // Flächen verlängern: the tools run on past the corners, the mitre still cuts them, so the
    // removed volume is the same exact mitred profile
    let (_, r) = rounded_ext(true, true);
    let (area, delta) = profile(ROUND_SEGMENTS_FINE);
    let apothem = R_HEX * (30f64).to_radians().cos();
    let exact = area * 12.0 * (apothem + delta) * (30f64).to_radians().tan();
    let got = removed(&r);
    assert!((got - exact).abs() < 1e-7 * PLATE, "removed {got}, mitred profile {exact}");
    assert_eq!(freo::model::flex::open_edges(&r.polys), 0);
}
