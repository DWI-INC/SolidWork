//! STEP files opened as exact solids: the import feature carries a sewn B-rep body, later
//! features work on it, and it survives saving.

use freo::app::App;
use freo::kernel::brep::{lumps, query};
use freo::model::features::*;
use freo::model::step_import::{import, import_exact};
use freo::model::{regen, step_export};

/// The demo bracket as a STEP file, and its exact volume.
fn bracket() -> (String, f64) {
    let m = freo::app::demo::bracket();
    let r = regen::run(&m);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    (step_export::step_text(&r, &m.name, "x.stp").unwrap(), freo::app::export::mass_properties(&r, 1.0).volume)
}

/// Every coordinate of the file's points rounded to `digits` decimals.
fn rounded(text: &str, digits: usize) -> String {
    text.lines()
        .map(|l| match l.split_once("CARTESIAN_POINT('',(") {
            Some((a, b)) => {
                let (nums, end) = b.split_once("))").unwrap();
                let n: Vec<String> = nums.split(',').map(|x| format!("{:.*}", digits, x.trim().parse::<f64>().unwrap())).collect();
                format!("{a}CARTESIAN_POINT('',({})){end}", n.join(","))
            }
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn an_exported_part_comes_back_exact_even_with_rounded_points() {
    let (text, volume) = bracket();
    for t in [text.clone(), rounded(&text, 4), rounded(&text, 3)] {
        let r = import_exact(&t).unwrap();
        let b = r.body.unwrap_or_else(|| panic!("{}", r.note));
        b.validate().unwrap();
        let v = query::volume(&b);
        assert!((v - volume).abs() < 2e-3 * volume, "{v} vs {volume}: {}", r.note);
        assert!(query::edge_surface_gap(&b) < 1e-2);
    }
}

#[test]
fn features_after_an_import_work_on_the_exact_solid() {
    let dir = std::env::temp_dir().join("freo_step_heal");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("halter.stp");
    let (text, volume) = bracket();
    std::fs::write(&path, text).unwrap();
    let mut app = App::new(None);
    app.load(path);
    assert!(app.result.errors.is_empty(), "{:?}", app.result.errors);
    let id = app.data.features.iter().find(|f| matches!(f.kind, FeatureKind::Import(_))).expect("import feature").id;
    assert!(app.result.exact_booleans.contains(&id), "the import is an exact body");
    // a groove right through it
    let FeatureKind::Extrude(mut d) = FeatureKind::new_extrude() else { unreachable!() };
    let c = (app.result.topo.bbox.min + app.result.topo.bbox.max) * 0.5;
    d.plane = Some(PlaneRef::Datum(FRONT_ID));
    d.sketch = freo::sketch::sketch::Sketch::rect(3.0, 1000.0, c.x, c.y);
    d.depth_type = DepthType::Symmetric;
    d.depth = Dim::v(1000.0);
    d.remove = true;
    let mut cut = 0;
    app.commit("cut", |m| {
        cut = m.next_id;
        m.features.push(Feature { id: cut, name: "Nut".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(d) });
        m.next_id += 1;
    });
    assert!(app.result.errors.is_empty(), "{:?}", app.result.errors);
    assert!(app.result.exact_booleans.contains(&cut), "the cut runs on the exact body");
    let v = freo::app::export::mass_properties(&app.result, 1.0).volume;
    assert!(v < 0.99 * volume && v > 0.2 * volume, "{v} of {volume}");
    // saved and read back it is the same part
    let text = serde_json::to_string(&app.data).unwrap();
    let again: ModelData = serde_json::from_str(&text).unwrap();
    assert!(again == app.data);
    let r = regen::run(&again);
    assert_eq!(r.exact_booleans, app.result.exact_booleans);
    assert_eq!(freo::app::export::mass_properties(&r, 1.0).volume, v);
}

#[test]
fn parts_saved_without_a_body_still_open() {
    let (text, volume) = bracket();
    let faces = import(&text).unwrap().faces;
    let faces = faces.iter().map(|f| ImportFace { v: f.verts.iter().map(|(p, n)| [p.x, p.y, p.z, n.x, n.y, n.z].map(|x| x as f32)).collect(), t: f.tris.clone() }).collect();
    let def = ImportDef { source: "x.stp".into(), format: "STEP".into(), faces, body: None };
    let text = serde_json::to_string(&def).unwrap();
    assert!(!text.contains("\"body\""));
    let mut m = ModelData::new_part_template("ALT");
    let id = m.next_id;
    m.features.push(Feature { id, name: "Import 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Import(serde_json::from_str(&text).unwrap()) });
    let r = regen::run(&m);
    assert!(r.errors.is_empty() && !r.exact_booleans.contains(&id), "{:?}", r.errors);
    assert!((freo::app::export::mass_properties(&r, 1.0).volume - volume).abs() < 0.02 * volume);
}

/// The file's data twice, the second time under other numbers and `up` higher.
fn stacked(text: &str, up: f64) -> String {
    let (head, rest) = text.split_once("DATA;").unwrap();
    let (data, tail) = rest.split_once("ENDSEC;").unwrap();
    let mut copy = String::new();
    for l in data.lines() {
        let l = match l.split_once("CARTESIAN_POINT('',(") {
            Some((a, b)) => {
                let (nums, end) = b.split_once("))").unwrap();
                let n: Vec<f64> = nums.split(',').map(|x| x.trim().parse().unwrap()).collect();
                format!("{a}CARTESIAN_POINT('',({:?},{:?},{:?})){end}", n[0], n[1] + up, n[2])
            }
            None => l.to_string(),
        };
        let mut parts = l.split('#');
        copy.push_str(parts.next().unwrap());
        for p in parts {
            let n = p.find(|c: char| !c.is_ascii_digit()).unwrap_or(p.len());
            copy.push_str(&format!("#{}{}", p[..n].parse::<u64>().unwrap() + 100_000, &p[n..]));
        }
        copy.push('\n');
    }
    format!("{head}DATA;{data}\n{copy}ENDSEC;{tail}")
}

/// Two plates screwed together, as another system would write them: one file, solids that touch.
#[test]
fn features_go_through_solids_that_touch() {
    // one plate, then the same again on top of it
    let mut m = ModelData::new_part_template("PLATTE");
    let FeatureKind::Extrude(mut d) = FeatureKind::new_extrude() else { unreachable!() };
    d.plane = Some(PlaneRef::Datum(TOP_ID));
    d.sketch = freo::sketch::sketch::Sketch::rect(40.0, 30.0, 0.0, 0.0);
    d.depth_type = DepthType::Blind;
    d.depth = Dim::v(5.0);
    m.features.push(Feature { id: m.next_id, name: "Platte".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(d) });
    m.next_id += 1;
    let text = stacked(&step_export::step_text(&regen::run(&m), "PLATTE", "x.stp").unwrap(), 5.0);
    let got = import_exact(&text).unwrap();
    assert!(got.note.starts_with("2 exakte Volumenkörper"), "{}", got.note);
    let faces = got.faces.iter().map(|f| ImportFace { v: f.verts.iter().map(|(p, n)| [p.x, p.y, p.z, n.x, n.y, n.z].map(|x| x as f32)).collect(), t: f.tris.clone() }).collect();
    let def = ImportDef { source: "x.stp".into(), format: "STEP".into(), faces, body: got.body.map(std::sync::Arc::new) };
    let mut m = ModelData::new_part_template("PAKET");
    let id = m.next_id;
    m.features.push(Feature { id, name: "Import 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Import(def) });
    // a hole through both plates
    let FeatureKind::Extrude(mut d) = FeatureKind::new_extrude() else { unreachable!() };
    d.plane = Some(PlaneRef::Datum(TOP_ID));
    d.sketch = freo::sketch::sketch::Sketch::circle(4.0, 3.0, 2.0);
    d.depth_type = DepthType::Symmetric;
    d.depth = Dim::v(100.0);
    d.remove = true;
    m.features.push(Feature { id: id + 1, name: "Bohrung".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(d) });
    m.next_id += 2;
    let r = regen::run(&m);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(r.exact_booleans, vec![id, id + 1]);
    let hole = std::f64::consts::PI * 16.0 * 5.0;
    let v = freo::app::export::mass_properties(&r, 1.0).volume;
    assert!((v - 2.0 * (6000.0 - hole)).abs() < 1e-3 * v, "{v}");
}

/// The board of another CAD system: its solids touch one another and all of them are exact.
#[test]
fn solids_of_another_system_are_sewn() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/Breadboard-and-Components/seeed-studio-xiao-esp32-c3.step");
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("{path} fehlt, Prüfung entfällt");
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let r = import_exact(&text).unwrap();
    // 31 solids, the button placed twice
    assert!(r.note.starts_with("32 exakte Volumenkörper"), "{}", r.note);
    let b = r.body.unwrap();
    b.validate().unwrap();
    let solids = lumps::lumps(&b).unwrap();
    assert_eq!((solids.len(), r.skipped), (32, 0));
    // faces of the file in a solid (a closed one may be cut in two)
    let tags = |k: usize| solids[k].faces.iter().map(|&f| b.faces[f].tag).collect::<std::collections::BTreeSet<_>>();
    for (k, faces) in [(10, 26), (18, 103), (22, 129), (24, 34), (28, 19), (29, 19), (30, 358), (31, 789)] {
        assert_eq!(tags(k).len(), faces, "{k}");
    }
    // tube radius 0.05 round 0.7: 2π·r·(R·π/2 + r)
    use std::f64::consts::PI;
    let ring = tags(28).first().unwrap() + 5;
    let ring: f64 = solids[28].faces.iter().filter(|&&f| b.faces[f].tag == ring).map(|&f| query::face_area(&b, f)).sum();
    assert!((ring - 2.0 * PI * 0.05 * (0.7 * PI / 2.0 + 0.05)).abs() < 1e-6, "{ring}");
}
