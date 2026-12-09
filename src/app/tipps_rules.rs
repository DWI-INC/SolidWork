//! What the "Tipps" card says in each manufacturing workspace: pure functions of the
//! workspace's state, so they can be checked without a window (see `tests/tipps.rs`).

use super::tipps::Tips;
use crate::cam::machines::MachineKind;
use crate::cam::materials::Group;
use crate::cam::sim::{Severity, SimOut};
use crate::cam::{OpKind, Origin, Setup};
use crate::pcb::drc::{Kind as DrcKind, Violation};
use crate::pcb::schematic::{ErcItem, Severity as ErcSeverity};
use crate::pcb::Project;
use crate::slicer::config::{Brim, Material};
use crate::slicer::{gcode, Settings, Sliced};

/// "1 Bauteil", "3 Bauteile".
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", n, if n == 1 { one } else { many })
}

/// Number with a German decimal comma.
fn de(v: f64, digits: usize) -> String {
    format!("{:.*}", digits, v).replace('.', ",")
}

// ------------------------------------------------------------------ Slicer

/// Layer height the "Schichthöhe anpassen" button sets: half the nozzle, on 0.04 mm steps.
pub fn layer_for(nozzle: f64) -> f64 {
    ((nozzle * 0.5 / 0.04).round() * 0.04).max(0.04)
}

/// Top layers for at least 0.8 mm of solid top.
pub fn top_layers_for(layer: f64) -> u32 {
    (0.8 / layer.max(0.01)).ceil() as u32
}

/// The part as placed on the bed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartInfo {
    /// size X × Y × Z (mm)
    pub size: [f64; 3],
    pub fits: bool,
}

/// Where the slicer is.
pub struct SliceState<'a> {
    /// None: no model, or the model has no geometry
    pub part: Option<PartInfo>,
    pub running: bool,
    pub error: Option<&'a str>,
    /// the last slice and whether it still matches part and settings
    pub sliced: Option<&'a Sliced>,
    pub fresh: bool,
    pub preview: bool,
}

