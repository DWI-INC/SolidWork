//! German texts for 2D-Konstruktion: the commands SolidWork offers under German names, and the
//! engine's prompts and options as shown on the command line. Written for SolidWork; the engine
//! itself keeps speaking English, so typed German options are mapped back before they reach it.

/// German command names (typed on the command line) → engine command ids.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    // (German name, engine id, label shown in lists)
    ("LINIE", "line", "Linie"),
    ("PLINIE", "pline", "Polylinie"),
    ("KREIS", "circle", "Kreis"),
    ("BOGEN", "arc", "Bogen"),
    ("RECHTECK", "rectang", "Rechteck"),
    ("POLYGON", "polygon", "Polygon"),
    ("ELLIPSE", "ellipse", "Ellipse"),
    ("SPLINE", "spline", "Spline"),
    ("PUNKT", "point", "Punkt"),
    ("KLINIE", "xline", "Konstruktionslinie"),
    ("STRAHL", "ray", "Strahl"),
    ("RING", "donut", "Ring"),
    ("SCHRAFF", "hatch", "Schraffur"),
    ("TEXT", "text", "Text"),
    ("MTEXT", "mtext", "Absatztext"),
    ("LOESCHEN", "erase", "Löschen"),
    ("LÖSCHEN", "erase", "Löschen"),
    ("SCHIEBEN", "move", "Schieben"),
    ("KOPIEREN", "copy", "Kopieren"),
    ("DREHEN", "rotate", "Drehen"),
    ("VARIA", "scale", "Skalieren"),
    ("SKALIEREN", "scale", "Skalieren"),
    ("SPIEGELN", "mirror", "Spiegeln"),
    ("STRECKEN", "stretch", "Strecken"),
    ("VERSETZ", "offset", "Versetzen"),
    ("STUTZEN", "trim", "Stutzen"),
    ("DEHNEN", "extend", "Dehnen"),
    ("ABRUNDEN", "fillet", "Abrunden"),
    ("FASE", "chamfer", "Fase"),
    ("URSPRUNG", "explode", "Zerlegen"),
    ("ZERLEGEN", "explode", "Zerlegen"),
    ("BRUCH", "break", "Brechen"),
    ("VERBINDEN", "join", "Verbinden"),
    ("REIHE", "array", "Reihe"),
    ("LAENGE", "lengthen", "Länge ändern"),
    ("BEMLINEAR", "dimlinear", "Lineare Bemaßung"),
    ("BEMAUSG", "dimaligned", "Ausgerichtete Bemaßung"),
    ("BEMRADIUS", "dimradius", "Radiusbemaßung"),
    ("BEMDURCHM", "dimdiameter", "Durchmesserbemaßung"),
    ("BEMWINKEL", "dimangular", "Winkelbemaßung"),
    ("BEMWEITER", "dimcontinue", "Kettenbemaßung"),
    ("BEMBASIS", "dimbaseline", "Basislinienbemaßung"),
    ("FUEHRUNG", "mleader", "Hinweislinie"),
    ("MITTELLINIE", "centerline", "Mittellinie"),
    ("MITTELPUNKT", "centermark", "Mittelpunktmarke"),
    ("ABSTAND", "dist", "Abstand messen"),
    ("FLAECHE", "area", "Fläche messen"),
    ("LISTE", "list", "Auflisten"),
    ("BLOCK", "block", "Block erstellen"),
    ("EINFUEGE", "insert", "Block einfügen"),
    ("ALLES", "selectall", "Alles wählen"),
    ("ZURUECK", "undo", "Zurück"),
    ("Z", "undo", "Zurück"),
    ("WIEDERH", "redo", "Wiederherstellen"),
    ("ZOOM", "zoom", "Zoom"),
    ("PAN", "pan", "Pan"),
    ("REGEN", "regen", "Regenerieren"),
    ("EIGENSCHAFTEN", "properties", "Eigenschaften"),
    ("EIGANPASS", "matchprop", "Eigenschaften übertragen"),
];

