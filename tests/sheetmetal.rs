//! Blech: sheet metal features regenerate real geometry; the flat pattern follows the K-factor;
//! flanges, bends, unbend/rebend, reliefs, punches and forms; DXF export of the flat pattern;
//! the Blech tab through the calls the UI makes.

use freo::app::{App, Tab};
use freo::kernel::csg::signed_volume;
use freo::kernel::math::*;
use freo::model::features::*;
use freo::model::regen::{self, RegenResult};
use freo::model::sheet::{self, *};
use std::f64::consts::FRAC_PI_2;

fn feat(id: u64, op: SheetOp) -> Feature {
    Feature { id, name: format!("B{}", id), suppressed: false, hidden: false, kind: FeatureKind::Sheet(SheetDef { op }) }
}

/// Primary wall w × d on OBEN (sheet thickness growing to +Y).
fn wall(w: f64, d: f64, t: f64, r: f64, k: f64) -> SheetOp {
    let mut def = SheetDef::wall(Some(PlaneRef::Datum(TOP_ID)));
    if let SheetOp::Wall(x) = &mut def.op {
        x.width = Dim::v(w);
        x.depth = Dim::v(d);
        x.thickness = Dim::v(t);
        x.radius = Dim::v(r);
        x.k_factor = Dim::v(k);
    }
    def.op
}

fn flange(wall: usize, edge: usize, len: f64, ang: f64, lref: LengthRef) -> SheetOp {
    let mut def = SheetDef::flange(wall, edge);
    if let SheetOp::Flange(f) = &mut def.op {
        f.length = Dim::v(len);
        f.angle = Dim::v(ang);
        f.length_ref = lref;
        f.relief = ReliefKind::None;
    }
    def.op
}

fn run(ops: Vec<SheetOp>) -> RegenResult {
    let mut m = ModelData::new_part("BLECH");
    for (i, op) in ops.into_iter().enumerate() {
        m.features.push(feat(100 + i as u64, op));
    }
    let r = regen::run(&m);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    r
}

fn size(r: &RegenResult) -> V3 {
    r.topo.bbox.size()
}

fn ba(ang: f64, r: f64, k: f64, t: f64) -> f64 {
    ang.to_radians() * (r + k * t)
}

#[test]
fn flat_length_follows_k_factor() {
    // 100 × 50 wall, t 2, R 2, flange of 20 (to the tangent) at 90° on the 100 mm edge
    for k in [0.3, 0.44, 0.5] {
        let r = run(vec![wall(100.0, 50.0, 2.0, 2.0, k), flange(0, 0, 20.0, 90.0, LengthRef::Tangent)]);
        let b = r.sheet.as_ref().unwrap();
        let expect = 50.0 + FRAC_PI_2 * (2.0 + k * 2.0) + 20.0;
        let s = b.flat_size();
        assert!((s.y - expect).abs() < 1e-3, "K {}: flat length {} instead of {}", k, s.y, expect);
        assert!((s.x - 100.0).abs() < 1e-3);
        assert!((sheet::bend_allowance(90.0, 2.0, k, 2.0) - FRAC_PI_2 * (2.0 + 2.0 * k)).abs() < 1e-12);
    }
    // outer dimension: the leg is shortened by the outside setback R + t
    let r = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.44), flange(0, 0, 20.0, 90.0, LengthRef::Outer)]);
    let expect = 50.0 + ba(90.0, 2.0, 0.44, 2.0) + 16.0;
    assert!((r.sheet.as_ref().unwrap().flat_size().y - expect).abs() < 1e-3);
    // inner dimension: shortened by R
    let r = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.44), flange(0, 0, 20.0, 90.0, LengthRef::Inner)]);
    let expect = 50.0 + ba(90.0, 2.0, 0.44, 2.0) + 18.0;
    assert!((r.sheet.as_ref().unwrap().flat_size().y - expect).abs() < 1e-3);
}