pub fn slicer(s: &Settings, st: &SliceState) -> Tips {
    let (p, f, q) = (&s.printer, &s.filament, &s.process);
    let Some(part) = st.part else {
        return Tips::new("Kein Modell zum Drucken.").then("Erst ein Teil modellieren oder öffnen, dann hierher zurückkehren.");
    };
    // ---- the step
    let fresh = st.fresh && st.sliced.is_some();
    let mut t = if st.running {
        Tips::new("Das Teil wird geslict …").then("Danach in der Vorschau Schicht für Schicht prüfen.")
    } else if !fresh {
        let t = Tips::new("Vorbereiten: Teil ausrichten, Drucker, Filament und Profil wählen.");
        if st.sliced.is_some() {
            t.then("Neu slicen – Teil oder Einstellungen haben sich seit dem letzten Slicen geändert.")
        } else {
            t.then("„Slicen“ berechnet die Bahnen und die Druckzeit.")
        }
    } else if !st.preview {
        Tips::new("Geslict. Die Bahnen sind fertig.").then("„Vorschau“ öffnen und die erste Schicht, Überhänge und Stützen prüfen.")
    } else {
        Tips::new("Vorschau prüfen: mit dem Schichtregler rechts durch die Schichten gehen.").then("„G-Code exportieren“ oder „An Drucker senden“.")
    };
    if let Some(e) = st.error {
        t.error("Slicen fehlgeschlagen", e.lines().next().unwrap_or(e));
    }
    // ---- will fail
    if !part.fits {
        t.error("Passt nicht in den Bauraum", format!("Teil {} × {} × {} mm, Drucker {} × {} × {} mm. Drehen, kleiner skalieren oder auf eine andere Fläche legen.", de(part.size[0], 0), de(part.size[1], 0), de(part.size[2], 0), de(p.bed_x, 0), de(p.bed_y, 0), de(p.height, 0)));
        t.act("Passend ausrichten", "fit");
    }
    if s.nozzle_mismatch() {
        t.error("Nozzle passt nicht zum Filament", format!("{} schleift eine {}-Nozzle in wenigen Stunden aus. Gehärtete Nozzle einbauen.", f.name, p.nozzle_kind.name()));
        t.act("Nozzle wechseln", "nozzle");
    }
    if q.layer_height > p.nozzle * 0.8 + 1e-9 {
        t.error("Schichthöhe zu groß für die Düse", format!("{} mm bei {} mm Düse: höchstens etwa {} mm, sonst haften die Schichten nicht aufeinander.", de(q.layer_height, 2), de(p.nozzle, 2), de(p.nozzle * 0.75, 2)));
        t.act(format!("{} mm Schichten", de(layer_for(p.nozzle), 2)), "layer");
    }
    // ---- material
    if f.material.enclosure() && !p.heated_chamber {
        t.warn(
            format!("{} verzieht sich gern", f.material.code()),
            "Bei offenem Drucker lösen sich Ecken vom Bett und Schichten reißen. Haube schließen, Zugluft vermeiden, Rand (Brim) nutzen.",
        );
        if q.brim == Brim::None {
            t.act("Rand einschalten", "brim");
        }
    }
    if f.material == Material::Tpu && !p.direct_drive {
        t.warn("TPU mit Bowden-Extruder", "Weiches Filament knickt im Schlauch: langsam drucken (unter 25 mm/s) und den Rückzug klein halten.");
    }
    if matches!(f.material, Material::Pla | Material::PlaPlus | Material::PlaSilk | Material::PlaMatte | Material::PlaCf) && f.bed_temp > 70.0 {
        t.warn("Druckbett sehr heiß für PLA", format!("{} °C: PLA wird am Boden weich (Elefantenfuß). Üblich sind 55–65 °C.", de(f.bed_temp, 0)));
    }
    // ---- shape and adhesion
    let [sx, sy, sz] = part.size;
    let foot = sx.min(sy);
    if foot > 0.0 && sz > 4.0 * foot && q.brim == Brim::None && !q.spiral_vase {
        t.warn("Hohes, schmales Teil", format!("{} mm hoch auf nur {} mm Breite: kann sich lösen oder umkippen. Rand (Brim) einschalten oder das Teil hinlegen.", de(sz, 0), de(foot, 0)));
        t.act("Rand einschalten", "brim");
    }
    // ---- strength
    if q.spiral_vase {
        t.tip("Vasenmodus aktiv", "Nur eine Wand, keine Füllung und keine Decke – das Teil wird hohl und offen.");
    } else {
        if q.infill_density < 0.1 {
            t.tip("Wenig Füllung", format!("{} %: das Teil wird leicht, aber weich, und obere Flächen können durchhängen.", de(q.infill_density * 100.0, 0)));
        }
        if q.wall_loops < 2 {
            t.warn("Nur eine Wand", "Die Außenhaut wird dünn und kann Löcher bekommen. Für feste Teile 2–4 Wände.");
            t.act("2 Wände", "walls");
        }
        let top = q.top_layers as f64 * q.layer_height;
        if q.top_layers > 0 && top < 0.6 {
            t.warn("Decke zu dünn", format!("{} Schichten = {} mm: die Füllung scheint durch. Mindestens 0,6 mm (bei {} mm Schichten {} Schichten).", q.top_layers, de(top, 2), de(q.layer_height, 2), (0.6 / q.layer_height).ceil()));
            t.act(format!("{} Schichten", top_layers_for(q.layer_height)), "top");
        }
    }
    // ---- results of the slice
    if let (true, Some(sl)) = (fresh, st.sliced) {
        let rep = &sl.plan.support;
        if rep.floating > 0 && !q.support {
            t.error("Teile beginnen in der Luft", format!("{} ohne Halt darunter (ab {} mm Höhe). Stützen einschalten, sonst druckt der Drucker ins Leere.", plural(rep.floating, "Insel", "Inseln"), rep.first_floating_z.map(|z| de(z, 1)).unwrap_or_else(|| "?".into())));
            t.act("Stützen automatisch", "support");
        } else if rep.needs_support() && !q.support {
            t.warn("Überhänge ohne Stützen", format!("{} mm² hängen über. Stützen einschalten oder das Teil anders hinlegen.", de(rep.overhang_area, 0)));
            t.act("Stützen automatisch", "support");
        }
        if rep.stranded > 0 {
            t.warn("Stützen finden keinen Weg nach unten", format!("{} Baumstützen enden auf nichts. „Nur auf dem Druckbett“ ausschalten.", rep.stranded));
        }
        for w in sl.plan.warnings.iter().chain(sl.out.warnings.iter()).take(3) {
            t.warn(w.trim_end_matches('.').to_string(), "");
        }
        let stats = &sl.out.stats;
        if stats.grams > 900.0 {
            t.warn("Braucht fast eine ganze Rolle", format!("{} g Filament: prüfen, ob genug auf der Rolle ist.", de(stats.grams, 0)));
        }
        if stats.time > 12.0 * 3600.0 {
            t.tip("Langer Druck", format!("{}: die erste Schicht beobachten, dann regelmäßig nachsehen.", gcode::fmt_time(stats.time)));
        }
        if stats.pauses > 0 {
            t.tip(format!("{} im Druck", plural(stats.pauses, "Pause", "Pausen")), "Der Drucker hält an den gewählten Schichten an und wartet, bis du fortsetzt.");
        }
        if st.preview {
            t.tip("Erste Schicht prüfen", "Schichtregler ganz nach unten: die erste Schicht muss geschlossen auf dem Bett liegen.");
        }
    } else if !st.running && st.sliced.is_none() && sz > 0.0 {
        t.tip("Auf eine Fläche legen", "„Automatisch ausrichten“ legt die größte ebene Fläche nach unten – das spart oft Stützen.");
        t.act("Automatisch ausrichten", "layflat");
    }
    t
}