/// The engine command for a typed command name: a German name, else the text as typed (the
/// engine's own names and short aliases such as `L`, `C`, `TR` keep working).
pub fn command(typed: &str) -> String {
    let t = typed.trim();
    let up = t.to_uppercase();
    COMMANDS.iter().find(|(de, _, _)| *de == up).map_or_else(|| t.to_string(), |(_, id, _)| (*id).to_string())
}

/// The German label of an engine command id, if SolidWork names it.
pub fn command_label(id: &str) -> Option<&'static str> {
    COMMANDS.iter().find(|(_, i, _)| *i == id).map(|(_, _, l)| *l)
}

/// German name → command id pairs whose German name starts with `prefix` (for completion).
pub fn complete(prefix: &str) -> Vec<(&'static str, &'static str)> {
    let up = prefix.trim().to_uppercase();
    if up.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(&str, &str)> = COMMANDS.iter().filter(|(de, _, _)| de.starts_with(&up) && de.len() > 1).map(|(de, _, l)| (*de, *l)).collect();
    out.dedup_by_key(|(_, l)| *l);
    out
}

/// Prompt messages, English (as the engine asks) → German.
const PROMPTS: &[(&str, &str)] = &[
    ("Command", "Befehl"),
    ("Specify first point", "Ersten Punkt angeben"),
    ("Specify next point", "Nächsten Punkt angeben"),
    ("Enter next point", "Nächsten Punkt eingeben"),
    ("Specify second point", "Zweiten Punkt angeben"),
    ("Specify third point", "Dritten Punkt angeben"),
    ("Specify base point", "Basispunkt angeben"),
    ("Specify start point", "Startpunkt angeben"),
    ("Specify start point of polyline", "Startpunkt der Polylinie angeben"),
    ("Specify endpoint of line", "Endpunkt der Linie angeben"),
    ("Specify length of line", "Länge der Linie angeben"),
    ("Specify a point", "Punkt angeben"),
    ("Specify point", "Punkt angeben"),
    ("Select objects", "Objekte wählen"),
    ("Select objects or", "Objekte wählen oder"),
    ("Select object", "Objekt wählen"),
    ("Select first object", "Erstes Objekt wählen"),
    ("Select second object", "Zweites Objekt wählen"),
    ("Select first line", "Erste Linie wählen"),
    ("Select second line", "Zweite Linie wählen"),
    ("Select polyline", "Polylinie wählen"),
    ("Select arc or circle", "Bogen oder Kreis wählen"),
    ("Select arc, circle, line", "Bogen, Kreis oder Linie wählen"),
    ("Select hatch object", "Schraffur wählen"),
    ("Select dimension", "Bemaßung wählen"),
    ("Select base dimension", "Basisbemaßung wählen"),
    ("Select continued dimension", "Fortzusetzende Bemaßung wählen"),
    ("Select point", "Punkt wählen"),
    ("Select second point", "Zweiten Punkt wählen"),
    ("Select object to trim or shift-select to extend", "Zu stutzendes Objekt wählen (Umschalt: dehnen)"),
    ("Select object to extend or shift-select to trim", "Zu dehnendes Objekt wählen (Umschalt: stutzen)"),
    ("Select object to offset", "Zu versetzendes Objekt wählen"),
    ("Select object to offset or", "Zu versetzendes Objekt wählen oder"),
    ("Select cutting edges", "Schnittkanten wählen"),
    ("Select boundary edges", "Grenzkanten wählen"),
    ("Select at least two objects to join.", "Mindestens zwei Objekte zum Verbinden wählen."),
    ("Enter an option", "Option wählen"),
    ("Enter option", "Option wählen"),
    ("Enter value", "Wert eingeben"),
    ("Enter Yes or No.", "Ja oder Nein eingeben."),
    ("Specify opposite corner", "Gegenüberliegende Ecke angeben"),
    ("Specify first corner", "Erste Ecke angeben"),
    ("Specify first corner point", "Ersten Eckpunkt angeben"),
    ("Specify other corner point", "Anderen Eckpunkt angeben"),
    ("Specify center point for rectangle", "Mittelpunkt des Rechtecks angeben"),
    ("Specify length for rectangles", "Länge der Rechtecke angeben"),
    ("Specify width for rectangles", "Breite der Rechtecke angeben"),
    ("Specify fillet radius for rectangles", "Rundungsradius der Rechtecke angeben"),
    ("Specify first chamfer distance for rectangles", "Ersten Fasenabstand der Rechtecke angeben"),
    ("Specify second chamfer distance for rectangles", "Zweiten Fasenabstand der Rechtecke angeben"),
    ("Specify rotation angle", "Drehwinkel angeben"),
    ("Specify reference angle", "Bezugswinkel angeben"),
    ("Specify the reference angle", "Bezugswinkel angeben"),
    ("Specify new angle", "Neuen Winkel angeben"),
    ("Specify the new angle", "Neuen Winkel angeben"),
    ("Specify center point for circle", "Mittelpunkt des Kreises angeben"),
    ("Specify radius of circle", "Radius des Kreises angeben"),
    ("Specify diameter of circle", "Durchmesser des Kreises angeben"),
    ("Specify first point on circle", "Ersten Punkt auf dem Kreis angeben"),
    ("Specify second point on circle", "Zweiten Punkt auf dem Kreis angeben"),
    ("Specify third point on circle", "Dritten Punkt auf dem Kreis angeben"),
    ("Specify first end point of circle's diameter", "Ersten Endpunkt des Kreisdurchmessers angeben"),
    ("Specify second end point of circle's diameter", "Zweiten Endpunkt des Kreisdurchmessers angeben"),
    ("Specify point on object for first tangent of circle", "Punkt für die erste Tangente angeben"),
    ("Specify point on object for second tangent of circle", "Punkt für die zweite Tangente angeben"),
    ("Specify start point of arc", "Startpunkt des Bogens angeben"),
    ("Specify second point of arc", "Zweiten Punkt des Bogens angeben"),
    ("Specify second point on arc", "Zweiten Punkt auf dem Bogen angeben"),
    ("Specify end point of arc", "Endpunkt des Bogens angeben"),
    ("Specify endpoint of arc", "Endpunkt des Bogens angeben"),
    ("Specify end point of arc (hold Ctrl to switch direction)", "Endpunkt des Bogens angeben (Ctrl: Richtung wechseln)"),
    ("Specify center point of arc", "Mittelpunkt des Bogens angeben"),
    ("Specify radius of arc", "Radius des Bogens angeben"),
    ("Specify included angle", "Eingeschlossenen Winkel angeben"),
    ("Specify included angle for arc", "Eingeschlossenen Winkel des Bogens angeben"),
    ("Specify length of chord", "Sehnenlänge angeben"),
    ("Specify tangent direction for the start point of arc", "Tangentenrichtung am Bogenanfang angeben"),
    ("Specify axis endpoint of ellipse", "Achsenendpunkt der Ellipse angeben"),
    ("Specify other endpoint of axis", "Anderen Endpunkt der Achse angeben"),
    ("Specify distance to other axis", "Abstand zur anderen Achse angeben"),
    ("Specify center of ellipse", "Mittelpunkt der Ellipse angeben"),
    ("Specify rotation around major axis", "Drehung um die Hauptachse angeben"),
    ("Specify start angle", "Startwinkel angeben"),
    ("Specify end angle", "Endwinkel angeben"),
    ("Enter number of sides", "Anzahl der Seiten eingeben"),
    ("Specify center of polygon", "Mittelpunkt des Polygons angeben"),
    ("Specify radius of circle", "Radius des Kreises angeben"),
    ("Specify first endpoint of edge", "Ersten Endpunkt der Kante angeben"),
    ("Specify second endpoint of edge", "Zweiten Endpunkt der Kante angeben"),
    ("Specify inside diameter of donut", "Innendurchmesser des Rings angeben"),
    ("Specify outside diameter of donut", "Außendurchmesser des Rings angeben"),
    ("Specify center of donut", "Mittelpunkt des Rings angeben"),
    ("Specify through point", "Durchgangspunkt angeben"),
    ("Specify fit point", "Anpassungspunkt angeben"),
    ("Specify start tangent", "Starttangente angeben"),
    ("Specify end tangent", "Endtangente angeben"),
    ("Specify second point or <use first point as displacement>", "Zweiten Punkt angeben oder <ersten Punkt als Verschiebung>"),
    ("Specify displacement", "Verschiebung angeben"),
    ("Specify scale factor", "Skalierfaktor angeben"),
    ("Specify reference length", "Bezugslänge angeben"),
    ("Specify new length", "Neue Länge angeben"),
    ("Specify first point of mirror line", "Ersten Punkt der Spiegelachse angeben"),
    ("Specify second point of mirror line", "Zweiten Punkt der Spiegelachse angeben"),
    ("Erase source objects?", "Quellobjekte löschen?"),
    ("Specify offset distance", "Abstand angeben"),
    ("Specify point on side to offset", "Punkt auf der Versatzseite angeben"),
    ("Specify side to offset", "Versatzseite angeben"),
    ("Specify fillet radius", "Rundungsradius angeben"),
    ("Specify first chamfer distance", "Ersten Fasenabstand angeben"),
    ("Specify second chamfer distance", "Zweiten Fasenabstand angeben"),
    ("Specify first break point", "Ersten Bruchpunkt angeben"),
    ("Specify second break point", "Zweiten Bruchpunkt angeben"),
    ("Specify first fence point", "Ersten Zaunpunkt angeben"),
    ("Specify next fence point", "Nächsten Zaunpunkt angeben"),
    ("Specify the side to trim on", "Seite zum Stutzen angeben"),
    ("Pick internal point", "Internen Punkt wählen"),
    ("Enter a pattern name", "Musternamen eingeben"),
    ("Specify a scale for the hatch pattern", "Maßstab des Schraffurmusters angeben"),
    ("Specify an angle for the hatch pattern", "Winkel des Schraffurmusters angeben"),
    ("Specify the pattern origin", "Musterursprung angeben"),
    ("Specify first extension line origin", "Ursprung der ersten Hilfslinie angeben"),
    ("Specify second extension line origin", "Ursprung der zweiten Hilfslinie angeben"),
    ("Specify dimension line location", "Lage der Maßlinie angeben"),
    ("Specify dimension arc line location", "Lage des Maßbogens angeben"),
    ("Specify second extension line origin or", "Ursprung der zweiten Hilfslinie angeben oder"),
    ("Select arc, circle, line, or", "Bogen, Kreis oder Linie wählen oder"),
    ("Specify angle vertex", "Scheitelpunkt angeben"),
    ("Specify first angle endpoint", "Ersten Winkelendpunkt angeben"),
    ("Specify second angle endpoint", "Zweiten Winkelendpunkt angeben"),
    ("Enter dimension text", "Maßtext eingeben"),
    ("Specify angle of dimension text", "Winkel des Maßtexts angeben"),
    ("Specify angle for dimension text", "Winkel des Maßtexts angeben"),
    ("Specify start point of text", "Startpunkt des Texts angeben"),
    ("Specify height", "Höhe angeben"),
    ("Specify rotation angle of text", "Drehwinkel des Texts angeben"),
    ("Enter text", "Text eingeben"),
    ("Specify location of the text", "Lage des Texts angeben"),
    ("Specify leader arrowhead location", "Lage der Pfeilspitze angeben"),
    ("Specify leader landing location", "Lage der Anschlusslinie angeben"),
    ("Specify leader endpoint", "Endpunkt der Führungslinie angeben"),
    ("Specify insertion point", "Einfügepunkt angeben"),
    ("Specify insertion base point", "Einfügebasispunkt angeben"),
    ("Enter block name", "Blocknamen eingeben"),
    ("Specify new width for all segments", "Neue Breite für alle Segmente angeben"),
    ("Specify starting width", "Startbreite angeben"),
    ("Specify ending width", "Endbreite angeben"),
    ("Specify starting half-width", "Halbe Startbreite angeben"),
    ("Specify ending half-width", "Halbe Endbreite angeben"),
    ("Enter the number of rows", "Anzahl der Zeilen eingeben"),
    ("Enter the number of columns", "Anzahl der Spalten eingeben"),
    ("Specify center point of array", "Mittelpunkt der Reihe angeben"),
    ("Enter number of items", "Anzahl der Elemente eingeben"),
    ("Specify the angle to fill (+=ccw, -=cw)", "Auszufüllenden Winkel angeben (+ = gegen Uhrzeigersinn)"),
    ("Specify new location", "Neue Position angeben"),
    ("Specify stretch point", "Streckpunkt angeben"),
    ("Specify move point", "Schiebepunkt angeben"),
    ("Specify rotation angle or", "Drehwinkel angeben oder"),
    ("Specify scale factor or", "Skalierfaktor angeben oder"),
    ("Specify second point", "Zweiten Punkt angeben"),
    ("Specify window", "Fenster angeben"),
    ("Specify corner of window, enter a scale factor (nX or nXP), or", "Fensterecke angeben, Faktor (nX oder nXP) eingeben oder"),
    ("Specify center point", "Mittelpunkt angeben"),
    ("Enter magnification or height", "Vergrößerung oder Höhe eingeben"),
    ("Press Esc or Enter to exit, or right-click to display shortcut menu.", "Esc oder Eingabe zum Beenden."),
    ("Enter new layer name", "Neuen Layernamen eingeben"),
    ("Select source object", "Quellobjekt wählen"),
    ("Select destination object(s)", "Zielobjekte wählen"),
];

