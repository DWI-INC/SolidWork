//! Flexible Modellierung: islands and cuts are recognised, and moving, offsetting, changing,
//! replacing, removing, mirroring and patterning faces gives exact, watertight solids.

use freo::kernel::math::*;
use freo::kernel::topology::Topology;
use freo::mcp::Session;
use freo::model::features::*;
use freo::model::flex::{self, Rule};
use freo::model::regen;
use serde_json::{json, Value};

fn call(s: &mut Session, tool: &str, args: Value) -> Value {
    s.call(tool, args.as_object().unwrap()).unwrap_or_else(|e| panic!("{}: {}", tool, e)).value
}

const PLATE: f64 = 100.0 * 60.0 * 10.0;
const BOSS: f64 = 20.0 * 20.0 * 15.0;
const POCKET: f64 = 20.0 * 20.0 * 5.0;
const HOLE_R: f64 = 5.0;

/// Plate 100 x 60 x 10 (z 0..10) with a pocket 20 x 20 x 5 at (25, -15), a through hole Ø10 at
/// (0, 15) and a boss 20 x 20 x 15 at (-25, -15).
fn part() -> Session {
    let mut s = Session::new();
    call(&mut s, "new_part", json!({}));
    call(&mut s, "add_extrude", json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": 100, "height": 60 }], "depth": 10 }));
    call(&mut s, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "rect", "width": 20, "height": 20, "cx": 25, "cy": -15 }], "depth": 5, "remove": true }));
    call(&mut s, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "circle", "radius": HOLE_R, "cx": 0, "cy": 15 }], "depth_type": "through_all", "depth": 10, "remove": true }));
    call(&mut s, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "rect", "width": 20, "height": 20, "cx": -25, "cy": -15 }], "depth": 15 }));
    s
}

fn hole_area(t: &Topology) -> f64 {
    // the tessellated hole: each wall facet contributes chord × apothem / 2 of its cross-section
    let f = face_near(t, V3::new(HOLE_R, 15.0, 5.0), None);
    let axis = V3::new(0.0, 15.0, 0.0);
    t.faces[f].polys.iter().map(|&pi| t.poly_area(pi) / 10.0 * (t.planes[pi].w - t.planes[pi].n.dot(axis)).abs() / 2.0).sum()
}

fn face_near(t: &Topology, p: V3, normal: Option<V3>) -> usize {
    (0..t.faces.len())
        .filter(|&f| normal.map(|n| t.faces[f].planar && t.faces[f].normal.dot(n) > 0.999).unwrap_or(true))
        .min_by(|&a, &b| t.distance_to_face(p, a).partial_cmp(&t.distance_to_face(p, b)).unwrap())
        .unwrap()
}

fn volume(r: &regen::RegenResult) -> f64 {
    freo::kernel::csg::signed_volume(&r.polys)
}

/// Adds a flexible-modelling feature on `faces` and regenerates; panics on a regeneration error.
fn flex_feature(s: &mut Session, mut d: FlexDef, faces: &[usize]) -> regen::RegenResult {
    d.faces = faces.iter().map(|&f| flex::face_ref(&s.result.topo, f)).collect();
    let id = s.data.next_id;
    s.data.features.push(Feature { id, name: format!("Flex {}", id), suppressed: false, hidden: false, kind: FeatureKind::Flex(d) });
    s.data.next_id += 1;
    let r = regen::run(&s.data);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(flex::open_edges(&r.polys), 0, "result must be watertight");
    r
}

fn try_flex(s: &mut Session, mut d: FlexDef, faces: &[usize]) -> Result<regen::RegenResult, String> {
    d.faces = faces.iter().map(|&f| flex::face_ref(&s.result.topo, f)).collect();
    let id = s.data.next_id;
    let mut data = s.data.clone();
    data.features.push(Feature { id, name: "x".into(), suppressed: false, hidden: false, kind: FeatureKind::Flex(d) });
    let r = regen::run(&data);
    match r.errors.get(&id) {
        Some(e) => Err(e.clone()),
        None => Ok(r),
    }
}

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{} != {} (±{})", a, b, tol);
}

fn boss_top(t: &Topology) -> usize {
    face_near(t, V3::new(-25.0, -15.0, 25.0), Some(V3::Z))
}
fn pocket_floor(t: &Topology) -> usize {
    face_near(t, V3::new(25.0, -15.0, 5.0), Some(V3::Z))
}
fn hole_wall(t: &Topology) -> usize {
    face_near(t, V3::new(HOLE_R, 15.0, 5.0), None)
}