// ------------------------------------------------------------------ CNC

/// Where the CAM workspace is.
pub struct CamState<'a> {
    pub has_part: bool,
    /// stock size X × Y × Z (mm), when there is a part
    pub stock: Option<[f64; 3]>,
    pub running: bool,
    pub error: Option<&'a str>,
    pub sim: Option<&'a SimOut>,
    pub fresh: bool,
    /// the smallest machine of the library that takes this stock (and the material)
    pub bigger_machine: Option<String>,
}

pub fn cnc(s: &Setup, st: &CamState) -> Tips {
    if !st.has_part {
        return Tips::new("Kein Modell zum Fräsen.").then("Erst ein Teil modellieren oder öffnen.");
    }
    let m = s.material();
    let mc = &s.machine;
    let fresh = st.fresh && st.sim.is_some();
    let errors = st.sim.filter(|_| fresh).map(|o| o.errors()).unwrap_or(0);
    let mut t = if st.running {
        Tips::new("Werkzeugbahnen werden berechnet und geprüft …").then("Danach die Simulation abspielen.")
    } else if !fresh {
        let t = Tips::new("Einrichten: Maschine, Material, Rohteil und Bearbeitungen wählen.");
        if st.sim.is_some() {
            t.then("„Neu berechnen“ – Teil oder Einstellungen haben sich geändert.")
        } else {
            t.then("„Bahnen berechnen“ erzeugt die Bahnen und prüft jede Bewegung.")
        }
    } else if errors > 0 {
        Tips::new("Die Prüfung hat Fehler gefunden – der NC-Code ist gesperrt.").then("Die Fehler unten beheben und neu berechnen.")
    } else {
        Tips::new("Simulation prüfen: abspielen und die Abweichung zum Teil ansehen.").then("„NC-Code exportieren“, dann an der Maschine den Nullpunkt antasten.")
    };
    if let Some(e) = st.error {
        t.error("Berechnung fehlgeschlagen", e.lines().next().unwrap_or(e));
    }
    for e in s.validate() {
        t.error(e, "");
    }
    // ---- machine and material
    if m.needs_mill && mc.kind == MachineKind::Router {
        t.error(format!("{} ist zu hart für diese Fräse", m.name), format!("{} {} ist ein Portalfräser: bei {} drohen Rattern, Werkzeugbruch und Schäden. Eine steife Fräsmaschine nehmen.", mc.brand, mc.model, m.name));
    }
    if m.coolant && !mc.coolant {
        t.warn("Ohne Kühlung", format!("{} braucht Kühlschmierung oder Sprühnebel, sonst verkleben Späne an der Schneide.", m.name));
    }
    if let Some([x, y, z]) = st.stock {
        let wide = x > mc.x + 1e-6 || y > mc.y + 1e-6;
        let tall = z > mc.clearance + 1e-6;
        if wide {
            t.error("Rohteil größer als der Verfahrweg", format!("Rohteil {} × {} mm, Maschine {} × {} mm.", de(x, 0), de(y, 0), de(mc.x, 0), de(mc.y, 0)));
            t.act("Passend drehen", "fit");
        }
        if tall {
            t.error("Rohteil zu hoch für die Maschine", format!("{} mm hoch, unter die Spindel passen {} mm.", de(z, 0), de(mc.clearance, 0)));
            if !wide {
                t.act("Passend drehen", "fit");
            }
        }
        if let (true, Some(name)) = (wide || tall, &st.bigger_machine) {
            t.tip(format!("Passt auf: {}", name), "Die kleinste Maschine der Bibliothek, die dieses Rohteil und den Werkstoff schafft.");
            t.act("Maschine wechseln", "machine");
        }
    }
    if !s.ops.iter().any(|o| o.enabled) {
        t.error("Keine Bearbeitung eingeschaltet", "Mindestens eine Bearbeitung (z. B. Schruppen) einschalten.");
    }
    if s.margin_bottom < 1.0 && s.margin_bottom >= 0.5 {
        t.warn("Wenig Aufmaß unten", format!("{} mm: beim letzten Schnitt hält das Teil kaum noch. Sehr gut spannen.", de(s.margin_bottom, 1)));
    }
    // ---- results of the check
    if let (true, Some(sim)) = (fresh, st.sim) {
        let mut issues: Vec<_> = sim.issues.iter().filter(|i| i.severity != Severity::Info).collect();
        issues.sort_by_key(|i| i.severity);
        for i in issues.iter().take(4) {
            let text = if i.count > 1 { format!("{} Stellen", i.count) } else { String::new() };
            match i.severity {
                Severity::Error => t.error(i.text.trim_end_matches('.').to_string(), text),
                _ => t.warn(i.text.trim_end_matches('.').to_string(), text),
            }
        }
        if errors == 0 {
            let origin = match s.origin {
                Origin::FrontLeftTop => "die Ecke vorne links auf der Oberkante des Rohteils",
                Origin::CenterTop => "die Mitte der Oberkante des Rohteils",
            };
            t.tip("Nullpunkt antasten", format!("An der Maschine muss X0 Y0 Z0 auf {} liegen – genau wie hier.", origin));
            t.tip("Erst ein Probelauf", "Den Code zuerst einige Zentimeter über dem Rohteil laufen lassen (Z versetzt) und die Bahnen beobachten.");
        }
    } else if !st.running {
        let ops: Vec<&str> = s.ops.iter().filter(|o| o.enabled).map(|o| o.kind.name()).collect();
        if !ops.is_empty() {
            t.tip("Reihenfolge", format!("{} – in dieser Reihenfolge.", ops.join(" → ")));
        }
        if !s.ops.iter().any(|o| o.enabled && o.kind == OpKind::Parallel) {
            t.tip("Gekrümmte Flächen?", "Für Rundungen und Freiformflächen „3D-Schlichten“ mit Kugelfräser einschalten, sonst bleiben Stufen.");
        }
    }
    // ---- safety
    match m.group {
        Group::Metal => t.tip("Späne sind scharf und heiß", "Schutzbrille tragen, Späne nie mit der Hand wegwischen – Pinsel oder Sauger nehmen."),
        Group::Wood => t.tip("Holzstaub", "Absaugung einschalten und Maske tragen – Holzstaub ist gesundheitsschädlich."),
        Group::Plastic => t.tip("Kunststoff schmilzt leicht", "Zu kleiner Vorschub bei hoher Drehzahl reibt statt zu schneiden; die Späne kleben dann an der Schneide."),
    }
    t
}