/// Option words, English (as the engine offers them) → German.
const KEYWORDS: &[(&str, &str)] = &[
    ("Undo", "Zurück"),
    ("Close", "Schließen"),
    ("CLose", "Schließen"),
    ("cLose", "Schließen"),
    ("Arc", "Bogen"),
    ("Line", "Linie"),
    ("Length", "Länge"),
    ("Width", "Breite"),
    ("Halfwidth", "Halbbreite"),
    ("Radius", "Radius"),
    ("Diameter", "Durchmesser"),
    ("Center", "Mitte"),
    ("CEnter", "Mitte"),
    ("Angle", "Winkel"),
    ("Direction", "Richtung"),
    ("Second pt", "Zweiter Punkt"),
    ("Through", "Durch Punkt"),
    ("Erase", "Löschen"),
    ("Layer", "Layer"),
    ("Multiple", "Mehrfach"),
    ("Fence", "Zaun"),
    ("cuTting edges", "Schnittkanten"),
    ("Cutting edges", "Schnittkanten"),
    ("Boundary edges", "Grenzkanten"),
    ("mOde", "Modus"),
    ("Crossing", "Kreuzen"),
    ("Window", "Fenster"),
    ("Edge", "Kante"),
    ("eRase", "Löschen"),
    ("Copy", "Kopieren"),
    ("Reference", "Bezug"),
    ("Points", "Punkte"),
    ("Chamfer", "Fase"),
    ("Elevation", "Erhebung"),
    ("Fillet", "Abrunden"),
    ("Thickness", "Objekthöhe"),
    ("Area", "Fläche"),
    ("Dimensions", "Abmessungen"),
    ("Rotation", "Drehung"),
    ("Text", "Text"),
    ("Mtext", "Absatztext"),
    ("Horizontal", "Horizontal"),
    ("Vertical", "Vertikal"),
    ("Rotated", "Gedreht"),
    ("Yes", "Ja"),
    ("No", "Nein"),
    ("Polyline", "Polylinie"),
    ("Trim", "Stutzen"),
    ("No trim", "Nicht stutzen"),
    ("Method", "Methode"),
    ("mEthod", "Methode"),
    ("Distance", "Abstand"),
    ("Object", "Objekt"),
    ("Displacement", "Verschiebung"),
    ("Exit", "Ende"),
    ("eXit", "Ende"),
    ("All", "Alle"),
    ("Previous", "Vorherige"),
    ("Last", "Letzte"),
    ("Add", "Hinzufügen"),
    ("Remove", "Entfernen"),
    ("Delete", "Löschen"),
    ("Select", "Wählen"),
    ("Scale", "Maßstab"),
    ("Extents", "Grenzen"),
    ("Dynamic", "Dynamisch"),
    ("Tangent", "Tangente"),
    ("Ttr (tan tan radius)", "TTR (Tan Tan Radius)"),
    ("2P", "2P"),
    ("3P", "3P"),
    ("Inscribed in circle", "Umkreis"),
    ("Circumscribed about circle", "Inkreis"),
    ("Axis endpoint", "Achsenendpunkt"),
    ("Settings", "Einstellungen"),
    ("seTtings", "Einstellungen"),
    ("Pick points", "Punkte wählen"),
    ("Insert", "Einfügen"),
    ("Mode", "Modus"),
    ("Project", "Projektion"),
    ("Extend", "Dehnen"),
    ("No extend", "Nicht dehnen"),
    ("Style", "Stil"),
    ("STyle", "Stil"),
    ("Justify", "Ausrichten"),
    ("Height", "Höhe"),
    ("Rectangular", "Rechteckig"),
    ("Path", "Pfad"),
    ("Polar", "Polar"),
    ("Rows", "Zeilen"),
    ("Columns", "Spalten"),
    ("Items", "Elemente"),
    ("Associative", "Assoziativ"),
    ("ASsociative", "Assoziativ"),
    ("Base point", "Basispunkt"),
    ("Basepoint", "Basispunkt"),
    ("Base", "Basis"),
    ("Spline", "Spline"),
    ("Fit", "Anpassen"),
    ("Join", "Verbinden"),
    ("Decurve", "Kurve löschen"),
    ("Edit vertex", "Scheitelpunkt bearbeiten"),
    ("Open", "Öffnen"),
    ("Reverse", "Umkehren"),
    ("Partial", "Teilweise"),
    ("Total", "Gesamt"),
    ("Percent", "Prozent"),
    ("DElta", "Differenz"),
    ("Offset", "Versatz"),
    ("Right", "Rechts"),
    ("Left", "Links"),
    ("Top", "Oben"),
    ("Bottom", "Unten"),
    ("Options", "Optionen"),
    ("Current", "Aktuell"),
    ("ON", "EIN"),
    ("OFF", "AUS"),
    ("None", "Keine"),
    ("New", "Neu"),
    ("Name", "Name"),
    ("Single", "Einzeln"),
    ("Ordinate", "Koordinate"),
    ("Baseline", "Basislinie"),
    ("Continue", "Weiter"),
    ("Angular", "Winkel"),
    ("Rotate", "Drehen"),
    ("Move", "Schieben"),
    ("Mirror", "Spiegeln"),
    ("Stretch", "Strecken"),
    ("Window", "Fenster"),
    ("Real time", "Echtzeit"),
    ("Real Time", "Echtzeit"),
    ("Format", "Format"),
    ("Solid", "Füllung"),
    ("User defined", "Benutzerdefiniert"),
];

