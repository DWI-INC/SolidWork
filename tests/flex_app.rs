//! The Flexible Modellierung tab through the calls the UI makes: shape selection, tools with
//! their dashboard values, picking faces and planes, OK, undo, redefinition, recognition.

use freo::app::{App, Pick, PickTarget};
use freo::kernel::csg::signed_volume;
use freo::kernel::math::*;
use freo::kernel::topology::Topology;
use freo::mcp::Session;
use freo::model::features::*;
use serde_json::{json, Value};

fn call(s: &mut Session, tool: &str, args: Value) -> Value {
    s.call(tool, args.as_object().unwrap()).unwrap_or_else(|e| panic!("{}: {}", tool, e)).value
}

/// Plate 100 x 60 x 10 with a boss 20 x 20 x 15 at (-25, -15) and a Ø10 hole at (0, 15).
fn app() -> App {
    let mut s = Session::new();
    call(&mut s, "new_part", json!({}));
    call(&mut s, "add_extrude", json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": 100, "height": 60 }], "depth": 10 }));
    call(&mut s, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "circle", "radius": 5, "cx": 0, "cy": 15 }], "depth_type": "through_all", "depth": 10, "remove": true }));
    call(&mut s, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "rect", "width": 20, "height": 20, "cx": -25, "cy": -15 }], "depth": 15 }));
    let mut a = App::new(None);
    a.data = s.data.clone();
    a.regenerate(false);
    assert!(a.result.errors.is_empty());
    a
}

fn face_near(t: &Topology, p: V3, normal: Option<V3>) -> usize {
    (0..t.faces.len())
        .filter(|&f| normal.map(|n| t.faces[f].planar && t.faces[f].normal.dot(n) > 0.999).unwrap_or(true))
        .min_by(|&a, &b| t.distance_to_face(p, a).partial_cmp(&t.distance_to_face(p, b)).unwrap())
        .unwrap()
}

fn vol(a: &App) -> f64 {
    signed_volume(&a.result.polys)
}

fn last_msg(a: &App) -> String {
    a.messages.last().map(|m| m.text.clone()).unwrap_or_default()
}

fn boss_top(a: &App) -> usize {
    face_near(&a.result.topo, V3::new(-25.0, -15.0, 25.0), Some(V3::Z))
}

#[test]
fn insel_then_move_then_undo_and_redefine() {
    let mut a = app();
    let v0 = vol(&a);
    a.selection = vec![Pick::Face(boss_top(&a))];
    a.flex_shape(false, false);
    assert_eq!(a.selection.len(), 5, "{}", last_msg(&a));

    a.flex_start(FlexOp::Move);
    assert!(a.editor.is_some());
    assert_eq!(a.editor.as_ref().unwrap().pick, None, "faces already chosen");
    a.update_editor(|f| {
        if let FeatureKind::Flex(d) = &mut f.kind {
            d.dir = FlexDir::Y;
            d.distance = Dim::v(20.0);
        }
    });
    // live preview of the moved boss
    let p = a.preview.as_ref().expect("preview");
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    a.finish_feature();
    assert!(a.editor.is_none(), "{}", last_msg(&a));
    assert!((vol(&a) - v0).abs() < 1e-3);
    let moved = face_near(&a.result.topo, V3::new(-25.0, 5.0, 25.0), Some(V3::Z));
    assert!((a.result.topo.faces[moved].center.z - 25.0).abs() < 1e-6);
    assert!(freo::model::flex::face_centroid(&a.result.topo, moved).y > 4.99);
    let fid = a.data.features.last().unwrap().id;
    assert!(matches!(a.data.features.last().unwrap().kind, FeatureKind::Flex(_)));
    assert_eq!(a.data.features.last().unwrap().name, "Verschieben 1");

    // redefine: move less
    a.edit_feature(fid);
    a.update_editor(|f| {
        if let FeatureKind::Flex(d) = &mut f.kind {
            d.distance = Dim::v(5.0);
        }
    });
    a.finish_feature();
    let c = freo::model::flex::face_centroid(&a.result.topo, face_near(&a.result.topo, V3::new(-25.0, -10.0, 25.0), Some(V3::Z)));
    assert!((c.y + 10.0).abs() < 1e-6, "{:?}", c);

    // undo twice: back to the original boss
    a.do_undo();
    a.do_undo();
    assert!(!a.data.features.iter().any(|f| matches!(f.kind, FeatureKind::Flex(_))));
    assert!((vol(&a) - v0).abs() < 1e-6);
}

#[test]
fn pick_faces_on_the_dashboard_and_offset() {
    let mut a = app();
    let v0 = vol(&a);
    a.selection.clear();
    a.flex_start(FlexOp::Offset);
    assert_eq!(a.editor.as_ref().unwrap().pick, Some(PickTarget::Faces));
    let top = boss_top(&a);
    a.handle_pick(Some(Pick::Face(top)), false);
    match &a.editor.as_ref().unwrap().feature.kind {
        FeatureKind::Flex(d) => assert_eq!(d.faces.len(), 1),
        _ => unreachable!(),
    }
    a.update_editor(|f| {
        if let FeatureKind::Flex(d) = &mut f.kind {
            d.distance = Dim::v(3.0);
        }
    });
    a.finish_feature();
    assert!((vol(&a) - (v0 + 1200.0)).abs() < 1e-3, "{}", last_msg(&a));
}

