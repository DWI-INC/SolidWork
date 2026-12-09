//! Sheets (Blätter) for 2D-Konstruktion: a paper-space layout with a drawing frame after
//! ISO 5457, SolidWork's own title block (a block with attributes, so its fields stay
//! editable), and one viewport that shows the model at a standard scale.
//!
//! Everything is built through the engine's commands, so a new sheet is one undo step away and
//! is saved with the drawing as an ordinary DXF layout.

use crate::draft::doc::{EntityKind, Space};
use crate::draft::geom::{Bounds2, Vec2};
use crate::draft::Session;
use serde_json::{Value, json};

/// Name of the title block's block definition.
pub const TITLE_BLOCK: &str = "SW-SCHRIFTFELD";
/// Layer of the frame and the title block.
pub const FRAME_LAYER: &str = "RAHMEN";
/// Layer of sheet viewports (not plotted, so only the views appear on paper).
pub const VIEWPORT_LAYER: &str = "ANSICHTSFENSTER";
/// Title block size in mm.
pub const TITLE_W: f64 = 180.0;
pub const TITLE_H: f64 = 36.0;

/// The fields of the title block: (attribute tag, German label).
pub const FIELDS: &[(&str, &str)] = &[
    ("BENENNUNG", "Benennung"),
    ("ZNR", "Zeichnungsnummer"),
    ("WERKSTOFF", "Werkstoff"),
    ("FORMAT", "Format"),
    ("GEZ", "Gezeichnet"),
    ("DATUM", "Datum"),
    ("GEPR", "Geprüft"),
    ("MASSSTAB", "Maßstab"),
    ("BLATT", "Blatt"),
];

/// Title block cells in block coordinates: (x, y, width, height, tag, value text height).
const CELLS: &[(f64, f64, f64, f64, &str, f64)] = &[
    (0.0, 0.0, 40.0, 9.0, "GEZ", 2.5),
    (40.0, 0.0, 30.0, 9.0, "DATUM", 2.5),
    (70.0, 0.0, 40.0, 9.0, "GEPR", 2.5),
    (110.0, 0.0, 35.0, 9.0, "MASSSTAB", 3.5),
    (145.0, 0.0, 35.0, 9.0, "BLATT", 3.5),
    (0.0, 9.0, 110.0, 9.0, "WERKSTOFF", 3.5),
    (110.0, 9.0, 70.0, 9.0, "FORMAT", 3.5),
    (0.0, 18.0, 110.0, 18.0, "BENENNUNG", 5.0),
    (110.0, 18.0, 70.0, 18.0, "ZNR", 5.0),
];

/// What a new sheet looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetSpec {
    /// Layout name (unique in the drawing).
    pub name: String,
    /// Paper: "A4" … "A0".
    pub paper: String,
    pub landscape: bool,
    /// Paper mm per model unit; 0 = the largest standard scale at which the model fits.
    pub scale: f64,
    /// Draw the frame and title block.
    pub frame: bool,
    /// Title block values by tag (MASSSTAB and FORMAT are filled in when empty).
    pub fields: Vec<(String, String)>,
}

impl SheetSpec {
    pub fn new(name: &str) -> SheetSpec {
        SheetSpec { name: name.into(), paper: "A3".into(), landscape: true, scale: 0.0, frame: true, fields: Vec::new() }
    }
    fn field(&self, tag: &str) -> Option<&str> {
        self.fields.iter().find(|(t, _)| t == tag).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
    }
}

/// Standard scales (paper mm per model unit), largest first, after ISO 5455.
pub const STANDARD_SCALES: &[f64] = &[50.0, 20.0, 10.0, 5.0, 2.0, 1.0, 0.5, 0.2, 0.1, 0.05, 0.02, 0.01, 0.005, 0.002, 0.001];

/// "1:5", "2:1", "1:1".
pub fn scale_label(scale: f64) -> String {
    if scale <= 0.0 || !scale.is_finite() {
        return "–".into();
    }
    let fmt = |v: f64| crate::draft::de::num(v, 3);
    if scale >= 1.0 { format!("{}:1", fmt(scale)) } else { format!("1:{}", fmt(1.0 / scale)) }
}

/// The largest standard scale at which `ext` fits into `area` (with a small margin).
pub fn fit_scale(ext: Bounds2, area: Vec2) -> f64 {
    if ext.is_empty() || ext.width() <= 0.0 && ext.height() <= 0.0 {
        return 1.0;
    }
    let need = |s: f64| ext.width() * s <= area.x * 0.9 && ext.height() * s <= area.y * 0.9;
    STANDARD_SCALES.iter().copied().find(|s| need(*s)).unwrap_or(*STANDARD_SCALES.last().unwrap_or(&1.0))
}