#[test]
fn flange_is_real_geometry() {
    // outer dimension 20 at 90°: the part stands 20 mm high (OBEN: thickness and flange along +Y)
    let r = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.5), flange(0, 0, 20.0, 90.0, LengthRef::Outer)]);
    let s = size(&r);
    assert!((s.y - 20.0).abs() < 0.05, "height {}", s.y);
    assert!((s.x - 100.0).abs() < 1e-6);
    // base depth 50 plus the outside of the bend, R + t = 4
    assert!((s.z - 54.0).abs() < 0.05, "depth {}", s.z);
    // K = 0.5: the bend keeps its flat volume (up to the faceting of the bend)
    let flat = r.sheet.as_ref().unwrap().flat_pattern();
    let v = signed_volume(&r.polys);
    assert!((v - 2.0 * flat.area()).abs() / v < 0.005, "volume {} vs {}", v, 2.0 * flat.area());
    // the bend's faces are curved, the walls flat
    assert!(r.topo.faces.iter().any(|f| !f.planar));
    // a flange at -90° goes the other way
    let down = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.5), flange(0, 0, 20.0, -90.0, LengthRef::Outer)]);
    assert!((size(&down).y - 20.0).abs() < 0.05);
    assert!(down.topo.bbox.min.y < -15.0 && r.topo.bbox.min.y > -1e-6);
    // 45°: less high
    let half = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.5), flange(0, 0, 20.0, 45.0, LengthRef::Tangent)]);
    assert!(size(&half).y < 20.0 && size(&half).y > 14.0, "{}", size(&half).y);
}

#[test]
fn flange_on_flange_and_insets_with_relief() {
    let mut f = SheetDef::flange(0, 1);
    if let SheetOp::Flange(x) = &mut f.op {
        x.length = Dim::v(15.0);
        x.inset1 = Dim::v(10.0);
        x.inset2 = Dim::v(10.0);
        x.relief = ReliefKind::Rect;
        x.relief_width = Dim::v(2.0);
        x.relief_depth = Dim::v(3.0);
    }
    let r = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.44), flange(0, 0, 20.0, 90.0, LengthRef::Outer), flange(1, 1, 10.0, 90.0, LengthRef::Outer), f.op]);
    let b = r.sheet.as_ref().unwrap();
    assert_eq!(b.bends.len(), 3);
    assert_eq!(b.regions.len(), 4);
    // two rectangular reliefs 2 × 3 cut into the base next to the side flange
    let fp = b.flat_pattern();
    let base = 100.0 * 50.0;
    let z = |len: f64| len * ba(90.0, 2.0, 0.44, 2.0);
    let expect = base + z(100.0) + 100.0 * 16.0 + z(100.0) + 100.0 * 6.0 + z(30.0) + 30.0 * 11.0 - 2.0 * 2.0 * 3.0;
    assert!((fp.area() - expect).abs() < 1e-2, "area {} vs {}", fp.area(), expect);
    // the lip on the front flange folds back over the base: the part is no deeper than before
    assert!(size(&r).z < 54.5);
}

