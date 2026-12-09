//! Flexible Modellierung on plain boxes and on imported STEP geometry: moving a face, removing
//! a round (and a whole round chain), removing a hole and changing its radius on an import
//! feature. Every result must stay a closed, watertight solid.

use freo::kernel::math::*;
use freo::kernel::topology::Topology;
use freo::mcp::Session;
use freo::model::features::*;
use freo::model::flex;
use freo::model::regen;
use serde_json::{json, Value};
use std::f64::consts::PI;

fn call(s: &mut Session, tool: &str, args: Value) -> Value {
    s.call(tool, args.as_object().unwrap()).unwrap_or_else(|e| panic!("{}: {}", tool, e)).value
}

fn volume(r: &regen::RegenResult) -> f64 {
    freo::kernel::csg::signed_volume(&r.polys)
}

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{} != {} (±{})", a, b, tol);
}

fn watertight(r: &regen::RegenResult) {
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert!(!r.polys.is_empty(), "no solid");
    assert_eq!(flex::open_edges(&r.polys), 0, "result must be watertight");
}

fn face_near(t: &Topology, p: V3, normal: Option<V3>) -> usize {
    (0..t.faces.len())
        .filter(|&f| normal.map(|n| t.faces[f].planar && t.faces[f].normal.dot(n) > 0.999).unwrap_or(true))
        .min_by(|&a, &b| t.distance_to_face(p, a).partial_cmp(&t.distance_to_face(p, b)).unwrap())
        .unwrap()
}

/// Adds a flexible-modelling feature on `faces` of the current result and regenerates.
fn flex_feature(s: &mut Session, mut d: FlexDef, faces: &[usize]) -> regen::RegenResult {
    d.faces = faces.iter().map(|&f| flex::face_ref(&s.result.topo, f)).collect();
    let id = s.data.next_id;
    s.data.features.push(Feature { id, name: format!("Flex {}", id), suppressed: false, hidden: false, kind: FeatureKind::Flex(d) });
    s.data.next_id += 1;
    let r = regen::run(&s.data);
    watertight(&r);
    s.result = r.clone();
    r
}

/// Box 100 x 60 x 10 (z 0..10), centred on the origin in x and y.
fn boxed() -> Session {
    let mut s = Session::new();
    call(&mut s, "new_part", json!({}));
    call(&mut s, "add_extrude", json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": 100, "height": 60 }], "depth": 10 }));
    watertight(&s.result);
    s
}

#[test]
fn moving_a_box_face_changes_the_volume() {
    let mut s = boxed();
    close(volume(&s.result), 60_000.0, 1e-6);
    // top face up by 5 along its normal: 100 x 60 x 15
    let top = face_near(&s.result.topo, V3::new(0.0, 0.0, 10.0), Some(V3::Z));
    let mut d = FlexDef::new(FlexOp::Move);
    d.distance = Dim::v(5.0);
    let r = flex_feature(&mut s, d, &[top]);
    close(volume(&r), 90_000.0, 1e-6);
    close(r.topo.bbox.max.z, 15.0, 1e-9);
    assert_eq!(r.topo.faces.len(), 6, "still a box");

    // the +X side face 20 mm inwards along the X axis: 80 x 60 x 15
    let side = face_near(&r.topo, V3::new(50.0, 0.0, 5.0), Some(V3::X));
    let mut d = FlexDef::new(FlexOp::Move);
    d.dir = FlexDir::X;
    d.distance = Dim::v(-20.0);
    let r = flex_feature(&mut s, d, &[side]);
    close(volume(&r), 80.0 * 60.0 * 15.0, 1e-6);
    close(r.topo.bbox.max.x, 30.0, 1e-9);

    // the move regenerates: a different distance in the tree gives a different box
    if let Some(Feature { kind: FeatureKind::Flex(d), .. }) = s.data.features.last_mut() {
        d.distance = Dim::v(10.0);
    }
    let r = regen::run(&s.data);
    watertight(&r);
    close(volume(&r), 110.0 * 60.0 * 15.0, 1e-6);
}

#[test]
fn offsetting_box_faces() {
    let mut s = boxed();
    let t = s.result.topo.clone();
    let faces = [face_near(&t, V3::new(50.0, 0.0, 5.0), Some(V3::X)), face_near(&t, V3::new(-50.0, 0.0, 5.0), Some(-V3::X))];
    let mut d = FlexDef::new(FlexOp::Offset);
    d.distance = Dim::v(2.5);
    let r = flex_feature(&mut s, d, &faces);
    close(volume(&r), 105.0 * 60.0 * 10.0, 1e-6);
}

/// Box 40 x 30 x 20 with the two top edges along X rounded R5.
fn rounded_box() -> Session {
    let mut s = Session::new();
    call(&mut s, "new_part", json!({}));
    call(&mut s, "add_extrude", json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": 40, "height": 30 }], "depth": 20 }));
    call(&mut s, "add_round", json!({ "edges": { "direction": "X", "face_dir": "+Z" }, "radius": 5 }));
    watertight(&s.result);
    s
}

fn round_faces(t: &Topology) -> Vec<usize> {
    (0..t.faces.len()).filter(|&f| !t.faces[f].planar).collect()
}

#[test]
fn removing_a_round_restores_the_sharp_edge() {
    let box_v = 40.0 * 30.0 * 20.0;
    // area between a corner and a quarter circle of radius 5, times the edge length
    let corner = (25.0 - PI * 25.0 / 4.0) * 40.0;
    let mut s = rounded_box();
    let v0 = volume(&s.result);
    close(v0, box_v - 2.0 * corner, 10.0);
    let t = s.result.topo.clone();
    let rounds = round_faces(&t);
    assert_eq!(rounds.len(), 2, "two rounds");
    let one = face_near(&t, V3::new(0.0, 15.0, 20.0), None);
    assert!(rounds.contains(&one));

    // one round: that edge is sharp again, the other round stays
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &[one]);
    close(volume(&r), v0 + corner, 10.0);
    assert_eq!(round_faces(&r.topo).len(), 1);
    close(r.topo.bbox.max.z, 20.0, 1e-6);
    close(r.topo.bbox.max.y, 15.0, 1e-6);

    // the other one: a plain box again
    let other = round_faces(&r.topo)[0];
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &[other]);
    close(volume(&r), box_v, 1e-3);
    assert_eq!(r.topo.faces.len(), 6);
}

