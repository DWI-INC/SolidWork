//! 2D-Konstruktion: SolidWork's 2D drafting module, driven by the CADCraft engine
//! (vendor/cadcraft, MIT OR Apache-2.0; see vendor/cadcraft/NOTICE). This module is the thin
//! layer between SolidWork and that engine: file hooks, German command names and prompts, the
//! paper sizes and scales the plot dialog offers, and SolidWork's sample drawing.

pub mod de;
pub mod sheet;
pub mod symbols;

use std::path::Path;

pub use cadcraft_color as color;
pub use cadcraft_constraints as constraints;
pub use cadcraft_doc as doc;
pub use cadcraft_engine as engine;
pub use cadcraft_geom as geom;
pub use cadcraft_render as render;

pub use cadcraft_engine::{Input, Prompt, Session};
pub use cadcraft_geom::Vec2;
use serde_json::{json, Value};

/// The file types the module opens.
pub const OPEN_EXT: &[&str] = &["dxf", "svg"];
/// The file type drawings are saved in.
pub const SAVE_EXT: &str = "dxf";

/// Install the engine's file hooks once: DXF (and SVG import) through cadcraft-io, PDF/PNG/SVG
/// plots through its plotter. DWG is not offered (see vendor/cadcraft/NOTICE).
pub fn install_io() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        use cadcraft_engine::cmd::file;
        file::set_io(file::IoHooks {
            read: |b, name| cadcraft_io::read(b, name).map_err(|e| e.to_string()),
            write: |d, name| cadcraft_io::write(d, name).map_err(|e| e.to_string()),
            plot: Some(|d, space, opts| cadcraft_io::plotter::plot(d, space, opts).map_err(|e| e.to_string())),
        });
        file::set_noted_io(file::NotedIo {
            write: |d, name| cadcraft_io::write_framed_noted(d, name, None).map_err(|e| e.to_string()),
            plot: |d, space, opts| cadcraft_io::plotter::plot_noted(d, space, opts).map_err(|e| e.to_string()),
        });
        file::set_image_decoder(|b| cadcraft_io::raster::decode(b).map_err(|e| e.to_string()));
        file::set_write_as(|d, name, o| cadcraft_io::write_with(d, name, &cadcraft_io::SaveOptions { version: o.version, binary: o.binary }).map_err(|e| e.to_string()));
        file::set_entity_codec(file::EntityCodec { groups: cadcraft_io::entity_groups, entity: cadcraft_io::entity_from_groups });
        file::set_entity_sub_record(cadcraft_io::entity_sub_record);
        file::set_object_records(cadcraft_io::object_records);
        file::set_proxies_lost(cadcraft_io::proxies_lost);
    });
}

/// A session with one new metric drawing.
pub fn new_session() -> Session {
    install_io();
    let mut s = Session::new();
    s.new_drawing(true);
    s
}

/// Whether SolidWork opens `name` in 2D-Konstruktion from its own file dialog.
pub fn is_draft_file(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    OPEN_EXT.iter().any(|e| l.ends_with(&format!(".{e}")))
}

/// Replace the session's drawing with a new empty one called `title`.
pub fn new_drawing(s: &mut Session, title: &str) {
    install_io();
    let _ = s.execute("closeall", &json!({}));
    s.new_drawing(true);
    if let Some(st) = s.docs.get_mut(s.active) {
        st.title = title.to_string();
    }
}

/// Replace the session's drawing with the file at `p` (DXF or SVG).
pub fn open_file(s: &mut Session, p: &Path) -> Result<(), String> {
    install_io();
    let bytes = std::fs::read(p).map_err(|e| e.to_string())?;
    let d = cadcraft_io::read(&bytes, p).map_err(|e| e.to_string())?;
    let _ = s.execute("closeall", &json!({}));
    let title = p.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    s.open_drawing(d, &title, Some(p.to_string_lossy().to_string()));
    Ok(())
}