/// The German text of a prompt message, as the engine phrased it (with or without a closing ':').
pub fn prompt(message: &str) -> String {
    let m = message.trim();
    let (core, colon) = match m.strip_suffix(':') {
        Some(c) => (c.trim_end(), ":"),
        None => (m, ""),
    };
    match PROMPTS.iter().find(|(en, _)| *en == core) {
        Some((_, de)) => format!("{de}{colon}"),
        None => m.to_string(),
    }
}

/// The German label of an option word.
pub fn keyword(en: &str) -> String {
    KEYWORDS.iter().find(|(e, _)| *e == en).map_or_else(|| en.to_string(), |(_, d)| (*d).to_string())
}

/// What typed text means at a prompt offering `keywords`: a German option (in full, or the
/// beginning of exactly one) becomes the engine's English option; anything else is passed on.
pub fn typed_keyword(typed: &str, keywords: &[String]) -> Option<String> {
    let t = typed.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    let de: Vec<(String, &String)> = keywords.iter().map(|k| (keyword(k).to_lowercase(), k)).collect();
    if let Some((_, k)) = de.iter().find(|(d, _)| *d == t) {
        return Some((*k).clone());
    }
    // The engine's own shortcut (the capitals of the English word) wins over a German prefix.
    if keywords.iter().any(|k| k.to_lowercase() == t || shortcut(k).is_some_and(|s| s == t)) {
        return None;
    }
    let starts: Vec<&&String> = de.iter().filter(|(d, _)| d.starts_with(&t)).map(|(_, k)| k).collect();
    (starts.len() == 1).then(|| (**starts[0]).clone())
}