#[test]
fn modify_starts_with_the_current_radius_and_failures_block_ok() {
    let mut a = app();
    let hole = face_near(&a.result.topo, V3::new(5.0, 15.0, 5.0), None);
    a.selection = vec![Pick::Face(hole)];
    a.flex_start(FlexOp::Modify);
    match &a.editor.as_ref().unwrap().feature.kind {
        FeatureKind::Flex(d) => assert!((d.distance.0.parse::<f64>().unwrap() - 5.0).abs() < 0.05, "{}", d.distance.0),
        _ => unreachable!(),
    }
    a.update_editor(|f| {
        if let FeatureKind::Flex(d) = &mut f.kind {
            d.distance = Dim::v(0.0);
        }
    });
    a.finish_feature();
    assert!(a.editor.is_some(), "an impossible change must not be accepted");
    assert!(last_msg(&a).contains("kann nicht abgeschlossen werden"), "{}", last_msg(&a));
    a.update_editor(|f| {
        if let FeatureKind::Flex(d) = &mut f.kind {
            d.distance = Dim::v(3.0);
        }
    });
    a.finish_feature();
    assert!(a.editor.is_none(), "{}", last_msg(&a));
}

#[test]
fn mirror_asks_for_a_plane_and_recognition_finds_it() {
    let mut a = app();
    let v0 = vol(&a);
    a.selection = vec![Pick::Face(boss_top(&a))];
    a.flex_shape(false, false);
    a.flex_start(FlexOp::Mirror);
    assert_eq!(a.editor.as_ref().unwrap().pick, Some(PickTarget::Plane));
    let top_plane = a.result.planes.iter().find(|p| p.frame.z().dot(V3::Y).abs() > 0.999).unwrap().id;
    a.handle_pick(Some(Pick::Plane(top_plane)), false);
    a.finish_feature();
    assert!(a.editor.is_none(), "{}", last_msg(&a));
    assert!((vol(&a) - (v0 + 6000.0)).abs() < 1e-3);

    // Symmetrie finds the mirror plane, Muster finds the copy
    a.selection = vec![Pick::Face(boss_top(&a))];
    a.flex_shape(false, false);
    a.flex_find_symmetry();
    assert_eq!(a.selection.len(), 10, "{}", last_msg(&a));
    assert!(last_msg(&a).contains("Symmetrie"), "{}", last_msg(&a));
    a.selection = vec![Pick::Face(boss_top(&a))];
    a.flex_shape(false, false);
    a.flex_find_pattern();
    assert_eq!(a.selection.len(), 10, "{}", last_msg(&a));
    assert!(last_msg(&a).contains("Muster erkannt: 2"), "{}", last_msg(&a));
}

#[test]
fn remove_and_rule_and_blends_and_edit() {
    let mut a = app();
    // Materialschnitt on the hole, then Entfernen fills it
    let hole = face_near(&a.result.topo, V3::new(5.0, 15.0, 5.0), None);
    let v0 = vol(&a);
    a.selection = vec![Pick::Face(hole)];
    a.flex_shape(true, false);
    a.flex_start(FlexOp::Remove);
    a.finish_feature();
    assert!(a.editor.is_none(), "{}", last_msg(&a));
    assert!(vol(&a) > v0 + 700.0, "hole filled");

    // Geometrieregel: parallel to the plate top
    let top = face_near(&a.result.topo, V3::new(40.0, 20.0, 10.0), Some(V3::Z));
    a.selection = vec![Pick::Face(top)];
    a.open_rule_dialog();
    assert!(a.creo.flexui.rule.is_some());

    // Rundungen erkennen without rounds
    a.flex_find_blends(false);
    assert!(last_msg(&a).contains("Keine Rundungen"), "{}", last_msg(&a));

    // Editieren opens the extrude of the boss
    a.selection = vec![Pick::Face(boss_top(&a))];
    a.flex_edit(false);
    assert!(matches!(a.editor.as_ref().map(|e| &e.feature.kind), Some(FeatureKind::Extrude(_))));
    a.cancel_feature();

    // tools without a solid explain themselves
    let mut empty = App::new(None);
    empty.flex_shape(false, false);
    assert!(last_msg(&empty).contains("keinen Volumenkörper") || last_msg(&empty).contains("Fläche"), "{}", last_msg(&empty));
}

/// Löschen asks in SolidWork's own dialog (no blocking system alert): the child features are
/// found on a worker while the window keeps drawing, Enter deletes, Esc keeps everything.
#[test]
fn delete_asks_in_app_without_blocking() {
    use eframe::egui;
    let mut a = app();
    let boss = a.data.features.last().unwrap().id;
    a.selection = vec![Pick::Face(boss_top(&a))];
    let n0 = a.data.features.len();
    let frame = |a: &mut App, ctx: &egui::Context, key: Option<egui::Key>| {
        let mut input = egui::RawInput::default();
        if let Some(k) = key {
            input.events.push(egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
        }
        let _ = ctx.run(input, |ctx| a.delete_dialog(ctx));
    };
    let ctx = egui::Context::default();
    // Esc: nothing is deleted
    a.ask_delete_features(&[boss]);
    assert!(a.delete_ask.is_some());
    for _ in 0..200 {
        frame(&mut a, &ctx, None);
        if a.delete_ask.as_ref().is_some_and(|d| d.all.is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    frame(&mut a, &ctx, Some(egui::Key::Escape));
    assert!(a.delete_ask.is_none());
    assert_eq!(a.data.features.len(), n0);
    // Enter once the children are known: deleted
    a.ask_delete_features(&[boss]);
    for _ in 0..200 {
        frame(&mut a, &ctx, None);
        if a.delete_ask.as_ref().is_some_and(|d| d.all.is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    frame(&mut a, &ctx, Some(egui::Key::Enter));
    assert!(a.delete_ask.is_none());
    assert_eq!(a.data.features.len(), n0 - 1, "{}", last_msg(&a));
    assert!(a.result.errors.is_empty());
}
