//! 2D-Konstruktion: the CADCraft engine behind SolidWork's German drafting module — German
//! command line, sample drawing, undo, DXF round trip and plotting.

use freo::app::draft2d::D2Ui;
use freo::draft::doc::{EntityKind, Space};
use freo::draft::{self, de};
use serde_json::json;

fn count(s: &freo::draft::Session, f: impl Fn(&EntityKind) -> bool) -> usize {
    s.doc().map(|d| d.model.iter().filter(|e| f(&e.kind)).count()).unwrap_or(0)
}

fn circles(s: &freo::draft::Session) -> usize {
    count(s, |k| matches!(k, EntityKind::Circle(_)))
}

fn lines(s: &freo::draft::Session) -> usize {
    count(s, |k| matches!(k, EntityKind::Line(_)))
}

#[test]
fn german_command_names_map_to_engine_commands() {
    assert_eq!(de::command("LINIE"), "line");
    assert_eq!(de::command("kreis"), "circle");
    assert_eq!(de::command("STUTZEN"), "trim");
    assert_eq!(de::command("BEMLINEAR"), "dimlinear");
    // the engine's own names and aliases still work
    assert_eq!(de::command("L"), "L");
    assert_eq!(de::command("circle"), "circle");
    assert_eq!(de::command_label("circle"), Some("Kreis"));
    assert!(de::complete("KR").iter().any(|(n, _)| *n == "KREIS"));
    assert!(de::complete("").is_empty());
}

#[test]
fn german_number_and_point_input() {
    assert_eq!(de::typed_point("12,5;30", true), "12.5,30");
    assert_eq!(de::typed_point("@10;-5,5", true), "@10,-5.5");
    // a point prompt keeps the engine's x,y form
    assert_eq!(de::typed_point("10,20", true), "10,20");
    // a distance prompt reads a decimal comma
    assert_eq!(de::typed_point("12,5", false), "12.5");
    assert_eq!(de::num(210.9, 2), "210,9");
    assert_eq!(de::num(-0.0001, 2), "0");
    assert_eq!(de::prompt("Command:"), "Befehl:");
}

#[test]
fn sample_drawing_builds_without_errors() {
    let s = draft::demo_session();
    assert_eq!(draft::title(&s), "ANSCHLUSSPLATTE");
    assert!(!s.log.iter().any(|l| l.starts_with("Beispiel:")), "sample failed: {:?}", s.log);
    let d = s.doc().unwrap();
    for name in ["KONTUR", "VERDECKT", "MITTELLINIE", "SCHRAFFUR", "BEMASSUNG", "TEXT"] {
        assert!(d.layers.iter().any(|l| l.name == name), "layer {name} missing");
    }
    assert_eq!(circles(&s), 5);
    assert_eq!(count(&s, |k| matches!(k, EntityKind::Hatch(_))), 1);
    assert_eq!(count(&s, |k| matches!(k, EntityKind::Dimension(_))), 4);
    let ext = d.extents(&Space::Model);
    assert!(ext.width() > 170.0 && ext.height() > 110.0, "extents {} × {}", ext.width(), ext.height());
}

#[test]
fn typed_german_commands_draw_and_undo() {
    let mut ui = D2Ui::default();
    ui.set_session(draft::new_session());
    ui.type_line("KREIS");
    ui.type_line("50;50");
    ui.type_line("12,5");
    assert_eq!(circles(&ui.s), 1, "log: {:?}", ui.s.log);
    let r = ui.s.doc().unwrap().model.iter().find_map(|e| match &e.kind {
        EntityKind::Circle(c) => Some(c.radius),
        _ => None,
    });
    assert!((r.unwrap() - 12.5).abs() < 1e-9);

    ui.type_line("LINIE");
    ui.type_line("0;0");
    ui.type_line("100;0");
    ui.type_line("100;50");
    ui.type_line("");
    assert_eq!(lines(&ui.s), 2, "log: {:?}", ui.s.log);

    ui.s.undo().unwrap();
    assert_eq!(lines(&ui.s), 0);
    assert_eq!(circles(&ui.s), 1);
    ui.s.redo().unwrap();
    assert_eq!(lines(&ui.s), 2);
}

#[test]
fn layers_through_engine_commands() {
    let mut s = draft::new_session();
    s.execute("layer.new", &json!({ "name": "ACHSEN", "color": 1, "current": true })).unwrap();
    s.execute("circle", &json!({ "center": [0.0, 0.0], "radius": 3.0 })).unwrap();
    let d = s.doc().unwrap();
    assert_eq!(d.header.str("CLAYER", "0"), "ACHSEN");
    assert!(d.model.iter().any(|e| e.common.layer == "ACHSEN"));
    s.execute("layer.set", &json!({ "name": "ACHSEN", "on": false })).unwrap();
    assert!(!s.doc().unwrap().layers.iter().find(|l| l.name == "ACHSEN").unwrap().on);
}

