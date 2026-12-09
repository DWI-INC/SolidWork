//! SolidWork's drafting symbol library for 2D-Konstruktion: symbols drawn from their standard
//! proportions (no artwork taken from anywhere), defined in a drawing as blocks on first use and
//! placed with INSERT. Sizes are in drawing units (mm) at 1:1.
//!
//! Hexagon nut and socket screw sizes are the nominal across-flats and head diameters of the
//! ISO metric series (ISO 4032, ISO 4762); thread representations follow ISO 6410 (the minor
//! diameter as a ¾ circle).

use crate::draft::Session;
use serde_json::{Value, json};

/// One shape of a symbol, in symbol coordinates (insertion point at the origin).
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Line(Vec<[f64; 2]>, bool),
    Circle([f64; 2], f64),
    /// Centre, radius, start and end angle in degrees (counter-clockwise).
    Arc([f64; 2], f64, f64, f64),
    Text([f64; 2], f64, String),
    /// A solid filled triangle.
    Fill([[f64; 2]; 3]),
}

/// A library symbol: block name, German label, group, shapes.
#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub label: String,
    pub group: &'static str,
    pub shapes: Vec<Shape>,
}

/// Metric thread sizes with (pitch-free) nominal and minor diameter (coarse thread),
/// nut across-flats (ISO 4032) and socket head diameter (ISO 4762).
const METRIC: &[(&str, f64, f64, f64, f64)] = &[
    ("M3", 3.0, 2.387, 5.5, 5.5),
    ("M4", 4.0, 3.141, 7.0, 7.0),
    ("M5", 5.0, 4.019, 8.0, 8.5),
    ("M6", 6.0, 4.773, 10.0, 10.0),
    ("M8", 8.0, 6.466, 13.0, 13.0),
    ("M10", 10.0, 8.160, 16.0, 16.0),
    ("M12", 12.0, 9.853, 18.0, 18.0),
    ("M16", 16.0, 13.546, 24.0, 24.0),
    ("M20", 20.0, 16.933, 30.0, 30.0),
];

fn cross(r: f64) -> Vec<Shape> {
    vec![Shape::Line(vec![[-r, 0.0], [r, 0.0]], false), Shape::Line(vec![[0.0, -r], [0.0, r]], false)]
}

fn hexagon(across_flats: f64) -> Shape {
    let r = across_flats / 3f64.sqrt();
    Shape::Line((0..6).map(|i| f64::from(i).mul_add(60.0, 0.0).to_radians()).map(|a| [r * a.cos(), r * a.sin()]).collect(), true)
}

/// Every symbol of the library.
pub fn library() -> Vec<Symbol> {
    let mut out = Vec::new();
    let sym = |name: &str, label: &str, group: &'static str, shapes: Vec<Shape>| Symbol { name: name.into(), label: label.into(), group, shapes };

    // Surface texture (ISO 1302 basic symbols): the 60° check mark for h = 3.5 mm text.
    let h = 5.0;
    let tick = |extra: Vec<Shape>| {
        let mut v = vec![Shape::Line(vec![[-h * 0.577, h], [0.0, 0.0], [h * 1.155, h * 2.0]], false)];
        v.extend(extra);
        v
    };
    out.push(sym("SW-OBERFLAECHE", "Oberfläche (beliebig)", "Oberflächen", tick(vec![])));
    out.push(sym(
        "SW-OBERFLAECHE-SPANEND",
        "Oberfläche materialabtrennend",
        "Oberflächen",
        tick(vec![Shape::Line(vec![[-h * 0.577, h], [h * 0.577, h]], false)]),
    ));
    out.push(sym("SW-OBERFLAECHE-OHNE", "Oberfläche ohne Materialabtrag", "Oberflächen", tick(vec![Shape::Circle([0.0, h * 0.42], h * 0.36)])));
    out.push(sym(
        "SW-RAUHEIT-RA",
        "Rauheit Ra 3,2",
        "Oberflächen",
        tick(vec![
            Shape::Line(vec![[-h * 0.577, h], [h * 0.577, h]], false),
            Shape::Line(vec![[h * 1.155, h * 2.0], [h * 4.2, h * 2.0]], false),
            Shape::Text([h * 1.2, h * 2.0 + 1.0], 3.5, "Ra 3,2".into()),
        ]),
    ));

    // Datum feature (ISO 5459): a filled triangle on a leader with a framed letter.
    out.push(sym(
        "SW-BEZUG-A",
        "Bezug A",
        "Form und Lage",
        vec![
            Shape::Fill([[-3.0, 0.0], [3.0, 0.0], [0.0, 5.2]]),
            Shape::Line(vec![[0.0, 5.2], [0.0, 10.0]], false),
            Shape::Line(vec![[-4.0, 10.0], [4.0, 10.0], [4.0, 18.0], [-4.0, 18.0]], true),
            Shape::Text([-1.6, 12.2], 3.5, "A".into()),
        ],
    ));
    // Section line ends with view arrows (ISO 128-44): a thick stroke with an arrow and letter.
    for (n, l) in [("A", "Schnittpfeil A"), ("B", "Schnittpfeil B")] {
        out.push(sym(
            &format!("SW-SCHNITT-{n}"),
            l,
            "Schnitte und Ansichten",
            vec![
                Shape::Line(vec![[0.0, 0.0], [0.0, 8.0]], false),
                Shape::Line(vec![[0.0, 4.0], [10.0, 4.0]], false),
                Shape::Fill([[10.0, 2.5], [10.0, 5.5], [14.0, 4.0]]),
                Shape::Text([4.0, 6.0], 5.0, n.into()),
            ],
        ));
    }
    out.push(sym(
        "SW-ANSICHT",
        "Ansichtspfeil",
        "Schnitte und Ansichten",
        vec![Shape::Line(vec![[0.0, 0.0], [12.0, 0.0]], false), Shape::Fill([[12.0, -1.5], [12.0, 1.5], [16.0, 0.0]])],
    ));
    out.push(sym(
        "SW-MITTE",
        "Mittelpunktkreuz",
        "Schnitte und Ansichten",
        vec![Shape::Line(vec![[-6.0, 0.0], [6.0, 0.0]], false), Shape::Line(vec![[0.0, -6.0], [0.0, 6.0]], false)],
    ));

    // Holes, threads, nuts and socket screws seen from the top, per metric size.
    for &(m, d, d1, s_nut, dk) in METRIC {
        let r = d / 2.0;
        let mut thread = vec![Shape::Arc([0.0, 0.0], d1 / 2.0, 0.0, 270.0), Shape::Circle([0.0, 0.0], r)];
        thread.extend(cross(r + 2.0));
        out.push(sym(&format!("SW-GEWINDE-{m}"), &format!("Gewindebohrung {m}"), "Gewinde und Bohrungen", thread));
        let mut hole = vec![Shape::Circle([0.0, 0.0], r * 1.1)];
        hole.extend(cross(r * 1.1 + 2.0));
        out.push(sym(&format!("SW-DURCHGANG-{m}"), &format!("Durchgangsbohrung {m} (mittel)"), "Gewinde und Bohrungen", hole));
        let mut nut = vec![hexagon(s_nut), Shape::Circle([0.0, 0.0], s_nut / 2.0 * 0.95), Shape::Circle([0.0, 0.0], r), Shape::Arc([0.0, 0.0], d1 / 2.0, 0.0, 270.0)];
        nut.extend(cross(s_nut / 2.0 + 2.0));
        out.push(sym(&format!("SW-MUTTER-{m}"), &format!("Sechskantmutter {m}"), "Schrauben und Muttern", nut));
        let socket = (d * 0.5).max(1.5);
        let mut screw = vec![Shape::Circle([0.0, 0.0], dk / 2.0), hexagon(socket)];
        screw.extend(cross(dk / 2.0 + 2.0));
        out.push(sym(&format!("SW-ZYLSCHRAUBE-{m}"), &format!("Zylinderschraube {m} (Draufsicht)"), "Schrauben und Muttern", screw));
    }
    out
}