// ------------------------------------------------------------------ Leiterplatte

/// Where the PCB workspace is.
pub struct PcbState<'a> {
    pub board_view: bool,
    /// what the active tool does, when it is not plain selecting
    pub tool: Option<&'a str>,
    pub erc: Option<&'a [ErcItem]>,
    pub drc: Option<&'a [Violation]>,
    /// open ratsnest connections on the board
    pub unrouted: usize,
}

pub fn pcb(pr: &Project, st: &PcbState) -> Tips {
    let sch = &pr.schematic;
    let b = &pr.board;
    let parts: Vec<usize> = (0..sch.symbols.len()).filter(|&i| !sch.is_power(i) && !sch.symbols[i].reference.starts_with('#')).collect();
    let no_fp: Vec<&str> = parts.iter().filter(|&&i| sch.symbols[i].footprint.trim().is_empty()).map(|&i| sch.symbols[i].reference.as_str()).collect();
    let missing: Vec<&str> = parts
        .iter()
        .map(|&i| &sch.symbols[i])
        .filter(|s| !s.footprint.trim().is_empty() && !b.footprints.iter().any(|f| f.reference == s.reference))
        .map(|s| s.reference.as_str())
        .collect();
    let list = |v: &[&str]| {
        let mut s = v.iter().take(6).copied().collect::<Vec<_>>().join(", ");
        if v.len() > 6 {
            s.push_str(" …");
        }
        s
    };
    let mut t;
    if !st.board_view {
        // ---- schematic
        t = if let Some(tool) = st.tool {
            Tips::new(tool.to_string())
        } else if parts.is_empty() {
            Tips::new("Schaltplan: noch leer.").then("Ein Bauteil in der Bibliothek wählen und platzieren (A), dann mit Drähten verbinden (W).")
        } else if st.erc.is_none() {
            Tips::new(format!("Schaltplan zeichnen ({} Bauteile).", parts.len())).then("„ERC“ prüft offene Pins und Kurzschlüsse zwischen Netzen.")
        } else if !missing.is_empty() {
            Tips::new("Schaltplan fertig geprüft.").then("„Platine aktualisieren“ (F8) übernimmt Bauteile und Netze.")
        } else {
            Tips::new("Schaltplan fertig.").then("Zur Ansicht „Platine“ wechseln und die Bauteile anordnen.")
        };
        if !no_fp.is_empty() {
            t.warn(format!("{} ohne Footprint", plural(no_fp.len(), "Bauteil", "Bauteile")), format!("{} – sie fehlen später auf der Platine. Im Eigenschaften-Dialog (E) einen Footprint wählen.", list(&no_fp)));
        }
        if let Some(erc) = st.erc {
            let e = erc.iter().filter(|i| i.severity == ErcSeverity::Error).count();
            let w = erc.len() - e;
            if e > 0 {
                t.error(format!("ERC: {}", plural(e, "Fehler", "Fehler")), erc.iter().find(|i| i.severity == ErcSeverity::Error).map(|i| i.msg.clone()).unwrap_or_default());
            }
            if w > 0 {
                t.warn(format!("ERC: {}", plural(w, "Warnung", "Warnungen")), erc.iter().find(|i| i.severity == ErcSeverity::Warning).map(|i| i.msg.clone()).unwrap_or_default());
            }
        }
        if !parts.is_empty() && !sch.symbols.iter().enumerate().any(|(i, _)| sch.is_power(i)) {
            t.tip("Keine Versorgung im Plan", "Mit P ein Versorgungssymbol (z. B. GND, +3V3) setzen – sonst fehlen die Stromnetze.");
        }
    } else {
        // ---- board
        t = if let Some(tool) = st.tool {
            Tips::new(tool.to_string())
        } else if b.outline.is_empty() {
            Tips::new("Platine: noch ohne Umriss.").then("„Umriss“ zeichnet die Platinenkontur (Edge.Cuts).")
        } else if b.footprints.is_empty() {
            Tips::new("Platine: noch ohne Bauteile.").then("„Aus Schaltplan aktualisieren“ holt Footprints und Netze.")
        } else if st.unrouted > 0 {
            Tips::new(format!("Leiterbahnen verlegen: {} offen.", plural(st.unrouted, "Verbindung", "Verbindungen"))).then("Mit X eine Leiterbahn ziehen oder den Autorouter nehmen.")
        } else if st.drc.is_none() {
            Tips::new("Alles verbunden.").then("„DRC“ prüft Abstände, Bohrungen und Kurzschlüsse vor der Fertigung.")
        } else if st.drc.is_some_and(|d| d.is_empty()) {
            Tips::new("DRC fehlerfrei – die Platine ist fertig.").then("„Gerber + Bohrdaten“ für den Fertiger exportieren.")
        } else {
            Tips::new("DRC hat Probleme gefunden.").then("Die Meldungen beheben und den DRC erneut ausführen.")
        };
        if b.outline.is_empty() && !b.footprints.is_empty() {
            t.error("Kein Platinenumriss", "Ohne Umriss kann kein Fertiger die Platine herstellen.");
        }
        if !missing.is_empty() {
            t.warn(format!("{} auf der Platine", plural(missing.len(), "Bauteil fehlt", "Bauteile fehlen")), format!("{} – „Aus Schaltplan aktualisieren“.", list(&missing)));
        }
        if let Some(drc) = st.drc {
            let shorts = drc.iter().filter(|v| v.kind == DrcKind::Short).count();
            if shorts > 0 {
                t.error(plural(shorts, "Kurzschluss", "Kurzschlüsse"), "Kupfer verschiedener Netze berührt sich – die Schaltung funktioniert so nicht.");
            }
            // the rest as the DRC itself counts them: errors block the fabrication data
            let rest = |err: bool| -> Vec<&Violation> { drc.iter().filter(|v| v.kind != DrcKind::Short && v.kind != DrcKind::Unrouted && v.kind.is_error() == err).collect() };
            let (errs, warns) = (rest(true), rest(false));
            if let Some(v) = errs.first() {
                t.error(format!("DRC: {}", plural(errs.len(), "Fehler", "Fehler")), v.msg.clone());
            }
            if let Some(v) = warns.first() {
                t.warn(format!("DRC: {}", plural(warns.len(), "Warnung", "Warnungen")), v.msg.clone());
            }
        }
        let r = &b.rules;
        if r.track < 0.15 || r.clearance < 0.15 {
            t.warn("Sehr feine Leiterbahnen", format!("Bahn {} mm, Abstand {} mm: viele günstige Fertiger schaffen erst ab 0,15 mm.", de(r.track, 2), de(r.clearance, 2)));
        }
        if r.via_drill < 0.3 {
            t.warn("Sehr kleine Vias", format!("{} mm Bohrung: unter 0,3 mm kostet bei den meisten Fertigern Aufpreis.", de(r.via_drill, 2)));
        }
        if !b.footprints.is_empty() && b.zones.is_empty() {
            t.tip("Massefläche", "Eine GND-Zone (Zone, dann B zum Füllen) spart Leiterbahnen und hilft gegen Störungen.");
        }
        if st.unrouted > 0 && st.tool.is_none() {
            t.tip("Erst die wichtigen Bahnen", "Versorgung und kurze Signale zuerst von Hand verlegen, den Rest dem Autorouter überlassen.");
        }
    }
    t
}