#[test]
fn base_part_is_as_expected() {
    let s = part();
    assert!(s.result.errors.is_empty(), "{:?}", s.result.errors);
    let ha = hole_area(&s.result.topo);
    close(volume(&s.result), PLATE - POCKET - ha * 10.0 + BOSS, 1e-4);
    assert_eq!(flex::open_edges(&s.result.polys), 0);
}

#[test]
fn islands_and_cuts_are_recognised() {
    let s = part();
    let t = &s.result.topo;
    let boss = flex::shape_faces(t, &[boss_top(t)], false, false);
    assert_eq!(boss.len(), 5, "boss: top and four walls");
    assert!(boss.iter().all(|&f| t.faces[f].center.z > 10.0 - 1e-6));
    let pocket = flex::shape_faces(t, &[pocket_floor(t)], true, false);
    assert_eq!(pocket.len(), 5, "pocket: floor and four walls");
    assert!(pocket.iter().all(|&f| t.faces[f].center.z < 10.0 + 1e-6 && t.faces[f].center.x > 10.0));
    let hole = flex::shape_faces(t, &[hole_wall(t)], true, false);
    assert_eq!(hole, vec![hole_wall(t)], "a through hole is its wall");
    // classification used by Entfernen / Spiegeln
    let adj = flex::adjacency(t);
    assert!(!flex::is_cut(t, &adj, &boss));
    assert!(flex::is_cut(t, &adj, &pocket));
    assert!(flex::is_cut(t, &adj, &hole));
    // Geometrieregel
    let top = face_near(t, V3::new(40.0, 20.0, 10.0), Some(V3::Z));
    let cop = flex::rule_faces(t, top, Rule::Coplanar);
    assert_eq!(cop, vec![top], "plate top is one face");
    let par = flex::rule_faces(t, top, Rule::Parallel);
    assert_eq!(par.len(), 3, "plate top, pocket floor, boss top");
}

#[test]
fn offset_moves_only_the_chosen_faces() {
    let mut s = part();
    let v0 = volume(&s.result);
    let top = boss_top(&s.result.topo);
    let mut d = FlexDef::new(FlexOp::Offset);
    d.distance = Dim::v(5.0);
    let r = flex_feature(&mut s, d, &[top]);
    close(volume(&r), v0 + 20.0 * 20.0 * 5.0, 1e-4);
    close(r.topo.bbox.max.z, 30.0, 1e-6);
}

#[test]
fn move_island_keeps_volume() {
    let mut s = part();
    let v0 = volume(&s.result);
    let t = s.result.topo.clone();
    let boss = flex::shape_faces(&t, &[boss_top(&t)], false, false);
    let mut d = FlexDef::new(FlexOp::Move);
    d.dir = FlexDir::X;
    d.distance = Dim::v(-10.0);
    let r = flex_feature(&mut s, d, &boss);
    close(volume(&r), v0, 1e-4);
    let top = face_near(&r.topo, V3::new(-35.0, -15.0, 25.0), Some(V3::Z));
    close(r.topo.faces[top].center.x, -35.0, 1e-4);
    close(r.topo.faces[top].area, 400.0, 1e-4);
}

#[test]
fn move_with_rotation_turns_the_boss() {
    let mut s = part();
    let v0 = volume(&s.result);
    let t = s.result.topo.clone();
    let boss = flex::shape_faces(&t, &[boss_top(&t)], false, false);
    let mut d = FlexDef::new(FlexOp::Move);
    d.distance = Dim::v(0.0);
    d.rot_axis = Some(FlexDir::Z);
    d.angle = Dim::v(30.0);
    let r = flex_feature(&mut s, d, &boss);
    close(volume(&r), v0, 1e-4);
    // a side wall now faces 30° away from -Y
    let turned = r.topo.faces.iter().any(|f| f.planar && (f.normal.dot(V3::new(30f64.to_radians().sin(), -30f64.to_radians().cos(), 0.0)) > 0.9999));
    assert!(turned);
}