#[test]
fn dxf_round_trip() {
    let dir = std::env::temp_dir().join(format!("solidwork-d2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("platte.dxf");
    let mut s = draft::demo_session();
    let (c, l) = (circles(&s), lines(&s));
    draft::save_file(&mut s, &p).unwrap();
    assert!(!draft::dirty(&s));
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains("SECTION") && text.contains("ENTITIES"));
    assert!(!text.contains("CADCraft") && !text.contains("ArtCraft"), "product names must not appear in saved files");

    let mut t = draft::new_session();
    draft::open_file(&mut t, &p).unwrap();
    assert_eq!(draft::title(&t), "platte");
    assert_eq!(circles(&t), c);
    assert_eq!(lines(&t), l);
    assert!(t.doc().unwrap().layers.iter().any(|x| x.name == "MITTELLINIE"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dwg_is_refused() {
    assert!(draft::is_draft_file("a.DXF") && draft::is_draft_file("b.svg"));
    assert!(!draft::is_draft_file("c.dwg"));
    let dir = std::env::temp_dir().join(format!("solidwork-d2-dwg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("x.dwg");
    std::fs::write(&p, b"AC1032\0\0\0\0\0").unwrap();
    let mut s = draft::new_session();
    assert!(draft::open_file(&mut s, &p).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plots_pdf_png_svg() {
    let s = draft::demo_session();
    let pdf = draft::plot(&s, "pdf", "A4", true, 0.0, true).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    let png = draft::plot(&s, "png", "A4", true, 1.0, true).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    let svg = draft::plot(&s, "svg", "A3", false, 0.5, false).unwrap();
    assert!(String::from_utf8_lossy(&svg).contains("<svg"));
    assert_eq!(draft::paper_mm("A4"), (297.0, 210.0));
}

// ---------------------------------------------------------------- sheets, symbols, constraints

use freo::draft::{sheet, symbols};

#[test]
fn standard_scales_and_labels() {
    use freo::draft::geom::Bounds2;
    assert_eq!(sheet::scale_label(1.0), "1:1");
    assert_eq!(sheet::scale_label(0.2), "1:5");
    assert_eq!(sheet::scale_label(2.0), "2:1");
    let ext = Bounds2::new(Vec2::new(0.0, 0.0), Vec2::new(210.0, 130.0));
    // an A3 sheet's view area holds it 1:1
    let area = sheet::view_area(Vec2::new(420.0, 297.0), true);
    assert_eq!(sheet::fit_scale(ext, Vec2::new(area.width(), area.height())), 1.0);
    // an A4 portrait one needs 1:2
    let area = sheet::view_area(Vec2::new(210.0, 297.0), true);
    assert_eq!(sheet::fit_scale(ext, Vec2::new(area.width(), area.height())), 0.5);
    // a small part is enlarged to a standard scale
    let small = Bounds2::new(Vec2::new(0.0, 0.0), Vec2::new(20.0, 10.0));
    assert_eq!(sheet::fit_scale(small, Vec2::new(380.0, 230.0)), 10.0);
}

use freo::draft::Vec2;

#[test]
fn new_sheet_has_frame_title_block_and_scaled_view() {
    let mut s = draft::demo_session();
    let mut spec = sheet::SheetSpec::new("Blatt 1");
    spec.paper = "A3".into();
    spec.fields = vec![("BENENNUNG".into(), "Anschlussplatte".into()), ("WERKSTOFF".into(), "S235".into())];
    let scale = sheet::new_sheet(&mut s, &spec).unwrap();
    assert_eq!(scale, 1.0);
    // the empty default layouts are gone, the sheet is shown
    assert_eq!(sheet::sheets(&s), vec!["Blatt 1".to_string()]);
    assert_eq!(s.layout_space(), Space::Paper("Blatt 1".into()));
    // title block values, with scale and format filled in
    let (h, fields) = sheet::title_fields(&s, "Blatt 1").unwrap();
    let get = |t: &str| fields.iter().find(|(k, _)| k == t).map(|(_, v)| v.clone()).unwrap_or_default();
    assert_eq!(get("BENENNUNG"), "Anschlussplatte");
    assert_eq!(get("MASSSTAB"), "1:1");
    assert_eq!(get("FORMAT"), "A3");
    // fields stay editable
    sheet::set_title_fields(&mut s, &h, &[("ZNR".into(), "SW-0001".into())]).unwrap();
    let (_, fields) = sheet::title_fields(&s, "Blatt 1").unwrap();
    assert!(fields.iter().any(|(k, v)| k == "ZNR" && v == "SW-0001"));
    // one viewport at 1:1, the frame on its layer
    let d = s.doc().unwrap();
    let l = d.layouts.iter().find(|l| l.name == "Blatt 1").unwrap();
    let vps: Vec<f64> = l
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Viewport(v) if v.id != 1 => Some(v.scale()),
            _ => None,
        })
        .collect();
    assert_eq!(vps.len(), 1);
    assert!((vps[0] - 1.0).abs() < 1e-9);
    assert!(l.entities.iter().any(|e| e.common.layer == sheet::FRAME_LAYER));
    // a second sheet reuses the title block definition
    let mut b = sheet::SheetSpec::new("Blatt 2");
    b.paper = "A4".into();
    b.landscape = false;
    assert_eq!(sheet::new_sheet(&mut s, &b).unwrap(), 0.5);
    assert_eq!(sheet::next_name(&s), "Blatt 3");
}

#[test]
fn sheet_plots_and_survives_dxf() {
    let mut s = draft::demo_session();
    sheet::new_sheet(&mut s, &sheet::SheetSpec::new("Blatt 1")).unwrap();
    let pdf = draft::plot_layout(&s, "pdf", "Blatt 1", true).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    let dir = std::env::temp_dir().join(format!("solidwork-d2-sheet-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("blatt.dxf");
    draft::save_file(&mut s, &p).unwrap();
    let mut t = draft::new_session();
    draft::open_file(&mut t, &p).unwrap();
    assert!(sheet::sheets(&t).contains(&"Blatt 1".to_string()));
    let (_, fields) = sheet::title_fields(&t, "Blatt 1").unwrap();
    assert!(fields.iter().any(|(k, v)| k == "MASSSTAB" && v == "1:1"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn symbol_library_defines_and_places_blocks() {
    let lib = symbols::library();
    assert!(lib.len() >= 40, "{} symbols", lib.len());
    let mut names: Vec<&str> = lib.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), lib.len(), "symbol names are unique");
    let mut s = draft::new_session();
    for name in ["SW-GEWINDE-M8", "SW-MUTTER-M10", "SW-OBERFLAECHE-SPANEND", "SW-BEZUG-A"] {
        let before = s.doc().unwrap().model.len();
        symbols::ensure_block(&mut s, name).unwrap();
        // defining it leaves no loose objects behind
        assert_eq!(s.doc().unwrap().model.len(), before, "{name}");
        s.execute("insert", &json!({ "name": name, "at": [10.0, 20.0] })).unwrap();
    }
    assert_eq!(count(&s, |k| matches!(k, EntityKind::Insert(_))), 4);
    // defining twice is fine
    symbols::ensure_block(&mut s, "SW-GEWINDE-M8").unwrap();
    assert!(symbols::ensure_block(&mut s, "GIBT-ES-NICHT").is_err());
    assert_eq!(symbols::label("SW-MUTTER-M10"), "Sechskantmutter M10");
    // a user block shows up among the drawing's blocks
    let h = s.execute("circle", &json!({ "center": [0.0, 0.0], "radius": 2.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    s.execute("block", &json!({ "name": "MEIN-BLOCK", "base": [0.0, 0.0], "handles": [h] })).unwrap();
    assert_eq!(symbols::drawing_blocks(&s), vec!["MEIN-BLOCK".to_string()]);
}

#[test]
fn constraints_and_parameters_drive_geometry() {
    let mut s = draft::new_session();
    let h = s.execute("line", &json!({ "points": [[0.0, 0.0], [40.0, 3.0]] })).unwrap()["handles"][0].as_str().unwrap().to_string();
    s.execute("gchorizontal", &json!({ "h1": h })).unwrap();
    s.execute("dclinear", &json!({ "h1": h, "p1": "start", "p2": "end", "name": "laenge", "expr": "50" })).unwrap();
    let line = |s: &freo::draft::Session| {
        s.doc().unwrap().model.iter().find_map(|e| match &e.kind {
            EntityKind::Line(l) => Some((l.a, l.b)),
            _ => None,
        })
    };
    let (a, b) = line(&s).unwrap();
    assert!((a.y - b.y).abs() < 1e-6, "horizontal: {a:?} {b:?}");
    assert!(((b.x - a.x).abs() - 50.0).abs() < 1e-6, "length 50: {a:?} {b:?}");
    // the parameter drives it
    s.execute("parameters", &json!({ "name": "laenge", "expr": "2*30" })).unwrap();
    let (a, b) = line(&s).unwrap();
    assert!(((b.x - a.x).abs() - 60.0).abs() < 1e-6, "length 60: {a:?} {b:?}");
    let d = s.doc().unwrap();
    let rows = freo::draft::constraints::parameter_table(d);
    assert!(rows.iter().any(|r| r.name == "laenge" && r.value.is_some_and(|v| (v - 60.0).abs() < 1e-9)));
    let glyphs = freo::draft::constraints::glyphs(d);
    assert!(glyphs.iter().any(|g| g.kind == "Horizontal" && g.satisfied));
    assert!(glyphs.iter().any(|g| g.dimensional && g.name == "laenge"));
}

#[test]
fn drawing_exports_for_3d() {
    // the 2D→3D link writes the model space with WBLOCK; SolidWork's sketch import reads it
    let mut s = draft::demo_session();
    let dir = std::env::temp_dir().join(format!("solidwork-d2-3d-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("platte.dxf");
    let hs: Vec<String> = s.doc().unwrap().model.iter().map(|e| e.handle.hex()).collect();
    s.execute("wblock", &json!({ "path": p.to_string_lossy(), "handles": hs, "base": [0.0, 0.0] })).unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    let curves = freo::sketch::import2d::parse_dxf(&text).unwrap();
    // the plate outline (lines and arcs), 5 circles, centre lines, section …
    assert!(curves.len() >= 20, "{} curves", curves.len());
    let _ = std::fs::remove_dir_all(&dir);
}