// ------------------------------------------------------------------ Blech

/// Flat length of each flange beyond its bend zone (mm), from the flat pattern.
pub fn flange_lengths(b: &crate::model::sheet::SheetBody) -> Vec<(usize, f64)> {
    let mut out = vec![];
    for r in &b.regions {
        let Some(bi) = r.via else { continue };
        let Some(bend) = b.bends.get(bi) else { continue };
        let n = crate::kernel::math::perp_right(bend.d);
        let far = r.outline.iter().map(|p| (*p - bend.o).dot(n)).fold(f64::MIN, f64::max);
        if far > f64::MIN {
            out.push((bi, far - bend.ba));
        }
    }
    out
}

pub fn sheet(b: Option<&crate::model::sheet::SheetBody>) -> Tips {
    let Some(b) = b else {
        return Tips::new("Blech: noch ohne Wand.").then("„Primärwand“ legt die erste Wand aus einer Skizze an.");
    };
    let mut t = if b.bends.is_empty() {
        Tips::new(format!("Primärwand steht ({} mm Blech).", de(b.t, 1))).then("„Flansch“ an eine Kante setzen – daraus wird die erste Biegung.")
    } else {
        Tips::new(format!("Blechteil mit {}.", plural(b.bends.len(), "Biegung", "Biegungen"))).then("„Abwicklungsvorschau“ prüfen, dann „DXF exportieren“ für den Laser.")
    };
    // radius: cracks on the outside of the bend when it is too tight
    if let Some(r) = b.bends.iter().map(|x| x.radius).fold(None, |m: Option<f64>, r| Some(m.map_or(r, |m| m.min(r)))) {
        if r < b.t - 1e-9 {
            t.warn("Biegeradius kleiner als die Blechdicke", format!("r = {} mm bei {} mm Blech: die Außenseite kann reißen. Stahl mindestens 1 × s, Aluminium 1,5–2 × s.", de(r, 1), de(b.t, 1)));
        }
    }
    // a flange the press brake cannot hold
    let min_leg = 2.5 * b.t + b.r;
    let short: Vec<f64> = flange_lengths(b).into_iter().map(|(_, l)| l).filter(|l| *l < min_leg).collect();
    if let Some(l) = short.iter().cloned().reduce(f64::min) {
        t.warn(
            format!("{} zu kurz zum Abkanten", plural(short.len(), "Flansch", "Flansche")),
            format!("Kürzester {} mm – die Abkantpresse braucht etwa 2,5 × s + r = {} mm Auflage.", de(l, 1), de(min_leg, 1)),
        );
    }
    // forms close to a bend get pulled out of shape
    let near = b
        .forms
        .iter()
        .filter(|f| {
            b.bends.iter().any(|bend| {
                let n = crate::kernel::math::perp_right(bend.d);
                let s = (f.at - bend.o).dot(n);
                let gap = if s < 0.0 { -s } else if s > bend.ba { s - bend.ba } else { 0.0 };
                gap - f.width.max(f.len) / 2.0 < 2.0 * b.t + b.r
            })
        })
        .count();
    if near > 0 {
        t.warn(format!("{} nah an einer Biegung", plural(near, "Umformung", "Umformungen")), format!("Abstand unter 2 × s + r = {} mm: die Prägung verzieht sich beim Biegen.", de(2.0 * b.t + b.r, 1)));
    }
    if !(0.25..=0.5).contains(&b.k) {
        t.tip("Ungewöhnlicher K-Faktor", format!("K = {}: üblich sind 0,3–0,45. Ein falscher Wert macht die Abwicklung zu lang oder zu kurz.", de(b.k, 2)));
    }
    let size = b.flat_size();
    let (big, small) = (size.x.max(size.y), size.x.min(size.y));
    if big > 3000.0 || small > 1500.0 {
        t.warn("Abwicklung größer als eine Blechtafel", format!("{} × {} mm – Standardtafeln sind 3000 × 1500 mm. Teil teilen oder Sondertafel anfragen.", de(size.x, 0), de(size.y, 0)));
    }
    if b.bends.len() > 4 {
        t.tip("Biegefolge planen", "Bei vielen Biegungen kann ein bereits gebogener Flansch dem Werkzeug im Weg sein. Innere Biegungen zuerst.");
    }
    t
}