#[test]
fn round_chain_is_selected_and_removed_in_one_go() {
    let mut s = Session::new();
    call(&mut s, "new_part", json!({}));
    call(&mut s, "add_extrude", json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": 40, "height": 30 }], "depth": 20 }));
    let box_v = volume(&s.result);
    // all four top edges: a closed chain of rounds
    call(&mut s, "add_round", json!({ "edges": { "face_dir": "+Z" }, "radius": 4 }));
    watertight(&s.result);
    let t = s.result.topo.clone();
    let seed = face_near(&t, V3::new(0.0, 15.0, 20.0), None);
    assert!(!t.faces[seed].planar);
    let chain = flex::round_chain(&t, &[seed]);
    assert_eq!(chain, round_faces(&t), "the chain is every round of the loop");
    // a planar seed is no round chain
    assert!(flex::round_chain(&t, &[face_near(&t, V3::new(0.0, 0.0, 20.0), Some(V3::Z))]).is_empty());
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &chain);
    close(volume(&r), box_v, 1.0);
    close(r.topo.bbox.max.z, 20.0, 1e-6);
}

/// A plate 80 x 50 x 10 with a through hole Ø12 at (20, 0), written to STEP and imported into a
/// new part: the import feature has no history, only faces.
fn imported_plate(name: &str) -> (Session, f64) {
    let mut src = Session::new();
    call(&mut src, "new_part", json!({}));
    call(&mut src, "add_extrude", json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": 80, "height": 50 }], "depth": 10 }));
    call(&mut src, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "circle", "radius": 6, "cx": 20, "cy": 0 }], "depth_type": "through_all", "depth": 10, "remove": true }));
    watertight(&src.result);
    let dir = std::env::temp_dir().join("freo_flex_direct");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("{}.stp", name));
    call(&mut src, "export_model", json!({ "path": p.to_str().unwrap(), "format": "step" }));
    let mut s = Session::new();
    call(&mut s, "new_part", json!({}));
    call(&mut s, "import_geometry", json!({ "path": p.to_str().unwrap() }));
    watertight(&s.result);
    assert!(s.data.features.iter().any(|f| matches!(f.kind, FeatureKind::Import(_))));
    let v = volume(&s.result);
    close(v, volume(&src.result), 1e-3);
    (s, v)
}

fn hole_wall(t: &Topology) -> usize {
    face_near(t, V3::new(26.0, 0.0, 5.0), None)
}

#[test]
fn removing_a_hole_from_imported_geometry() {
    let (mut s, v0) = imported_plate("plate_remove");
    let t = s.result.topo.clone();
    let wall = hole_wall(&t);
    assert!(!t.faces[wall].planar, "the hole wall is a curved face");
    // Materialschnitt from the wall finds the hole
    let cut = flex::shape_faces(&t, &[wall], true, false);
    assert!(cut.contains(&wall));
    let r = flex_feature(&mut s, FlexDef::new(FlexOp::Remove), &cut);
    close(volume(&r), 80.0 * 50.0 * 10.0, 1e-3);
    assert!(volume(&r) > v0 + 1000.0);
    assert_eq!(r.topo.faces.len(), 6, "a plain plate again");
}