/// The engine's shortcut for an option: its capital letters, lower-cased ("eXit" → "x").
fn shortcut(k: &str) -> Option<String> {
    let s: String = k.chars().filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).collect::<String>().to_lowercase();
    (!s.is_empty()).then_some(s)
}

/// Typed coordinates in the German style the rest of SolidWork uses: `x;y` with decimal commas
/// (`12,5;30`) becomes the engine's `12.5,30`; `@dx;dy` likewise. A lone number with a decimal
/// comma (`12,5`) is a number unless `comma_point` (the prompt takes only a point), where `10,20`
/// stays the engine's point. Anything else is unchanged.
pub fn typed_point(typed: &str, comma_point: bool) -> String {
    let t = typed.trim();
    if !t.contains(';') {
        if !comma_point && t.matches(',').count() == 1 && t.replace(',', ".").parse::<f64>().is_ok() {
            return t.replace(',', ".");
        }
        return t.to_string();
    }
    t.split(';').map(|part| part.trim().replace(',', ".")).collect::<Vec<_>>().join(",")
}

/// A number for display with a decimal comma, at most `dp` decimals and no trailing zeros.
pub fn num(v: f64, dp: usize) -> String {
    let s = format!("{v:.dp$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    let s = if s == "-0" { "0".into() } else { s };
    s.replace('.', ",")
}

/// Engine messages that start with an English phrase SolidWork shows in German.
pub fn message(line: &str) -> String {
    const LINES: &[(&str, &str)] = &[
        ("Command:", "Befehl:"),
        ("*Cancel*", "*Abbruch*"),
        ("Unknown command", "Unbekannter Befehl"),
        ("Nothing to undo", "Nichts zurückzunehmen"),
        ("Nothing to redo", "Nichts wiederherzustellen"),
        ("Select objects:", "Objekte wählen:"),
    ];
    if let Some(id) = line.strip_prefix("Command:") {
        let id = id.trim();
        if let Some(l) = command_label(&id.to_lowercase()) {
            return format!("Befehl: {l}");
        }
    }
    if let Some(rest) = line.strip_prefix("Current settings:") {
        return format!("Aktuelle Einstellungen:{rest}");
    }
    for (en, de) in LINES {
        if let Some(rest) = line.strip_prefix(en) {
            return format!("{de}{rest}");
        }
    }
    line.to_string()
}