// ------------------------------------------------------------------ Schweißen

/// One seam as the Tipps card needs it.
pub struct WeldFacts {
    pub name: String,
    pub ty: crate::model::weld::WeldType,
    /// throat a (fillet) or diameter d (spot / plug), mm
    pub size: f64,
    /// thinnest and thickest joined plate, mm (0 = unknown)
    pub t_min: f64,
    pub t_max: f64,
    /// single weld length of an intermittent seam, mm
    pub segment: Option<f64>,
    pub field: bool,
    pub error: Option<String>,
}

pub fn weld(welds: &[WeldFacts], comps: usize, editing: bool) -> Tips {
    use crate::model::weld::WeldType;
    let mut t = if editing {
        Tips::new("Naht festlegen: Kanten oder zwei Flächen der Bauteile wählen, Nahtart und a-Maß einstellen.").then("Mit ✓ übernehmen.")
    } else if comps < 2 {
        Tips::new("Schweißen braucht mindestens zwei Bauteile in der Baugruppe.").then("Erst die Teile einbauen und ausrichten.")
    } else if welds.is_empty() {
        Tips::new("Noch keine Schweißnaht.").then("Eine Nahtart (Kehlnaht, Stumpfnaht …) wählen und die Stoßkante anklicken.")
    } else {
        Tips::new(format!("{} angelegt.", plural(welds.len(), "Naht", "Nähte"))).then("„Schweißnahttabelle“ prüfen; die Symbole erscheinen auch in der Zeichnung.")
    };
    for w in welds {
        if let Some(e) = &w.error {
            t.error(format!("{}: Referenz fehlt", w.name), format!("{} – die Kante oder Fläche gibt es nicht mehr. Naht neu definieren.", e));
            continue;
        }
        match w.ty {
            WeldType::Fillet => {
                if w.size < 3.0 - 1e-9 {
                    t.warn(format!("{}: a-Maß unter 3 mm", w.name), format!("a = {} mm – tragende Kehlnähte nach EN 1993 mindestens 3 mm.", de(w.size, 1)));
                }
                if w.t_min > 0.0 && w.size > 0.7 * w.t_min + 1e-9 {
                    t.warn(format!("{}: Naht zu dick für das Blech", w.name), format!("a = {} mm bei {} mm Blech: höchstens 0,7 × t = {} mm, sonst brennt das dünne Teil durch und verzieht sich.", de(w.size, 1), de(w.t_min, 1), de(0.7 * w.t_min, 1)));
                }
                if w.t_max > 0.0 && w.size < w.t_max.sqrt() - 0.5 - 1e-9 && w.size >= 3.0 {
                    t.tip(format!("{}: dickes Blech, dünne Naht", w.name), format!("Bei {} mm Blech mindestens a ≈ √t − 0,5 = {} mm, sonst bindet die Naht schlecht ein.", de(w.t_max, 0), de(w.t_max.sqrt() - 0.5, 1)));
                }
                if let Some(l) = w.segment {
                    let min = (6.0 * w.size).max(30.0);
                    if l < min - 1e-9 {
                        t.warn(format!("{}: Einzelnähte zu kurz", w.name), format!("{} mm – mindestens max(6a, 30 mm) = {} mm.", de(l, 0), de(min, 0)));
                    }
                }
            }
            WeldType::Spot => {
                if w.t_min > 0.0 && w.size < 4.0 * w.t_min.sqrt() - 1e-9 {
                    t.warn(format!("{}: Schweißpunkt zu klein", w.name), format!("d = {} mm bei {} mm Blech: Faustregel d ≈ 5 × √t = {} mm.", de(w.size, 1), de(w.t_min, 1), de(5.0 * w.t_min.sqrt(), 1)));
                }
            }
            _ => {}
        }
    }
    if welds.iter().any(|w| w.field) {
        t.tip("Baustellennähte", "Mit Fähnchen markierte Nähte werden erst auf der Baustelle geschweißt – Teile dafür zugänglich lassen.");
    }
    if !welds.is_empty() {
        t.tip("Verzug", "Lange Nähte abwechselnd von der Mitte nach außen schweißen und vorher heften – so verzieht sich das Teil weniger.");
    }
    t
}