/// Save the drawing to `p` (the extension decides the format; DXF normally) and make it the
/// drawing's file.
pub fn save_file(s: &mut Session, p: &Path) -> Result<(), String> {
    install_io();
    s.execute("saveas", &json!({ "path": p.to_string_lossy() })).map(|_| ()).map_err(|e| e.to_string())
}

/// The drawing's title (its file name, or the name it was made with).
pub fn title(s: &Session) -> String {
    s.state().map(|st| st.title.clone()).unwrap_or_default()
}

/// Whether the drawing has changes that are not saved.
pub fn dirty(s: &Session) -> bool {
    s.state().is_ok_and(|st| st.is_dirty())
}

/// Paper sizes the plot dialog offers: (label, engine paper name).
pub const PAPERS: &[(&str, &str)] = &[("A4", "A4"), ("A3", "A3"), ("A2", "A2"), ("A1", "A1"), ("A0", "A0")];

/// Paper size in mm, long side first.
pub fn paper_mm(name: &str) -> (f64, f64) {
    let (w, h) = render::paper::paper_size(name).map(|p| (p.width_mm, p.height_mm)).unwrap_or((297.0, 210.0));
    (w.max(h), w.min(h))
}

/// Scales the plot dialog offers: (label, paper mm per drawing unit; 0 = fit to the sheet).
pub const SCALES: &[(&str, f64)] =
    &[("Einpassen", 0.0), ("1:1", 1.0), ("1:2", 0.5), ("1:5", 0.2), ("1:10", 0.1), ("1:20", 0.05), ("1:50", 0.02), ("1:100", 0.01), ("2:1", 2.0), ("5:1", 5.0)];

/// Plot the model space to `output` ("pdf", "png" or "svg") on paper `paper`.
pub fn plot(s: &Session, output: &str, paper: &str, landscape: bool, scale: f64, lineweights: bool) -> Result<Vec<u8>, String> {
    install_io();
    let d = s.doc().map_err(|e| e.to_string())?;
    let mut o = json!({ "output": output, "paper": paper, "landscape": landscape, "lineweights": lineweights, "resolution": 200.0 });
    if scale > 0.0 {
        o["fit"] = Value::Bool(false);
        o["scale"] = json!(scale);
    } else {
        o["fit"] = Value::Bool(true);
    }
    cadcraft_io::plotter::plot(d, &doc::Space::Model, &o).map_err(|e| e.to_string())
}

/// Plot sheet `layout` as it is laid out (its paper, its viewports, 1:1) to `output`.
pub fn plot_layout(s: &Session, output: &str, layout: &str, lineweights: bool) -> Result<Vec<u8>, String> {
    install_io();
    let d = s.doc().map_err(|e| e.to_string())?;
    let o = json!({ "output": output, "lineweights": lineweights, "resolution": 200.0 });
    cadcraft_io::plotter::plot(d, &doc::Space::Paper(layout.to_string()), &o).map_err(|e| e.to_string())
}