#[test]
fn bend_unbend_rebend() {
    // bend the far half of a 100 × 60 wall up along y = 30
    let mut bd = SheetDef::bend(0);
    if let SheetOp::Bend(x) = &mut bd.op {
        x.x = Dim::v(50.0);
        x.y = Dim::v(30.0);
        x.direction = Dim::v(180.0);
        x.angle = Dim::v(90.0);
    }
    let bent = run(vec![wall(100.0, 60.0, 2.0, 2.0, 0.44), bd.op.clone()]);
    let b = bent.sheet.as_ref().unwrap();
    assert_eq!(b.regions.len(), 2);
    // the flat length does not change: the bend takes material from both sides of the line
    assert!((b.flat_size().y - 60.0).abs() < 1e-3);
    let h = size(&bent).y;
    let leg = 60.0 - 30.0 - ba(90.0, 2.0, 0.44, 2.0) / 2.0;
    assert!((h - (2.0 + 2.0 + leg)).abs() < 0.05, "height {} vs {}", h, 4.0 + leg);
    // unbend: flat again, as thick as the sheet
    let flat = run(vec![wall(100.0, 60.0, 2.0, 2.0, 0.44), bd.op.clone(), SheetOp::Unbend(vec![1])]);
    assert!((size(&flat).y - 2.0).abs() < 1e-6);
    assert!((size(&flat).z - 60.0).abs() < 1e-3);
    // rebend: as before
    let again = run(vec![wall(100.0, 60.0, 2.0, 2.0, 0.44), bd.op.clone(), SheetOp::Unbend(vec![]), SheetOp::Rebend(vec![])]);
    assert!((size(&again).y - h).abs() < 1e-6);
    // Abwicklung shows everything flat
    let fp = run(vec![wall(100.0, 60.0, 2.0, 2.0, 0.44), bd.op, SheetOp::FlatPattern]);
    assert!((size(&fp).y - 2.0).abs() < 1e-6);
    // a bend that does not cross the wall is an error
    let mut bad = SheetDef::bend(0);
    if let SheetOp::Bend(x) = &mut bad.op {
        x.y = Dim::v(500.0);
    }
    let mut m = ModelData::new_part("BAD");
    m.features.push(feat(100, wall(100.0, 60.0, 2.0, 2.0, 0.44)));
    m.features.push(feat(101, bad.op));
    let r = regen::run(&m);
    assert!(r.errors.contains_key(&101));
}

#[test]
fn punch_and_form() {
    let mut p = SheetDef::punch(PunchShape::Round);
    if let SheetOp::Punch(x) = &mut p.op {
        x.x = Dim::v(30.0);
        x.y = Dim::v(25.0);
        x.width = Dim::v(10.0);
    }
    let base = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.44)]);
    let holed = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.44), p.op.clone()]);
    let dv = signed_volume(&base.polys) - signed_volume(&holed.polys);
    assert!((dv - 2.0 * std::f64::consts::PI * 25.0).abs() < 2.0, "removed {}", dv);
    assert_eq!(holed.sheet.as_ref().unwrap().flat_pattern().outline[0].len(), 2, "outline and hole");
    let mut f = SheetDef::form(FormShape::Dimple);
    if let SheetOp::Form(x) = &mut f.op {
        x.x = Dim::v(70.0);
        x.y = Dim::v(25.0);
        x.width = Dim::v(20.0);
        x.height = Dim::v(4.0);
    }
    let formed = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.44), p.op, f.op]);
    assert!((size(&formed).y - 6.0).abs() < 0.05, "dimple stands out: {}", size(&formed).y);
    let fp = formed.sheet.as_ref().unwrap().flat_pattern();
    assert_eq!(fp.forms.len(), 1);
}

/// Entities of a DXF as (type, layer, codes).
fn entities(dxf: &str) -> Vec<(String, String, Vec<(i32, String)>)> {
    let lines: Vec<&str> = dxf.lines().collect();
    let pairs: Vec<(i32, String)> = lines.chunks(2).map(|c| (c[0].trim().parse().unwrap(), c[1].to_string())).collect();
    let start = pairs.iter().position(|p| p.0 == 2 && p.1 == "ENTITIES").unwrap();
    let mut out: Vec<(String, String, Vec<(i32, String)>)> = vec![];
    for p in &pairs[start + 1..] {
        if p.0 == 0 {
            if p.1 == "ENDSEC" {
                break;
            }
            out.push((p.1.clone(), String::new(), vec![]));
        } else if let Some(e) = out.last_mut() {
            if p.0 == 8 {
                e.1 = p.1.clone();
            }
            e.2.push(p.clone());
        }
    }
    out
}

fn code(e: &[(i32, String)], c: i32) -> f64 {
    e.iter().find(|p| p.0 == c).unwrap().1.parse().unwrap()
}