// ------------------------------------------------------------------ Mechanismus

pub struct MechState<'a> {
    pub mech: &'a crate::model::mechanism::Mechanism,
    /// free degrees of freedom, when computed
    pub dof: Option<usize>,
    pub running: bool,
    pub dragging: bool,
}

pub fn mechanism(st: &MechState) -> Tips {
    use crate::model::mechanism::InterfMode;
    let m = st.mech;
    let mut t = if st.running {
        Tips::new("Die Analyse läuft …").then("Danach mit „Wiedergabe“ abspielen.")
    } else if st.dragging {
        Tips::new("Komponenten ziehen: an einem beweglichen Teil ziehen, die Verbindungen halten es zusammen.").then("Esc beendet.")
    } else if m.joints.is_empty() {
        Tips::new("Mechanismus: noch keine Verbindung.").then("„Verbindung“ macht zwei Komponenten beweglich (Gelenk, Schieber, Zylinder …).")
    } else if m.motors.is_empty() {
        Tips::new(format!("{} – noch ohne Antrieb.", plural(m.joints.len(), "Verbindung", "Verbindungen"))).then("„Servomotor“ auf eine Verbindung setzen, oder mit „Komponenten ziehen“ ausprobieren.")
    } else if m.analyses.is_empty() {
        Tips::new("Antrieb gesetzt.").then("„Mechanismusanalyse“ legt Dauer, Bildrate und Kollisionsprüfung fest.")
    } else if m.results.is_empty() {
        Tips::new("Analyse angelegt, noch nicht gerechnet.").then("Analyse ausführen, dann „Wiedergabe“.")
    } else {
        Tips::new("Bewegung berechnet.").then("„Wiedergabe“ abspielen, mit „Messungen“ Wege, Winkel und Geschwindigkeiten auswerten.")
    };
    if m.ground.is_empty() && !m.joints.is_empty() {
        t.warn("Keine feste Komponente", "Ohne Grundkörper bewegt sich alles mit. Eine Komponente als Boden festlegen.");
    }
    if let Some(dof) = st.dof {
        let driven = m.motors.len();
        if dof > driven && !m.motors.is_empty() {
            t.warn(format!("{} ohne Antrieb", plural(dof - driven, "Freiheitsgrad", "Freiheitsgrade")), "Diese Bewegungen sind nicht festgelegt – die Teile schlackern. Motor oder weitere Verbindung ergänzen.");
        }
    }
    for a in &m.analyses {
        if a.interference == InterfMode::None {
            t.tip(format!("„{}“ prüft keine Kollisionen", a.name), "In der Analyse die Kollisionsprüfung einschalten, um Teile zu finden, die sich durchdringen.");
        }
        if a.rate < 10.0 {
            t.tip(format!("„{}“: wenige Bilder", a.name), format!("{} Bilder/s – schnelle Bewegungen und kurze Kollisionen können durchrutschen.", de(a.rate, 0)));
        }
    }
    for r in &m.results {
        if !r.hits.is_empty() {
            let worst = r.hits.iter().map(|h| h.volume).fold(0.0, f64::max);
            t.error(format!("„{}“: Teile stoßen zusammen", r.analysis), format!("{} – bis {} mm³ Überschneidung. In der Wiedergabe sind die Stellen markiert.", plural(r.hits.len(), "Kollision", "Kollisionen"), de(worst, 1)));
        }
        if let Some(msg) = &r.message {
            t.warn(format!("„{}“ vorzeitig beendet", r.analysis), msg.clone());
        }
        if !r.stops.is_empty() {
            t.tip(format!("„{}“ erreicht Anschläge", r.analysis), format!("{} an Gelenkgrenzen – gewollt?", plural(r.stops.len(), "Anschlag", "Anschläge")));
        }
    }
    t
}