/// SolidWork's sample drawing: a connection plate 120 × 80 with rounded corners, four holes,
/// a centre bore, centre lines, a hatched section and dimensions, drawn through the engine's
/// commands.
pub fn demo_session() -> Session {
    let mut s = new_session();
    if let Some(st) = s.docs.get_mut(s.active) {
        st.title = "ANSCHLUSSPLATTE".into();
    }
    let mut fails = Vec::new();
    let mut run = |s: &mut Session, id: &str, p: Value| {
        if let Err(e) = s.execute(id, &p) {
            fails.push(format!("{id}: {e}"));
        }
    };
    // The dashed linetypes the layers use come from the engine's standard library.
    for lt in ["HIDDEN", "CENTER"] {
        run(&mut s, "linetype", json!({ "load": lt }));
    }
    for (name, color, lt, lw) in [
        ("KONTUR", 7, "Continuous", 0.5),
        ("VERDECKT", 4, "HIDDEN", 0.25),
        ("MITTELLINIE", 6, "CENTER", 0.18),
        ("SCHRAFFUR", 8, "Continuous", 0.18),
        ("BEMASSUNG", 1, "Continuous", 0.18),
        ("TEXT", 3, "Continuous", 0.25),
    ] {
        run(&mut s, "layer.new", json!({ "name": name, "color": color, "linetype": lt, "lineweight": lw }));
    }
    let layer = |s: &mut Session, n: &str| {
        let _ = s.execute("layer.current", &json!({ "name": n }));
    };
    layer(&mut s, "KONTUR");
    // The plate: 120 × 80 with R8 corners (a bulged polyline), four Ø10 holes and the Ø40 bore.
    let k = std::f64::consts::FRAC_PI_8.tan();
    let r = 8.0;
    let v = |x: f64, y: f64, b: f64| json!({ "p": [x, y], "bulge": b });
    run(
        &mut s,
        "pline",
        json!({ "vertices": [
            v(r, 0.0, 0.0), v(120.0 - r, 0.0, k), v(120.0, r, 0.0), v(120.0, 80.0 - r, k),
            v(120.0 - r, 80.0, 0.0), v(r, 80.0, k), v(0.0, 80.0 - r, 0.0), v(0.0, r, k)
        ], "closed": true }),
    );
    let holes = [[12.0, 12.0], [108.0, 12.0], [108.0, 68.0], [12.0, 68.0]];
    for c in holes {
        run(&mut s, "circle", json!({ "center": c, "radius": 5.0 }));
    }
    run(&mut s, "circle", json!({ "center": [60.0, 40.0], "radius": 20.0 }));
    // Section A–A to the right: the plate is 12 thick, the bore cut through.
    run(&mut s, "line", json!({ "points": [[160.0, 0.0], [172.0, 0.0], [172.0, 80.0], [160.0, 80.0]], "closed": true }));
    for y in [20.0, 60.0] {
        run(&mut s, "line", json!({ "points": [[160.0, y], [172.0, y]] }));
    }
    layer(&mut s, "SCHRAFFUR");
    run(&mut s, "hatch", json!({ "points": [[166.0, 10.0], [166.0, 70.0]], "pattern": "ANSI31", "scale": 1.0 }));
    layer(&mut s, "VERDECKT");
    for y in [7.0, 17.0, 63.0, 73.0] {
        run(&mut s, "line", json!({ "points": [[160.0, y], [172.0, y]] }));
    }
    layer(&mut s, "MITTELLINIE");
    run(&mut s, "line", json!({ "points": [[-6.0, 40.0], [126.0, 40.0]] }));
    run(&mut s, "line", json!({ "points": [[60.0, -6.0], [60.0, 86.0]] }));
    run(&mut s, "line", json!({ "points": [[154.0, 40.0], [178.0, 40.0]] }));
    for c in holes {
        run(&mut s, "line", json!({ "points": [[c[0] - 8.0, c[1]], [c[0] + 8.0, c[1]]] }));
        run(&mut s, "line", json!({ "points": [[c[0], c[1] - 8.0], [c[0], c[1] + 8.0]] }));
    }
    layer(&mut s, "BEMASSUNG");
    run(&mut s, "dimlinear", json!({ "p1": [0.0, 0.0], "p2": [120.0, 0.0], "at": [60.0, -16.0] }));
    run(&mut s, "dimlinear", json!({ "p1": [0.0, 0.0], "p2": [0.0, 80.0], "at": [-16.0, 40.0] }));
    run(&mut s, "dimlinear", json!({ "p1": [12.0, 68.0], "p2": [108.0, 68.0], "at": [60.0, 92.0] }));
    run(&mut s, "dimlinear", json!({ "p1": [160.0, 80.0], "p2": [172.0, 80.0], "at": [166.0, 92.0] }));
    layer(&mut s, "TEXT");
    run(&mut s, "text", json!({ "at": [154.0, -16.0], "height": 3.5, "text": "SCHNITT A-A" }));
    run(&mut s, "text", json!({ "at": [0.0, -32.0], "height": 5.0, "text": "ANSCHLUSSPLATTE  S235  t = 12" }));
    layer(&mut s, "KONTUR");
    let _ = s.execute("ai_deselect", &json!({}));
    for f in &fails {
        s.echo(format!("Beispiel: {f}"));
    }
    s
}