#[test]
fn modify_changes_hole_radius_and_plane_position() {
    let mut s = part();
    let v0 = volume(&s.result);
    let a0 = hole_area(&s.result.topo);
    let w = hole_wall(&s.result.topo);
    let mut d = FlexDef::new(FlexOp::Modify);
    d.distance = Dim::v(4.0);
    let r = flex_feature(&mut s, d, &[w]);
    // the tessellated hole scales with its radius
    close(volume(&r), v0 + a0 * (1.0 - 0.64) * 10.0, 1e-3);
    let (_, _, rad) = r.topo.surface_axis(face_near(&r.topo, V3::new(4.0, 15.0, 5.0), None)).unwrap();
    assert!((rad - 4.0).abs() < 0.05, "radius {}", rad);

    let mut s = part();
    let f = pocket_floor(&s.result.topo);
    let mut d = FlexDef::new(FlexOp::Modify);
    d.distance = Dim::v(2.0);
    let r = flex_feature(&mut s, d, &[f]);
    close(volume(&r), v0 - 20.0 * 20.0 * 3.0, 1e-4);
}

#[test]
fn replace_puts_face_on_plane() {
    let mut s = part();
    let v0 = volume(&s.result);
    call(&mut s, "add_datum_plane", json!({ "reference": "FRONT", "offset": 20 }));
    let dtm = s.data.features.last().unwrap().id;
    let top = boss_top(&s.result.topo);
    let mut d = FlexDef::new(FlexOp::Replace);
    d.target = Some(PlaneRef::Datum(dtm));
    let r = flex_feature(&mut s, d, &[top]);
    close(volume(&r), v0 - 20.0 * 20.0 * 5.0, 1e-4);
}

#[test]
fn remove_island_pocket_and_hole() {
    let s0 = part();
    let v0 = volume(&s0.result);
    let ha = hole_area(&s0.result.topo);

    let mut s = part();
    let t = s.result.topo.clone();
    let boss = flex::shape_faces(&t, &[boss_top(&t)], false, false);
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &boss);
    close(volume(&r), v0 - BOSS, 1e-4);
    close(r.topo.bbox.max.z, 10.0, 1e-6);

    let mut s = part();
    let t = s.result.topo.clone();
    let pocket = flex::shape_faces(&t, &[pocket_floor(&t)], true, false);
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &pocket);
    close(volume(&r), v0 + POCKET, 1e-4);

    let mut s = part();
    let t = s.result.topo.clone();
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &[hole_wall(&t)]);
    close(volume(&r), v0 + ha * 10.0, 1e-4);
}

#[test]
fn mirror_and_pattern_copy_islands_and_cuts() {
    let s0 = part();
    let v0 = volume(&s0.result);

    // boss mirrored across TOP (y = 0): a second boss at (-25, 15)
    let mut s = part();
    let t = s.result.topo.clone();
    let boss = flex::shape_faces(&t, &[boss_top(&t)], false, false);
    let mut d = FlexDef::new(FlexOp::Mirror);
    d.target = Some(PlaneRef::Datum(s.data.features.iter().find(|f| f.name == "OBEN" || f.name == "TOP").unwrap().id));
    let r = flex_feature(&mut s, d, &boss);
    close(volume(&r), v0 + BOSS, 1e-4);
    let copy = face_near(&r.topo, V3::new(-25.0, 15.0, 25.0), Some(V3::Z));
    close(r.topo.faces[copy].area, 400.0, 1e-4);

    // pocket mirrored: a second pocket at (25, 15)
    let mut s = part();
    let t = s.result.topo.clone();
    let pocket = flex::shape_faces(&t, &[pocket_floor(&t)], true, false);
    let mut d = FlexDef::new(FlexOp::Mirror);
    d.target = Some(PlaneRef::Datum(s.data.features.iter().find(|f| f.name == "OBEN" || f.name == "TOP").unwrap().id));
    let r = flex_feature(&mut s, d, &pocket);
    close(volume(&r), v0 - POCKET, 1e-4);

    // boss patterned along Y: 2 instances 30 apart; then recognised as a pattern
    let mut s = part();
    let t = s.result.topo.clone();
    let boss = flex::shape_faces(&t, &[boss_top(&t)], false, false);
    let mut d = FlexDef::new(FlexOp::Pattern);
    d.dir = FlexDir::Y;
    d.distance = Dim::v(30.0);
    d.count = Dim::v(2.0);
    let r = flex_feature(&mut s, d, &boss);
    close(volume(&r), v0 + BOSS, 1e-4);
    let t = &r.topo;
    let set = flex::shape_faces(t, &[boss_top(t)], false, false);
    let (moves, faces) = flex::find_pattern(t, &set);
    assert_eq!(moves.len(), 1, "{:?}", moves);
    close(moves[0].y, 30.0, 1e-4);
    assert_eq!(faces.len(), 10);
    let sym = flex::find_symmetry(t, &set, &[(V3::X, 0.0), (V3::Y, 0.0)]);
    assert_eq!(sym.map(|s| s.0), Some(1), "symmetric about y = 0");
}