/// The frame of a sheet of `size` (mm) after ISO 5457: the drawing area's border 20 mm from the
/// left (filing) edge and 10 mm from the others. Returns (left, bottom, right, top).
pub fn frame_rect(size: Vec2) -> (f64, f64, f64, f64) {
    (20.0, 10.0, size.x - 10.0, size.y - 10.0)
}

/// The area a sheet's viewport takes: inside the frame, above the title block.
pub fn view_area(size: Vec2, frame: bool) -> Bounds2 {
    if frame {
        let (l, b, r, t) = frame_rect(size);
        Bounds2::new(Vec2::new(l + 4.0, b + TITLE_H + 4.0), Vec2::new(r - 4.0, t - 4.0))
    } else {
        Bounds2::new(Vec2::new(10.0, 10.0), Vec2::new(size.x - 10.0, size.y - 10.0))
    }
}

fn run(s: &mut Session, id: &str, p: Value) -> Result<Value, String> {
    s.execute(id, &p).map_err(|e| format!("{id}: {e}"))
}

fn handles_of(v: &Value) -> Vec<String> {
    match (v.get("handle"), v.get("handles")) {
        (Some(Value::String(h)), _) => vec![h.clone()],
        (_, Some(Value::Array(a))) => a.iter().filter_map(|h| h.as_str().map(String::from)).collect(),
        _ => Vec::new(),
    }
}

fn ensure_layer(s: &mut Session, name: &str, color: i64, lw: f64, plot: bool) {
    let exists = s.doc().is_ok_and(|d| d.layers.iter().any(|l| l.name == name));
    if !exists {
        let _ = s.execute("layer.new", &json!({ "name": name, "color": color, "lineweight": lw }));
    }
    if !plot {
        let _ = s.execute("layer.set", &json!({ "name": name, "plot": false }));
    }
}

/// Define the title block (once per drawing): its lines, labels and one attribute per field,
/// drawn in the current space and turned into a block.
fn define_title_block(s: &mut Session) -> Result<(), String> {
    if s.doc().is_ok_and(|d| d.blocks.get(TITLE_BLOCK).is_some()) {
        return Ok(());
    }
    let mut hs: Vec<String> = Vec::new();
    let mut line = |s: &mut Session, pts: Value| -> Result<(), String> {
        hs.extend(handles_of(&run(s, "line", json!({ "points": pts }))?));
        Ok(())
    };
    line(s, json!([[0.0, 0.0], [TITLE_W, 0.0], [TITLE_W, TITLE_H], [0.0, TITLE_H], [0.0, 0.0]]))?;
    for y in [9.0, 18.0] {
        line(s, json!([[0.0, y], [TITLE_W, y]]))?;
    }
    for &(x, y, w, h, _, _) in CELLS {
        if x > 0.0 {
            line(s, json!([[x, y], [x, y + h]]))?;
        }
        let _ = w;
    }
    for &(x, y, _w, h, tag, th) in CELLS {
        let label = FIELDS.iter().find(|f| f.0 == tag).map_or(tag, |f| f.1);
        hs.extend(handles_of(&run(s, "text", json!({ "at": [x + 1.0, y + h - 2.6], "height": 1.8, "text": label }))?));
        hs.extend(handles_of(&run(
            s,
            "attdef",
            json!({ "tag": tag, "prompt": label, "default": "", "at": [x + 1.5, y + 1.6], "height": th }),
        )?));
    }
    run(s, "block", json!({ "name": TITLE_BLOCK, "base": [0.0, 0.0], "handles": hs, "keep": "delete", "description": "Schriftfeld (SolidWork)" }))?;
    Ok(())
}