// ------------------------------------------------------------------ Formenbau

pub struct MouldState<'a> {
    pub has_reference: bool,
    pub model: Option<&'a crate::apps::mould::MouldModel>,
    pub setup: &'a crate::apps::mould::MouldSetup,
    pub split_done: bool,
    pub running: bool,
    pub error: Option<&'a str>,
}

pub fn mould(st: &MouldState) -> Tips {
    use crate::apps::mold::DraftClass;
    let s = st.setup;
    let mut t = if !st.has_reference {
        Tips::new("Formenbau: noch kein Referenzmodell.").then("„Referenzmodell“ übernimmt das Kunststoffteil.")
    } else if st.running {
        Tips::new("Kern und Kavität werden getrennt …").then("Danach die Form öffnen und prüfen.")
    } else if st.model.is_none() {
        Tips::new("Referenzmodell geladen.").then("„Formschräge“ prüft, ob sich das Teil aus der Form lösen lässt.")
    } else if !st.split_done {
        Tips::new("Formschräge und Trennlinie prüfen.").then("„Volumen teilen“ erzeugt Kern und Kavität.")
    } else {
        Tips::new("Kern und Kavität sind getrennt.").then("Die Form öffnen und Anguss und Kühlung ansehen.")
    };
    if let Some(e) = st.error {
        t.error("Formenbau fehlgeschlagen", e.lines().next().unwrap_or(e));
    }
    if let Some(m) = st.model {
        let d = &m.draft;
        if d.undercut_area > 1.0 {
            t.error("Hinterschnitte", format!("{} mm² auf {} – so lässt sich das Teil nicht entformen. Andere Öffnungsrichtung, Schieber oder das Teil ändern.", de(d.undercut_area, 0), plural(d.undercut_faces.len(), "Fläche", "Flächen")));
        }
        let low = d.area_of(DraftClass::Low) + d.area_of(DraftClass::None);
        if low > 1.0 {
            t.warn("Zu wenig Formschräge", format!("{} mm² unter {}° – das Teil klemmt beim Auswerfen und bekommt Kratzer. Mindestens 1°, bei Narbung mehr.", de(low, 0), de(s.min_draft, 1)));
        }
        let wall = (m.wp_hi - m.wp_lo) - (m.part_hi - m.part_lo);
        if wall.x.min(wall.y).min(wall.z) / 2.0 < 15.0 {
            t.warn("Werkzeug knapp um das Teil", "Unter 15 mm Stahl um die Kavität kann die Form unter Einspritzdruck aufbiegen. Aufmaß vergrößern.");
        }
    }
    if s.shrink.pct.iter().all(|p| *p <= 0.0) {
        t.warn("Keine Schwindung eingestellt", "Kunststoff schrumpft beim Abkühlen (PP ≈ 1,5 %, ABS ≈ 0,5 %). Ohne Zugabe wird das Teil zu klein.");
    }
    if st.has_reference && s.sprue.is_none() {
        t.tip("Noch kein Anguss", "Ohne Anguss, Verteiler und Anschnitt kann kein Kunststoff in die Form.");
    }
    if st.has_reference && s.cooling.is_none() {
        t.tip("Noch keine Kühlung", "Kühlbohrungen nah an der Kavität verkürzen die Zykluszeit und verhindern Verzug.");
    }
    t
}