#[test]
fn impossible_edits_are_refused() {
    let mut s = part();
    let top = boss_top(&s.result.topo);
    // pushing the boss top 20 mm down goes through the plate
    let mut d = FlexDef::new(FlexOp::Offset);
    d.distance = Dim::v(-20.0);
    let e = try_flex(&mut s, d, &[top]);
    assert!(e.is_err(), "offset through the part must fail");
    // a cylinder cannot be put onto a plane
    let mut d = FlexDef::new(FlexOp::Replace);
    d.target = Some(PlaneRef::Datum(s.data.features[0].id));
    let w = hole_wall(&s.result.topo);
    assert!(try_flex(&mut s, d, &[w]).is_err());
    // radius 0
    let mut d = FlexDef::new(FlexOp::Modify);
    d.distance = Dim::v(0.0);
    assert!(try_flex(&mut s, d, &[w]).is_err());
}

#[test]
fn flex_feature_survives_save_and_load() {
    let mut s = part();
    let top = boss_top(&s.result.topo);
    let mut d = FlexDef::new(FlexOp::Offset);
    d.distance = Dim::v(5.0);
    let r = flex_feature(&mut s, d, &[top]);
    let json = serde_json::to_string(&s.data).unwrap();
    let back: ModelData = serde_json::from_str(&json).unwrap();
    let r2 = regen::run(&back);
    assert!(r2.errors.is_empty());
    close(volume(&r2), volume(&r), 1e-6);
}

/// The boss with its top edges rounded (R2) and a fillet (R2) around its foot.
fn rounded_part() -> Session {
    let mut s = part();
    call(&mut s, "add_round", json!({ "edges": { "face_dir": "+Z" }, "radius": 2 }));
    s
}

#[test]
fn rounded_island_is_one_island_and_can_be_moved_and_removed() {
    let s0 = part();
    let plate_only = volume(&s0.result) - BOSS;
    let mut s = rounded_part();
    assert!(s.result.errors.is_empty(), "{:?}", s.result.errors);
    let v0 = volume(&s.result);
    assert!(v0 < volume(&s0.result));
    let t = s.result.topo.clone();
    let top = boss_top(&t);
    let boss = flex::shape_faces(&t, &[top], false, false);
    // top, rounds and walls, nothing of the plate
    assert!(boss.len() > 5, "rounds belong to the island: {}", boss.len());
    assert!(boss.iter().all(|&f| flex::face_centroid(&t, f).z > 10.0 - 1e-6), "{:?}", boss.iter().map(|&f| flex::face_centroid(&t, f)).collect::<Vec<_>>());
    let mut d = FlexDef::new(FlexOp::Move);
    d.dir = FlexDir::X;
    d.distance = Dim::v(-10.0);
    let r = flex_feature(&mut s, d, &boss);
    close(volume(&r), v0, 1e-3);

    let mut s = rounded_part();
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &boss);
    close(volume(&r), plate_only, 1e-3);
}

/// The demo bracket: a boss with a hole through boss and plate. The Insel of the boss top is
/// the boss (top and wall), not the whole part, and it moves without changing the volume.
#[test]
fn bracket_boss_with_through_hole() {
    let data = freo::app::demo::bracket();
    let r = regen::run(&data);
    let t = r.topo.clone();
    let top = (0..t.faces.len()).filter(|&f| t.faces[f].planar && t.faces[f].normal.y > 0.99).max_by(|&a, &b| t.faces[a].offset.partial_cmp(&t.faces[b].offset).unwrap()).unwrap();
    let boss = flex::shape_faces(&t, &[top], false, false);
    assert_eq!(boss.len(), 2, "top and outer wall");
    let v0 = volume(&r);
    for (faces, dist) in [(boss.clone(), 5.0), ((0..t.faces.len()).collect::<Vec<_>>(), 10.0)] {
        let mut d = FlexDef::new(FlexOp::Move);
        d.dir = FlexDir::X;
        d.distance = Dim::v(dist);
        d.faces = faces.iter().map(|&i| flex::face_ref(&t, i)).collect();
        let mut dd = data.clone();
        let id = dd.next_id;
        dd.features.push(Feature { id, name: "x".into(), suppressed: false, hidden: false, kind: FeatureKind::Flex(d) });
        let rr = regen::run(&dd);
        assert!(rr.errors.is_empty(), "{:?}", rr.errors);
        close(volume(&rr), v0, 1e-3);
    }
}