#[test]
fn dxf_export_has_outline_and_bend_lines_on_own_layer() {
    let r = run(vec![wall(100.0, 50.0, 2.0, 2.0, 0.44), flange(0, 0, 20.0, 90.0, LengthRef::Tangent), flange(0, 2, 20.0, -90.0, LengthRef::Tangent)]);
    let b = r.sheet.as_ref().unwrap();
    let dxf = sheet::flat_dxf(b);
    assert!(dxf.starts_with("0\nSECTION\n2\nHEADER"));
    assert!(dxf.trim_end().ends_with("0\nEOF"));
    for layer in [sheet::LAYER_OUTLINE, sheet::LAYER_BENDS, sheet::LAYER_BEND_NOTES] {
        assert!(dxf.contains(&format!("0\nLAYER\n2\n{}\n", layer)), "layer {} declared", layer);
    }
    let ents = entities(&dxf);
    let bends: Vec<_> = ents.iter().filter(|e| e.0 == "LINE" && e.1 == sheet::LAYER_BENDS).collect();
    assert_eq!(bends.len(), 2, "one bend line per bend");
    let z = ba(90.0, 2.0, 0.44, 2.0);
    // bend lines run along the 100 mm edges, in the middle of their bend zones
    let mut ys: Vec<f64> = bends.iter().map(|e| code(&e.2, 20)).collect();
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert!((ys[0] + z / 2.0).abs() < 1e-3, "{:?}", ys);
    assert!((ys[1] - (50.0 + z / 2.0)).abs() < 1e-3, "{:?}", ys);
    for e in &bends {
        assert!((code(&e.2, 20) - code(&e.2, 21)).abs() < 1e-6);
        assert!((code(&e.2, 11) - code(&e.2, 10)).abs() > 99.9);
    }
    // the outline is on KONTUR and spans the flat pattern
    let outline: Vec<_> = ents.iter().filter(|e| e.0 == "LINE" && e.1 == sheet::LAYER_OUTLINE).collect();
    assert!(outline.len() >= 4);
    let ymin = outline.iter().flat_map(|e| [code(&e.2, 20), code(&e.2, 21)]).fold(f64::INFINITY, f64::min);
    let ymax = outline.iter().flat_map(|e| [code(&e.2, 20), code(&e.2, 21)]).fold(f64::NEG_INFINITY, f64::max);
    assert!((ymax - ymin - (50.0 + 2.0 * (z + 20.0))).abs() < 1e-3);
    // nothing but outline lines on KONTUR, nothing but bend lines on BIEGELINIEN
    assert!(ents.iter().all(|e| e.1 != sheet::LAYER_BENDS || e.0 == "LINE"));
    // the bend notes say up and down
    let notes: Vec<String> = ents.iter().filter(|e| e.0 == "TEXT").map(|e| e.2.iter().find(|p| p.0 == 1).unwrap().1.clone()).collect();
    assert!(notes.iter().any(|n| n.contains("AUF 90")) && notes.iter().any(|n| n.contains("AB 90")), "{:?}", notes);
}

#[test]
fn blech_tab_through_the_ui_calls() {
    let mut a = App::new(None);
    a.new_part_named("TRAY");
    assert!(!a.tab_list().iter().any(|t| t.0 == Tab::Sheet));
    a.blech_open();
    assert!(a.tab_list().iter().any(|t| t.0 == Tab::Sheet && t.1 == "Blech"));
    assert_eq!(a.tab, Tab::Sheet);
    // Flansch before a wall is refused
    a.blech_flange();
    assert!(a.editor.is_none());
    a.blech_wall();
    assert!(a.editor.is_some());
    a.finish_feature();
    assert!(a.result.sheet.is_some(), "{:?}", a.result.errors);
    a.blech_flange();
    assert!(a.editor.is_some());
    a.finish_feature();
    a.blech_bend();
    a.finish_feature();
    let b = a.result.sheet.as_ref().unwrap();
    assert_eq!(b.bends.len(), 2, "{:?}", a.result.errors);
    assert!(a.result.errors.is_empty(), "{:?}", a.result.errors);
    assert!(a.data.features.iter().filter(|f| matches!(f.kind, FeatureKind::Sheet(_))).count() == 3);
    // the demo part regenerates without errors, flat and folded
    for flat in [false, true] {
        let m = freo::app::blech::demo_part(flat);
        let r = regen::run(&m);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(signed_volume(&r.polys) > 1000.0);
        assert_eq!(r.sheet.as_ref().unwrap().bends.len(), 6);
    }
}