/// The German label of a library symbol (or the block name for other blocks).
pub fn label(name: &str) -> String {
    library().into_iter().find(|s| s.name == name).map_or_else(|| name.to_string(), |s| s.label)
}

fn handles_of(v: &Value) -> Vec<String> {
    match (v.get("handle"), v.get("handles")) {
        (Some(Value::String(h)), _) => vec![h.clone()],
        (_, Some(Value::Array(a))) => a.iter().filter_map(|h| h.as_str().map(String::from)).collect(),
        _ => Vec::new(),
    }
}

/// Make sure block `name` exists: a library symbol is defined from its shapes the first time.
/// Other names must already be blocks of the drawing.
pub fn ensure_block(s: &mut Session, name: &str) -> Result<(), String> {
    if s.doc().is_ok_and(|d| d.blocks.get(name).is_some()) {
        return Ok(());
    }
    let sym = library().into_iter().find(|x| x.name == name).ok_or_else(|| format!("Block „{name}“ gibt es nicht"))?;
    let mut hs = Vec::new();
    let mut run = |s: &mut Session, id: &str, p: Value| -> Result<(), String> {
        let v = s.execute(id, &p).map_err(|e| format!("{id}: {e}"))?;
        hs.extend(handles_of(&v));
        Ok(())
    };
    for sh in &sym.shapes {
        match sh {
            Shape::Line(pts, closed) => run(s, "line", json!({ "points": pts, "closed": closed }))?,
            Shape::Circle(c, r) => run(s, "circle", json!({ "center": c, "radius": r }))?,
            Shape::Arc(c, r, a0, a1) => {
                run(s, "arc", json!({ "center": c, "radius": r, "start": a0, "end": a1 }))?;
            }
            Shape::Text(at, h, t) => run(s, "text", json!({ "at": at, "height": h, "text": t }))?,
            Shape::Fill(tri) => run(s, "solid", json!({ "points": [tri[0], tri[1], tri[2]] }))?,
        }
    }
    s.execute("block", &json!({ "name": name, "base": [0.0, 0.0], "handles": hs, "keep": "delete", "description": sym.label }))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The drawing's own (named, non-anonymous, non-library) blocks the user can place.
pub fn drawing_blocks(s: &Session) -> Vec<String> {
    let Ok(d) = s.doc() else { return Vec::new() };
    let mut v: Vec<String> = d
        .blocks
        .values()
        .map(|b| b.name.clone())
        .filter(|n| !n.starts_with('*') && !n.starts_with("SW-") && !n.eq_ignore_ascii_case(crate::draft::sheet::TITLE_BLOCK))
        .collect();
    v.sort();
    v
}