/// Make a new sheet as `spec` says and switch to it. Returns the scale its view got.
pub fn new_sheet(s: &mut Session, spec: &SheetSpec) -> Result<f64, String> {
    crate::draft::install_io();
    let model_ext = s.doc().map(|d| d.extents(&Space::Model)).map_err(|e| e.to_string())?;
    let prev_layer = s.doc().map(|d| d.header.str("CLAYER", "0").to_string()).unwrap_or_else(|_| "0".into());
    run(s, "layout.new", json!({ "name": spec.name, "viewport": false }))?;
    drop_empty_default_layouts(s);
    run(s, "pagesetup", json!({ "layout": spec.name, "paper": spec.paper, "landscape": spec.landscape, "margins": [0.0, 0.0, 0.0, 0.0], "paperUnits": "mm" }))?;
    run(s, "layout.set", json!({ "name": spec.name }))?;
    let size = s
        .doc()
        .ok()
        .and_then(|d| crate::draft::render::paper::sheet(d, &spec.name))
        .map(|sh| sh.size)
        .unwrap_or(Vec2::new(420.0, 297.0));
    let area = view_area(size, spec.frame);
    let scale = if spec.scale > 0.0 { spec.scale } else { fit_scale(model_ext, Vec2::new(area.width(), area.height())) };

    if spec.frame {
        ensure_layer(s, FRAME_LAYER, 7, 0.5, true);
        let _ = s.execute("layer.current", &json!({ "name": FRAME_LAYER }));
        let (l, b, r, t) = frame_rect(size);
        run(s, "line", json!({ "points": [[l, b], [r, b], [r, t], [l, t]], "closed": true }))?;
        // centring marks (ISO 5457): from the trimmed edge 5 mm into the frame, on each side's middle
        let (cx, cy) = (size.x / 2.0 + 5.0, size.y / 2.0);
        for pts in [
            [[cx, 0.0], [cx, b + 5.0]],
            [[cx, size.y], [cx, t - 5.0]],
            [[0.0, cy], [l + 5.0, cy]],
            [[size.x, cy], [r - 5.0, cy]],
        ] {
            run(s, "line", json!({ "points": pts }))?;
        }
        define_title_block(s)?;
        let mut attribs = serde_json::Map::new();
        for (tag, _) in FIELDS {
            let v = match *tag {
                "MASSSTAB" => spec.field(tag).map_or_else(|| scale_label(scale), String::from),
                "FORMAT" => spec.field(tag).map_or_else(|| spec.paper.clone(), String::from),
                "BLATT" => spec.field(tag).map_or_else(|| "1 / 1".into(), String::from),
                _ => spec.field(tag).unwrap_or("").to_string(),
            };
            attribs.insert((*tag).into(), Value::String(v));
        }
        run(s, "insert", json!({ "name": TITLE_BLOCK, "at": [r - TITLE_W, b], "attribs": attribs }))?;
    }

    ensure_layer(s, VIEWPORT_LAYER, 8, 0.18, false);
    let _ = s.execute("layer.current", &json!({ "name": VIEWPORT_LAYER }));
    let v = run(s, "mview", json!({ "p1": [area.min.x, area.min.y], "p2": [area.max.x, area.max.y] }))?;
    let center = if model_ext.is_empty() { Vec2::ZERO } else { model_ext.center() };
    for h in v.get("viewports").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        run(s, "viewport.set", json!({ "handle": h, "scale": scale, "center": [center.x, center.y] }))?;
    }
    let _ = s.execute("layer.current", &json!({ "name": prev_layer }));
    let _ = s.execute("ai_deselect", &json!({}));
    Ok(scale)
}

/// The sheets of the drawing (paper-space layouts), in tab order.
pub fn sheets(s: &Session) -> Vec<String> {
    let Ok(d) = s.doc() else { return Vec::new() };
    // the empty default layouts a new drawing starts with are not shown as sheets
    let mut ls: Vec<_> = d.layouts.iter().filter(|l| !is_empty_default(l)).map(|l| (l.tab_order, l.name.clone())).collect();
    ls.sort();
    ls.into_iter().map(|(_, n)| n).collect()
}

/// A free sheet name: "Blatt 1", "Blatt 2", …
pub fn next_name(s: &Session) -> String {
    let have = sheets(s);
    (1..).map(|i| format!("Blatt {i}")).find(|n| !have.iter().any(|h| h.eq_ignore_ascii_case(n))).unwrap_or_default()
}

fn is_empty_default(l: &crate::draft::doc::Layout) -> bool {
    l.name.starts_with("Layout") && l.entities.iter().all(|e| matches!(&e.kind, EntityKind::Viewport(v) if v.id == 1))
}

/// Remove the layouts a new drawing starts with (Layout1, Layout2) while they are empty, so a
/// drawing shows only the sheets made in it.
pub fn drop_empty_default_layouts(s: &mut Session) {
    let empty: Vec<String> = s
        .doc()
        .map(|d| {
            d.layouts
                .iter()
                .filter(|l| is_empty_default(l))
                .map(|l| l.name.clone())
                .collect()
        })
        .unwrap_or_default();
    for n in empty {
        let _ = s.execute("layout.delete", &json!({ "name": n }));
    }
}

/// The title block reference on sheet `layout`, with its field values.
pub fn title_fields(s: &Session, layout: &str) -> Option<(String, Vec<(String, String)>)> {
    let d = s.doc().ok()?;
    let l = d.layouts.iter().find(|l| l.name == layout)?;
    l.entities.iter().find_map(|e| match &e.kind {
        EntityKind::Insert(i) if i.block.eq_ignore_ascii_case(TITLE_BLOCK) => {
            Some((e.handle.hex(), i.attribs.iter().map(|a| (a.tag.clone(), a.text.value.clone())).collect()))
        }
        _ => None,
    })
}

/// Change title block fields: `values` by tag.
pub fn set_title_fields(s: &mut Session, handle: &str, values: &[(String, String)]) -> Result<(), String> {
    let mut m = serde_json::Map::new();
    for (k, v) in values {
        m.insert(k.clone(), Value::String(v.clone()));
    }
    run(s, "attedit", json!({ "handle": handle, "values": m })).map(|_| ())
}