#[test]
fn changing_a_hole_radius_on_imported_geometry() {
    let (mut s, v0) = imported_plate("plate_modify");
    let t = s.result.topo.clone();
    let wall = hole_wall(&t);
    let (_, axis, r0) = t.surface_axis(wall).expect("cylindrical hole");
    assert!(axis.z.abs() > 0.999);
    close(r0, 6.0, 0.1);
    let mut d = FlexDef::new(FlexOp::Modify);
    d.distance = Dim::v(9.0);
    let r = flex_feature(&mut s, d, &[wall]);
    // the faceted hole grows by the square of the radius ratio
    let removed0 = 80.0 * 50.0 * 10.0 - v0;
    let removed = 80.0 * 50.0 * 10.0 - volume(&r);
    close(removed / removed0, (9.0f64 / 6.0).powi(2), 1e-3);
    let w2 = hole_wall(&r.topo);
    let (_, _, r1) = r.topo.surface_axis(w2).expect("still a cylinder");
    close(r1, 9.0 * r0 / 6.0, 1e-3);

    // smaller than before, as a second change of the same hole
    let mut d = FlexDef::new(FlexOp::Modify);
    d.distance = Dim::v(3.0);
    let r = flex_feature(&mut s, d, &[hole_wall(&r.topo)]);
    let removed = 80.0 * 50.0 * 10.0 - volume(&r);
    close(removed / removed0, 0.25, 1e-3);
}

#[test]
fn moving_and_patterning_imported_geometry() {
    let (mut s, v0) = imported_plate("plate_move");
    let t = s.result.topo.clone();
    let cut = flex::shape_faces(&t, &[hole_wall(&t)], true, false);
    // the hole 30 mm to the left: same volume, the hole is now at x = -10
    let mut d = FlexDef::new(FlexOp::Move);
    d.dir = FlexDir::X;
    d.distance = Dim::v(-30.0);
    let r = flex_feature(&mut s, d, &cut);
    close(volume(&r), v0, 1e-3);
    let w = face_near(&r.topo, V3::new(-4.0, 0.0, 5.0), None);
    let (p, _, _) = r.topo.surface_axis(w).expect("hole moved");
    close(p.x, -10.0, 1e-3);

    // Geometriemuster: three holes 20 mm apart along X
    let t = r.topo.clone();
    let cut = flex::shape_faces(&t, &[w], true, false);
    let mut d = FlexDef::new(FlexOp::Pattern);
    d.dir = FlexDir::X;
    d.distance = Dim::v(20.0);
    d.count = Dim::v(3.0);
    let r = flex_feature(&mut s, d, &cut);
    let hole = 80.0 * 50.0 * 10.0 - v0;
    close(80.0 * 50.0 * 10.0 - volume(&r), 3.0 * hole, 1e-2);
}

#[test]
fn mirroring_and_replacing_on_a_box() {
    let mut s = boxed();
    // a boss on the top, mirrored about RIGHT (the YZ plane)
    call(&mut s, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "rect", "width": 10, "height": 10, "cx": 30, "cy": 0 }], "depth": 5 }));
    watertight(&s.result);
    let v0 = volume(&s.result);
    let t = s.result.topo.clone();
    let top = face_near(&t, V3::new(30.0, 0.0, 15.0), Some(V3::Z));
    let boss = flex::shape_faces(&t, &[top], false, false);
    let mut d = FlexDef::new(FlexOp::Mirror);
    d.target = Some(PlaneRef::Datum(RIGHT_ID));
    let r = flex_feature(&mut s, d, &boss);
    close(volume(&r), v0 + 500.0, 1e-6);
    assert!(r.topo.bbox.max.z > 14.99);
    let mirrored = face_near(&r.topo, V3::new(-30.0, 0.0, 15.0), Some(V3::Z));
    close(flex::face_centroid(&r.topo, mirrored).z, 15.0, 1e-6);

    // Ersetzen: the mirrored boss's top onto the plate top (its height becomes 0 → gone)
    let mut d = FlexDef::new(FlexOp::Replace);
    let plate_top = face_near(&r.topo, V3::new(0.0, 20.0, 10.0), Some(V3::Z));
    d.target = Some(PlaneRef::Face(flex::face_ref(&r.topo, plate_top)));
    let r = flex_feature(&mut s, d, &[mirrored]);
    close(volume(&r), v0, 1e-6);
}


/// The `FREO_DEMO=flex:*` part regenerates without errors and stays closed after every step.
#[test]
fn demo_part_regenerates_cleanly() {
    let data = freo::app::flex::demo_part();
    let flex_ids: Vec<u64> = data.features.iter().filter(|f| matches!(f.kind, FeatureKind::Flex(_))).map(|f| f.id).collect();
    assert_eq!(flex_ids.len(), 4);
    let mut d = data.clone();
    d.features.retain(|f| !matches!(f.kind, FeatureKind::Flex(_)));
    let base = regen::run(&d);
    watertight(&base);
    let r = regen::run(&data);
    watertight(&r);
    let bb = (base.topo.bbox, r.topo.bbox);
    eprintln!("demo volumes {} -> {}, bbox {:?}", volume(&base), volume(&r), bb);
    // the boss was moved, not stretched: same height, bounding box within the plate
    close(r.topo.bbox.max.y, base.topo.bbox.max.y, 1e-6);
    close(r.topo.bbox.max.x, 60.0, 1e-6);
}
