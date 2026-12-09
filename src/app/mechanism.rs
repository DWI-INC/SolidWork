//! The Mechanismus application of an assembly: its ribbon tab, the mechanism tree, the dialogs
//! for connections, gear and cam pairs and servo motors, dragging along the free motion, the
//! kinematic analysis (run in the background), playback with a timeline and the measure plots.
//! The solver lives in `crate::model::mechanism`.

use super::apps::Job;
use super::icons::Icon;
use super::ribbon::{group, large, rich_tip, small, stack};
use super::*;
use crate::model::assembly::{self as am, AssemblyData, Placement};
use crate::model::mechanism::{self as mm, Analysis, CamPair, CamProfile, Component3, GearPair, InterfMode, JFrame, Joint, JointKind, Measure, MeasureKind, MechContext, Motor, MotorMode, Profile, Quantity, RunResult, Solver, GROUND};
use eframe::egui::{self, pos2, vec2, Color32, RichText, Sense, Stroke};
use std::collections::HashMap;
use std::sync::atomic::Ordering;

// ---------------------------------------------------------------- state

/// A reference for a joint: an axis (or a point with a direction) in world coordinates.
#[derive(Clone, Debug)]
pub struct RefItem {
    pub label: String,
    pub frame: JFrame,
}

#[derive(Clone)]
pub struct JointDlg {
    pub edit: Option<u32>,
    pub name: String,
    pub kind: usize,
    pub a: u64,
    pub b: u64,
    pub reference: usize,
    pub origin: String,
    pub axis: String,
    pub limits: Vec<(bool, String, String)>,
}

#[derive(Clone)]
pub struct GearDlg {
    pub ja: u32,
    pub jb: u32,
    pub ra: String,
    pub rb: String,
    pub internal: bool,
}

#[derive(Clone)]
pub struct CamDlg {
    pub joint: u32,
    pub follower: u64,
    pub from_geometry: bool,
    pub radius: String,
    pub offset: String,
    pub roller: String,
    pub point: String,
}

#[derive(Clone)]
pub struct MotorDlg {
    pub edit: Option<u32>,
    pub joint: u32,
    pub coord: usize,
    pub velocity: bool,
    pub profile: usize,
    pub a: String,
    pub b: String,
    pub amp: String,
    pub period: String,
    pub phase: String,
    pub table: String,
}

#[derive(Clone)]
pub struct AnalysisDlg {
    pub edit: Option<usize>,
    pub name: String,
    pub start: String,
    pub end: String,
    pub rate: String,
    pub interference: usize,
    pub motors: Vec<(u32, bool)>,
}

#[derive(Clone)]
pub struct MeasureDlg {
    pub kind: usize,
    pub comp: u64,
    pub point: String,
    pub comp2: u64,
    pub point2: String,
    pub joint: u32,
    pub coord: usize,
    pub quantity: usize,
    pub axis: usize,
}

/// Playback of a run on the timeline.
#[derive(Clone)]
pub struct Playback {
    pub analysis: String,
    pub frame: f32,
    pub playing: bool,
    pub speed: f32,
    pub repeat: bool,
    pub shown: Option<usize>,
}

/// A point of a moving body being dragged in the graphics window.
#[derive(Clone, Copy)]
pub struct Grab {
    pub body: u64,
    pub local: V3,
    pub plane_p: V3,
    pub plane_n: V3,
}

#[derive(Default)]
pub struct MechUi {
    pub active: bool,
    pub tree: bool,
    pub joint: Option<JointDlg>,
    pub gear: Option<GearDlg>,
    pub cam: Option<CamDlg>,
    pub motor: Option<MotorDlg>,
    pub analysis: Option<AnalysisDlg>,
    pub play: Option<Playback>,
    pub measures: bool,
    pub measure_dlg: Option<MeasureDlg>,
    /// measures shown in the plot
    pub plotted: Vec<usize>,
    pub plot_run: String,
    pub dragging: bool,
    pub grab: Option<Grab>,
    pub job: Option<(String, Job<RunResult>)>,
    pub dof: Option<usize>,
    /// motion axes of the drag dialog (user units) for the sliders
    pub drag_values: HashMap<(u32, usize), f64>,
}

fn num(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse().ok()
}

fn fmt(v: f64) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s == "-0" {
        "0".into()
    } else {
        s.replace('.', ",")
    }
}

fn v3_text(v: V3) -> String {
    format!("{}; {}; {}", fmt(v.x), fmt(v.y), fmt(v.z))
}

fn parse_v3(s: &str) -> Option<V3> {
    let p: Vec<f64> = s.split(';').filter_map(num).collect();
    (p.len() == 3).then(|| V3::new(p[0], p[1], p[2]))
}

const PROFILES: [&str; 4] = ["Konstant", "Rampe", "Sinus", "Tabelle"];
const INTERF: [InterfMode; 3] = [InterfMode::None, InterfMode::Unconnected, InterfMode::All];
const QUANT: [Quantity; 3] = [Quantity::Position, Quantity::Velocity, Quantity::Acceleration];
const AXES: [Component3; 4] = [Component3::X, Component3::Y, Component3::Z, Component3::Magnitude];
const PLOT_COLORS: [Color32; 6] =
    [Color32::from_rgb(38, 104, 198), Color32::from_rgb(214, 56, 44), Color32::from_rgb(48, 150, 60), Color32::from_rgb(200, 130, 20), Color32::from_rgb(140, 84, 196), Color32::from_rgb(40, 150, 160)];

fn mech_window<'a>(title: &'a str, id: &str) -> egui::Window<'a> {
    egui::Window::new(RichText::new(title).strong()).id(egui::Id::new(id)).collapsible(false).resizable(false)
}

impl App {
    // ---------------------------------------------------------------- access

    fn mech(&self) -> Option<&mm::Mechanism> {
        self.asm.as_ref().filter(|a| a.editing.is_none()).map(|a| &a.data.mechanism)
    }

    fn mech_ctx(&self) -> Option<MechContext> {
        let a = self.asm.as_ref()?;
        Some(MechContext::from_asm(&a.data, &a.res))
    }

    pub fn mech_body_label(&self, id: u64) -> String {
        if id == GROUND {
            "Grund (Baugruppe)".into()
        } else {
            self.asm.as_ref().and_then(|a| a.data.component(id)).map(|c| format!("{} <{}>", c.part, id)).unwrap_or_else(|| format!("<{}>", id))
        }
    }

    fn joint_label(&self, id: u32) -> String {
        self.mech().and_then(|m| m.joint(id)).map(|j| format!("{} ({})", j.name, j.kind.name())).unwrap_or_default()
    }

    /// Changes the mechanism with undo; results stay unless `keep` is false.
    fn mech_commit(&mut self, label: &str, keep: bool, f: impl FnOnce(&mut mm::Mechanism, &AssemblyData)) {
        self.asm_commit(label, |d| {
            let snapshot = d.clone();
            f(&mut d.mechanism, &snapshot);
            if !keep {
                d.mechanism.results.clear();
            }
        });
        self.mech_update_dof();
    }

    pub fn mech_update_dof(&mut self) {
        let dof = self.mech_ctx().and_then(|ctx| {
            let m = self.mech()?;
            let s = Solver::new(m, &ctx);
            Some(s.dof(&s.state(&ctx)))
        });
        self.mech.dof = dof;
    }

    /// Shows the components at the given placements without changing the assembly.
    fn mech_show(&mut self, pls: &HashMap<u64, Placement>) {
        let Some(a) = &mut self.asm else { return };
        let mut old = vec![];
        for c in &mut a.data.components {
            if let Some(p) = pls.get(&c.id) {
                old.push((c.id, c.placement));
                c.placement = *p;
            }
        }
        a.res = am::regen(&a.data, &mut a.cache, &am::RegenOpts::default());
        for (id, p) in old {
            if let Some(c) = a.data.component_mut(id) {
                c.placement = p;
            }
        }
        self.result = a.res.display.clone();
    }

    /// Writes solved body placements into the assembly (the current position).
    fn mech_store(&mut self, bodies: &[u64], pl: &[Placement]) {
        let Some(a) = &mut self.asm else { return };
        for (b, p) in bodies.iter().zip(pl) {
            if let Some(c) = a.data.component_mut(*b) {
                c.placement = *p;
            }
        }
        self.dirty = true;
        a.res = am::regen(&a.data, &mut a.cache, &am::RegenOpts::default());
        self.result = a.res.display.clone();
    }

    fn mech_push_undo(&mut self) {
        if let Some(a) = &mut self.asm {
            a.undo.push(a.data.clone());
            a.redo.clear();
        }
    }

    // ---------------------------------------------------------------- open / close

    pub fn mech_open(&mut self) {
        if !self.in_asm() || self.placing() {
            self.say("Mechanismus ist in einer Baugruppe verfügbar (Platzierung vorher abschließen).", MsgKind::Warning);
            return;
        }
        // default ground: components placed by Default or Fix (or the first component)
        let needs_ground = self.mech().is_some_and(|m| m.is_empty());
        if needs_ground {
            let ground: Vec<u64> = {
                let a = self.asm.as_ref().unwrap();
                let g: Vec<u64> = a.data.components.iter().filter(|c| c.constraints.iter().any(|k| k.enabled && matches!(k.ty, am::AsmCType::Default | am::AsmCType::Fix))).map(|c| c.id).collect();
                if g.is_empty() {
                    a.data.components.first().map(|c| vec![c.id]).unwrap_or_default()
                } else {
                    g
                }
            };
            if let Some(a) = &mut self.asm {
                a.data.mechanism.ground = ground;
            }
        }
        self.mech.active = true;
        self.mech.tree = true;
        self.tab = Tab::Mech;
        self.mech_update_dof();
        self.say("Mechanismus: Körper mit Verbindungen verbinden, Servomotoren definieren und die Bewegung analysieren.", MsgKind::Info);
    }

    pub fn mech_close(&mut self) {
        let job = self.mech.job.take();
        if let Some((_, j)) = job {
            j.cancel();
        }
        self.mech = MechUi::default();
        self.tab = Tab::Model;
        self.asm_regenerate(false);
    }

    /// Keeps the application consistent with the window (closed with the assembly).
    pub fn mech_tick(&mut self, ctx: &egui::Context) {
        if self.mech.active && !self.in_asm() {
            self.mech = MechUi::default();
            return;
        }
        // finished analysis
        let done = self.mech.job.as_ref().and_then(|(n, j)| j.take().map(|r| (n.clone(), r)));
        if let Some((name, r)) = done {
            self.mech.job = None;
            match r {
                Ok(run) => {
                    let msg = run.message.clone();
                    let hits = run.hit_pairs().len();
                    let frames = run.times.len();
                    if let Some(a) = &mut self.asm {
                        a.data.mechanism.set_result(run);
                    }
                    self.dirty = true;
                    match msg {
                        Some(m) => self.say(m, MsgKind::Warning),
                        None => self.say(format!("Analyse {} abgeschlossen: {} Bilder.", name, frames), MsgKind::Success),
                    }
                    if hits > 0 {
                        self.say(format!("Durchdringung bei {} Komponentenpaar(en) während der Bewegung.", hits), MsgKind::Warning);
                    }
                    self.mech.play = Some(Playback { analysis: name.clone(), frame: 0.0, playing: true, speed: 1.0, repeat: true, shown: None });
                    self.mech.plot_run = name;
                }
                Err(e) => self.say(format!("Analyse fehlgeschlagen: {}", e), MsgKind::Error),
            }
        }
        if self.mech.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        // playback
        if let Some(p) = self.mech.play.clone() {
            let Some(run) = self.mech().and_then(|m| m.result(&p.analysis)).cloned() else {
                self.mech.play = None;
                return;
            };
            let n = run.times.len();
            if n == 0 {
                return;
            }
            let mut p = p;
            if p.playing {
                let dt = ctx.input(|i| i.stable_dt).min(0.1);
                let rate = if n > 1 { (n - 1) as f32 / (run.times[n - 1] - run.times[0]).max(1e-9) as f32 } else { 1.0 };
                p.frame += dt * rate * p.speed;
                if p.frame > (n - 1) as f32 {
                    if p.repeat {
                        p.frame = 0.0;
                    } else {
                        p.frame = (n - 1) as f32;
                        p.playing = false;
                    }
                }
                ctx.request_repaint();
            }
            let f = (p.frame.round() as usize).min(n - 1);
            if p.shown != Some(f) {
                if let Some(c) = self.mech_ctx() {
                    let pls = mm::frame_placements(&run, f, &c);
                    self.mech_show(&pls);
                }
                p.shown = Some(f);
            }
            self.mech.play = Some(p);
        }
    }

    // ---------------------------------------------------------------- ribbon

    pub fn mech_ribbon(&mut self, ui: &mut egui::Ui) {
        let busy = self.mech.job.is_some();
        let (nj, nm, na, nr) = self.mech().map(|m| (m.joints.len(), m.motors.len(), m.analyses.len(), m.results.len())).unwrap_or_default();
        group(ui, "Informationen", |ui| {
            if rich_tip(large(ui, Icon::Mechanism, "Mechanismus-\nbaum", true, self.mech.tree), Icon::Mechanism, "Mechanismusbaum", "Grund, Verbindungen, Zahnrad- und Kurvenpaare, Motoren, Analysen und Messungen mit den Freiheitsgraden.").clicked() {
                self.mech.tree = !self.mech.tree;
                self.mech_update_dof();
            }
        });
        group(ui, "Verbindungen", |ui| {
            if rich_tip(large(ui, Icon::MechJoint, "Verbindung", !busy, self.mech.joint.is_some()), Icon::MechJoint, "Verbindung", "Zwei Körper gelenkig verbinden: Stift, Schieber, Zylinder, Kugel, Starr oder Planar, mit Gelenkgrenzen.").clicked() {
                self.mech_new_joint();
            }
            stack(ui, |ui| {
                if small(ui, Icon::MechGear, "Zahnradpaar", nj >= 2 && !busy, self.mech.gear.is_some()).on_hover_text("Zwei Stift- oder Zylinderverbindungen (oder Ritzel und Zahnstange) über ein Übersetzungsverhältnis koppeln").clicked() {
                    self.mech_new_gear();
                }
                if small(ui, Icon::MechCam, "Kurvenpaar", nj >= 1 && !busy, self.mech.cam.is_some()).on_hover_text("Einen Stößel mit Rolle auf der Kontur einer Kurvenscheibe führen").clicked() {
                    self.mech_new_cam();
                }
                if small(ui, Icon::MechGround, "Grund festlegen", !busy, false).on_hover_text("Ausgewählte Komponenten als feststehend (Grund) festlegen oder lösen").clicked() {
                    self.mech_toggle_ground();
                }
            });
        });
        group(ui, "Antriebe", |ui| {
            if rich_tip(large(ui, Icon::MechServo, "Servomotor", nj >= 1 && !busy, self.mech.motor.is_some()), Icon::MechServo, "Servomotor", "Eine Bewegungsachse einer Verbindung über der Zeit antreiben: Position oder Geschwindigkeit, konstant, Rampe, Sinus oder Tabelle.").clicked() {
                self.mech_new_motor();
            }
        });
        group(ui, "Bewegung", |ui| {
            if rich_tip(large(ui, Icon::MechDrag, "Ziehen", nj >= 1 && !busy, self.mech.dragging), Icon::MechDrag, "Komponenten ziehen", "Einen beweglichen Körper im Grafikfenster entlang seiner Freiheitsgrade ziehen oder die Gelenkachsen über Schieberegler stellen.").clicked() {
                self.mech.dragging = !self.mech.dragging;
                self.mech.play = None;
                if self.mech.dragging {
                    self.mech_read_drag_values();
                    self.say("Ziehen: einen beweglichen Körper im Grafikfenster greifen und ziehen.", MsgKind::Prompt);
                }
            }
            if small(ui, Icon::MechHome, "Ausgangslage", nj >= 1 && !busy, false).on_hover_text("Alle Gelenkachsen auf die zusammengebaute Lage (0) zurückstellen").clicked() {
                self.mech_home();
            }
        });
        group(ui, "Analyse", |ui| {
            if rich_tip(large(ui, Icon::MechAnalysis, "Mechanismus-\nanalyse", !busy && nj >= 1, self.mech.analysis.is_some()), Icon::MechAnalysis, "Mechanismusanalyse", "Kinematische Analyse: die Zeit schrittweise durchlaufen, die Lagen lösen, Durchdringungen prüfen und als Animation aufzeichnen.").clicked() {
                self.mech_new_analysis();
            }
            if rich_tip(large(ui, Icon::MechPlayback, "Wiedergabe", nr > 0, self.mech.play.is_some()), Icon::MechPlayback, "Wiedergabe", "Ergebnisse einer Analyse auf der Zeitachse abspielen, Bild für Bild ansehen und Durchdringungen finden.").clicked() {
                self.mech_toggle_playback();
            }
            if rich_tip(large(ui, Icon::MechMeasure, "Messungen", true, self.mech.measures), Icon::MechMeasure, "Messungen", "Position, Geschwindigkeit und Beschleunigung von Punkten und Gelenkachsen als Diagramm über der Zeit.").clicked() {
                self.mech.measures = !self.mech.measures;
            }
        });
        let _ = (nm, na);
        group(ui, "Schließen", |ui| {
            if large(ui, Icon::Close, "Schließen", true, false).on_hover_text("Mechanismus schließen und zur Baugruppe zurückkehren").clicked() {
                self.mech_close();
            }
        });
    }

    // ---------------------------------------------------------------- commands

    pub fn mech_new_joint(&mut self) {
        let Some(m) = self.mech() else { return };
        let n = m.joints.len() + 1;
        let first_free = self.asm.as_ref().and_then(|a| a.data.components.iter().find(|c| !m.is_ground(c.id) && !m.drives(c.id)).map(|c| c.id)).unwrap_or(GROUND);
        let sel = self.tree_selection.iter().copied().find(|id| self.component(*id).is_some());
        let b = sel.unwrap_or(first_free);
        self.mech.joint = Some(JointDlg { edit: None, name: format!("Verbindung_{}", n), kind: 0, a: GROUND, b, reference: 0, origin: "0; 0; 0".into(), axis: "0; 0; 1".into(), limits: vec![] });
        self.say("Verbindung: Körper wählen und eine Achse (Zylinderfläche oder Achse im Grafikfenster) als Referenz.", MsgKind::Prompt);
    }

    fn mech_edit_joint(&mut self, id: u32) {
        let Some(j) = self.mech().and_then(|m| m.joint(id)).cloned() else { return };
        let pa = self.mech_ctx().map(|c| c.placement(j.a)).unwrap_or_default();
        let w = j.fa.to_world(&pa);
        let limits = j.kind.coords().iter().enumerate().map(|(i, _)| match j.limit(i) {
            Some([lo, hi]) => (true, fmt(lo), fmt(hi)),
            None => (false, "-90".into(), "90".into()),
        });
        self.mech.joint = Some(JointDlg {
            edit: Some(id),
            name: j.name.clone(),
            kind: mm::JOINT_KINDS.iter().position(|k| *k == j.kind).unwrap_or(0),
            a: j.a,
            b: j.b,
            reference: usize::MAX,
            origin: v3_text(w.o),
            axis: v3_text(w.z),
            limits: limits.collect(),
        });
    }

    fn mech_new_gear(&mut self) {
        let Some(m) = self.mech() else { return };
        let rot: Vec<u32> = m.joints.iter().filter(|j| matches!(j.kind, JointKind::Pin | JointKind::Cylinder | JointKind::Slider)).map(|j| j.id).collect();
        if rot.len() < 2 {
            self.say("Für ein Zahnradpaar werden zwei Stift-, Zylinder- oder Schieberverbindungen benötigt.", MsgKind::Warning);
            return;
        }
        self.mech.gear = Some(GearDlg { ja: rot[0], jb: rot[1], ra: "20".into(), rb: "40".into(), internal: false });
    }

    fn mech_new_cam(&mut self) {
        let Some(m) = self.mech() else { return };
        let Some(j) = m.joints.iter().find(|j| j.kind == JointKind::Pin) else {
            self.say("Die Kurvenscheibe braucht eine Stiftverbindung als Drehachse.", MsgKind::Warning);
            return;
        };
        let cam = if m.is_ground(j.b) { j.a } else { j.b };
        let follower = m.moving().into_iter().find(|b| *b != cam).unwrap_or(GROUND);
        let jid = j.id;
        self.mech.cam = Some(CamDlg { joint: jid, follower, from_geometry: false, radius: "30".into(), offset: "10".into(), roller: "5".into(), point: String::new() });
        self.mech_cam_default_point();
    }

    /// Contact point suggestion: the follower's box point nearest the cam axis.
    fn mech_cam_default_point(&mut self) {
        let Some(d) = self.mech.cam.clone() else { return };
        let Some(ctx) = self.mech_ctx() else { return };
        let Some(m) = self.mech() else { return };
        let Some(j) = m.joint(d.joint) else { return };
        let axis = j.fa.to_world(&ctx.placement(j.a));
        let a = self.asm.as_ref().unwrap();
        let p = a.data.component(d.follower).and_then(|c| a.res.parts.get(&c.part)).map(|part| {
            let pl = ctx.placement(d.follower);
            let b = part.topo.bbox;
            let mut best = (f64::INFINITY, axis.o);
            for k in 0..27 {
                let pick = |i: usize, lo: f64, hi: f64| [lo, (lo + hi) / 2.0, hi][i];
                let q = pl.point(V3::new(pick(k % 3, b.min.x, b.max.x), pick(k / 3 % 3, b.min.y, b.max.y), pick(k / 9, b.min.z, b.max.z)));
                let off = q - axis.o;
                let dist = (off - axis.z * off.dot(axis.z)).length();
                if dist < best.0 {
                    best = (dist, q);
                }
            }
            best.1
        });
        if let (Some(p), Some(c)) = (p, &mut self.mech.cam) {
            c.point = v3_text(p);
        }
    }

    fn mech_new_motor(&mut self) {
        let Some(m) = self.mech() else { return };
        let Some(j) = m.joints.iter().find(|j| !j.kind.coords().is_empty() && m.motor_on(j.id, 0).is_none()).or(m.joints.iter().find(|j| !j.kind.coords().is_empty())) else {
            self.say("Keine Verbindung mit einer Bewegungsachse vorhanden.", MsgKind::Warning);
            return;
        };
        let rot = j.kind.coords()[0].is_rot();
        self.mech.motor =
            Some(MotorDlg { edit: None, joint: j.id, coord: 0, velocity: true, profile: 0, a: if rot { "36".into() } else { "10".into() }, b: "0".into(), amp: "30".into(), period: "2".into(), phase: "0".into(), table: "0 0\n1 90\n2 0".into() });
    }

    fn mech_edit_motor(&mut self, id: u32) {
        let Some(mo) = self.mech().and_then(|m| m.motors.iter().find(|x| x.id == id)).cloned() else { return };
        let mut d = MotorDlg { edit: Some(id), joint: mo.joint, coord: mo.coord, velocity: mo.mode == MotorMode::Velocity, profile: 0, a: "0".into(), b: "0".into(), amp: "0".into(), period: "1".into(), phase: "0".into(), table: String::new() };
        match &mo.profile {
            Profile::Const { a } => d.a = fmt(*a),
            Profile::Ramp { a, b } => {
                d.profile = 1;
                d.a = fmt(*a);
                d.b = fmt(*b);
            }
            Profile::Sine { amp, period, phase, offset } => {
                d.profile = 2;
                d.amp = fmt(*amp);
                d.period = fmt(*period);
                d.phase = fmt(*phase);
                d.a = fmt(*offset);
            }
            Profile::Table { pts } => {
                d.profile = 3;
                d.table = pts.iter().map(|p| format!("{} {}", fmt(p[0]), fmt(p[1]))).collect::<Vec<_>>().join("\n");
            }
        }
        self.mech.motor = Some(d);
    }

    fn mech_new_analysis(&mut self) {
        let Some(m) = self.mech() else { return };
        let n = m.analyses.len() + 1;
        let motors = m.motors.iter().map(|mo| (mo.id, mo.enabled)).collect();
        self.mech.analysis = Some(AnalysisDlg { edit: None, name: format!("Analyse_{}", n), start: "0".into(), end: "2".into(), rate: "25".into(), interference: 1, motors });
    }

    fn mech_edit_analysis(&mut self, i: usize) {
        let Some(m) = self.mech() else { return };
        let Some(an) = m.analyses.get(i).cloned() else { return };
        let motors = m.motors.iter().map(|mo| (mo.id, if an.motors.is_empty() { mo.enabled } else { an.motors.contains(&mo.id) })).collect();
        self.mech.analysis = Some(AnalysisDlg {
            edit: Some(i),
            name: an.name.clone(),
            start: fmt(an.start),
            end: fmt(an.end),
            rate: fmt(an.rate),
            interference: INTERF.iter().position(|x| *x == an.interference).unwrap_or(1),
            motors,
        });
    }

    fn mech_toggle_playback(&mut self) {
        if self.mech.play.is_some() {
            self.mech.play = None;
            self.asm_regenerate(false);
            return;
        }
        let Some(name) = self.mech().and_then(|m| m.results.last()).map(|r| r.analysis.clone()) else { return };
        self.mech.dragging = false;
        self.mech.play = Some(Playback { analysis: name, frame: 0.0, playing: false, speed: 1.0, repeat: true, shown: None });
    }

    fn mech_toggle_ground(&mut self) {
        let ids: Vec<u64> = self.tree_selection.iter().copied().filter(|id| self.component(*id).is_some()).collect();
        if ids.is_empty() {
            self.say("Grund festlegen: zuerst Komponenten im Modellbaum wählen.", MsgKind::Prompt);
            return;
        }
        self.mech_commit("Grund geändert.", false, |m, _| {
            for id in ids {
                if m.ground.contains(&id) {
                    m.ground.retain(|g| *g != id);
                } else {
                    m.ground.push(id);
                }
            }
        });
    }

    fn mech_read_drag_values(&mut self) {
        let Some(ctx) = self.mech_ctx() else { return };
        let Some(m) = self.mech() else { return };
        let s = Solver::new(m, &ctx);
        let st = s.state(&ctx);
        let vals: HashMap<(u32, usize), f64> = m.coord_keys().into_iter().filter_map(|(j, c)| Some(((j, c), m.joint(j)?.kind.coords()[c].to_user(s.coord(&st, j, c)?)))).collect();
        self.mech.drag_values = vals;
    }

    /// Sets one motion axis (user units) and stores the new position.
    fn mech_set_axis(&mut self, joint: u32, coord: usize, value: f64) {
        let Some(ctx) = self.mech_ctx() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let s = Solver::new(&m, &ctx);
        let mut st = s.state(&ctx);
        let c = m.joint(joint).map(|j| j.kind.coords()[coord]).unwrap_or(mm::Coord::Trans);
        match s.set_coord(&mut st, joint, coord, c.to_int(value)) {
            Ok(stops) => {
                let bodies = s.bodies.clone();
                self.mech_store(&bodies, &st.pl);
                if !stops.is_empty() {
                    self.say("Gelenkgrenze erreicht.", MsgKind::Info);
                }
            }
            Err(e) => self.say(format!("Diese Lage ist nicht erreichbar: {}", e), MsgKind::Warning),
        }
        self.mech_read_drag_values();
    }

    fn mech_home(&mut self) {
        let Some(ctx) = self.mech_ctx() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let s = Solver::new(&m, &ctx);
        let mut st = s.state(&ctx);
        let keys = m.coord_keys();
        // small steps towards zero on every axis
        let start: Vec<f64> = keys.iter().map(|&(j, c)| s.coord(&st, j, c).unwrap_or(0.0)).collect();
        let n = 24;
        for k in 1..=n {
            let w = 1.0 - k as f64 / n as f64;
            let holds: Vec<mm::Hold> = keys.iter().zip(&start).map(|(&(j, c), v)| mm::Hold { joint: j, coord: c, value: v * w }).collect();
            if s.solve(&mut st, &holds).is_err() {
                // over-determined: fall back to the driven axes only
                let holds: Vec<mm::Hold> = holds.into_iter().filter(|h| m.motor_on(h.joint, h.coord).is_some()).collect();
                if s.solve(&mut st, &holds).is_err() {
                    self.say("Die Ausgangslage konnte nicht hergestellt werden.", MsgKind::Warning);
                    return;
                }
            }
        }
        self.mech_push_undo();
        let bodies = s.bodies.clone();
        self.mech_store(&bodies, &st.pl);
        self.mech_read_drag_values();
        self.say("Mechanismus in die Ausgangslage gestellt.", MsgKind::Success);
    }

    // ---------------------------------------------------------------- graphics window

    /// Mechanism drag in the graphics window; returns true when it took the pointer.
    pub fn mech_viewport_drag(&mut self, resp: &egui::Response, rect: egui::Rect, alt: bool) -> bool {
        if !self.mech.active || !self.mech.dragging || self.tab != Tab::Mech || alt {
            return false;
        }
        let size = self.viewport_size;
        let local = |p: egui::Pos2| (p.x - rect.min.x, p.y - rect.min.y);
        if resp.drag_started_by(egui::PointerButton::Primary) {
            self.mech.grab = None;
            let Some(origin) = resp.ctx.input(|i| i.pointer.press_origin()) else { return false };
            let (o, d) = self.camera.ray(local(origin), size);
            let Some(a) = &self.asm else { return false };
            let t = &a.res.display.topo;
            if let Some((tt, pi, ..)) = t.ray_hit(o, d, 0.0) {
                let hit = o + d * tt;
                if let Some(comp) = a.res.comp_of_tag(t.tags[pi]) {
                    let moving = a.data.mechanism.drives(comp);
                    if moving {
                        let pl = a.res.placements.get(&comp).copied().unwrap_or_default();
                        self.mech.grab = Some(Grab { body: comp, local: pl.inverse().point(hit), plane_p: hit, plane_n: self.camera.back() });
                        self.mech_push_undo();
                    } else {
                        self.say("Dieser Körper ist Grund oder nicht verbunden und lässt sich nicht ziehen.", MsgKind::Info);
                    }
                }
            }
            return true;
        }
        let Some(g) = self.mech.grab else { return resp.dragged_by(egui::PointerButton::Primary) };
        if resp.drag_stopped() {
            self.mech.grab = None;
            self.mech_read_drag_values();
            return true;
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            let Some(now) = resp.hover_pos().or(resp.ctx.input(|i| i.pointer.latest_pos())) else { return true };
            let (o, d) = self.camera.ray(local(now), size);
            let den = d.dot(g.plane_n);
            if den.abs() < 1e-9 {
                return true;
            }
            let target = o + d * ((g.plane_p - o).dot(g.plane_n) / den);
            let (Some(ctx), Some(m)) = (self.mech_ctx(), self.mech().cloned()) else { return true };
            let s = Solver::new(&m, &ctx);
            let mut st = s.state(&ctx);
            match s.drag(&mut st, g.body, g.local, target, &[]) {
                Ok(_) => {
                    let bodies = s.bodies.clone();
                    self.mech_store(&bodies, &st.pl);
                }
                Err(_) => {}
            }
            return true;
        }
        false
    }

    /// Joint symbols and the measured points drawn over the model.
    pub fn mech_overlay(&self, painter: &egui::Painter, rect: egui::Rect) {
        if !self.mech.active {
            return;
        }
        let (Some(m), Some(ctx)) = (self.mech(), self.mech_ctx()) else { return };
        let proj = self.camera.projector(self.viewport_size);
        let to = |p: V3| proj.project(p).map(|(x, y, _)| pos2(rect.min.x + x, rect.min.y + y));
        let ink = Color32::from_rgb(20, 90, 200);
        let len = self.result.topo.bbox.diagonal().max(10.0) * 0.06;
        for j in m.joints.iter().filter(|j| j.enabled) {
            let f = j.fb.to_world(&ctx.placement(j.b));
            let Some(c) = to(f.o) else { continue };
            match j.kind {
                JointKind::Pin | JointKind::Cylinder => {
                    painter.circle_stroke(c, 7.0, Stroke::new(2.0_f32, ink));
                    if let (Some(a), Some(b)) = (to(f.o - f.z * len), to(f.o + f.z * len)) {
                        painter.line_segment([a, b], Stroke::new(1.5_f32, ink));
                    }
                }
                JointKind::Slider => {
                    if let (Some(a), Some(b)) = (to(f.o - f.z * len * 1.5), to(f.o + f.z * len * 1.5)) {
                        painter.line_segment([a, b], Stroke::new(2.0_f32, ink));
                        painter.circle_filled(a, 3.0, ink);
                        painter.circle_filled(b, 3.0, ink);
                    }
                    painter.rect_stroke(egui::Rect::from_center_size(c, vec2(12.0, 8.0)), 1.0, Stroke::new(2.0_f32, ink), egui::StrokeKind::Middle);
                }
                JointKind::Ball => {
                    painter.circle_filled(c, 6.0, ink);
                    painter.circle_stroke(c, 9.0, Stroke::new(1.2_f32, ink));
                }
                JointKind::Rigid => {
                    painter.rect_filled(egui::Rect::from_center_size(c, vec2(9.0, 9.0)), 1.0, ink);
                }
                JointKind::Planar => {
                    painter.rect_stroke(egui::Rect::from_center_size(c, vec2(16.0, 16.0)), 0.0, Stroke::new(1.5_f32, ink), egui::StrokeKind::Middle);
                }
            }
            let motor = m.motors.iter().any(|mo| mo.enabled && mo.joint == j.id);
            if motor {
                painter.text(c + vec2(9.0, -9.0), egui::Align2::LEFT_BOTTOM, "M", egui::FontId::proportional(12.0), Color32::from_rgb(200, 40, 30));
            }
        }
        for me in &m.measures {
            if let MeasureKind::Point { comp, p, .. } = me.kind {
                if let Some(c) = to(ctx.placement(comp).point(p)) {
                    painter.circle_filled(c, 4.0, Color32::from_rgb(214, 56, 44));
                    painter.text(c + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, &me.name, egui::FontId::proportional(11.0), Color32::from_rgb(150, 30, 20));
                }
            }
        }
        // interference of the frame on screen
        if let Some(p) = &self.mech.play {
            if let (Some(run), Some(f)) = (m.result(&p.analysis), p.shown) {
                for h in run.hits.iter().filter(|h| h.frame == f) {
                    for id in [h.a, h.b] {
                        if let Some(c) = self.asm.as_ref().and_then(|a| a.res.spans.get(&id)).map(|s| s.bbox.center()).and_then(to) {
                            painter.circle_stroke(c, 14.0, Stroke::new(2.5_f32, Color32::from_rgb(220, 30, 30)));
                        }
                    }
                }
            }
        }
        if let Some(g) = self.mech.grab {
            if let Some(c) = self.asm.as_ref().and_then(|a| a.res.placements.get(&g.body)).map(|pl| pl.point(g.local)).and_then(to) {
                painter.circle_filled(c, 4.0, Color32::from_rgb(250, 170, 30));
            }
        }
    }

    /// A pick in the graphics window while the joint dialog waits for a reference.
    pub fn mech_pick(&mut self, item: Option<Pick>) -> bool {
        if !self.mech.active || self.tab != Tab::Mech {
            return false;
        }
        let Some(dlg) = self.mech.joint.clone() else { return false };
        let Some(it) = item else { return true };
        let Some(a) = &self.asm else { return true };
        let r = &a.res.display;
        let found: Option<(JFrame, Option<u64>)> = match it {
            Pick::Face(f) => {
                let t = &r.topo;
                let owner = a.res.comp_of_tag(t.face_tag(f));
                if let Some((p, d, _)) = t.surface_axis(f) {
                    Some((JFrame::from_axis(p, d), owner))
                } else if t.faces[f].planar {
                    Some((JFrame::from_axis(t.faces[f].center, t.faces[f].normal), owner))
                } else {
                    None
                }
            }
            Pick::Axis(id) => r.axes.iter().find(|x| x.id == id).map(|x| (JFrame::from_axis(x.point, x.dir), am::split_datum_id(id).0)),
            Pick::Point(id) => r.points.iter().find(|x| x.id == id).map(|x| (JFrame::from_axis(x.p, parse_v3(&dlg.axis).unwrap_or(V3::Z)), am::split_datum_id(id).0)),
            _ => None,
        };
        let Some((f, owner)) = found else {
            self.say("Als Referenz eine Zylinderfläche, eine ebene Fläche, eine Achse oder einen Punkt wählen.", MsgKind::Warning);
            return true;
        };
        if let Some(d) = &mut self.mech.joint {
            d.origin = v3_text(f.o);
            d.axis = v3_text(f.z);
            d.reference = usize::MAX;
            if let Some(o) = owner {
                if o != d.a && o != d.b {
                    d.b = o;
                }
            }
        }
        true
    }

    // ---------------------------------------------------------------- references

    fn mech_refs(&self, a_id: u64, b_id: u64, kind: JointKind) -> Vec<RefItem> {
        let mut out = vec![];
        let Some(a) = &self.asm else { return out };
        let r = &a.res.display;
        let t = &r.topo;
        for id in [b_id, a_id] {
            if id == GROUND {
                continue;
            }
            let label = self.mech_body_label(id);
            let mut k = 0;
            for f in 0..t.faces.len() {
                if a.res.comp_of_tag(t.face_tag(f)) != Some(id) {
                    continue;
                }
                if kind == JointKind::Planar {
                    if t.faces[f].planar && t.faces[f].area > 1.0 {
                        k += 1;
                        out.push(RefItem { label: format!("{}: Ebene Fläche {} (n = {})", label, k, v3_text(t.faces[f].normal)), frame: JFrame::from_axis(t.faces[f].center, t.faces[f].normal) });
                    }
                } else if let Some((p, d, rad)) = t.surface_axis(f) {
                    // one entry per distinct axis
                    if out.iter().any(|x: &RefItem| x.frame.z.cross(d).length() < 1e-6 && (x.frame.o - p).cross(d).length() < 1e-4) {
                        continue;
                    }
                    k += 1;
                    out.push(RefItem { label: format!("{}: Zylinderachse Ø{}", label, fmt(rad * 2.0)), frame: JFrame::from_axis(p, d) });
                }
            }
            for ax in r.axes.iter().filter(|x| am::split_datum_id(x.id).0 == Some(id)) {
                out.push(RefItem { label: format!("{}: Achse {}", label, ax.name), frame: JFrame::from_axis(ax.point, ax.dir) });
            }
            for pt in r.points.iter().filter(|x| am::split_datum_id(x.id).0 == Some(id)) {
                out.push(RefItem { label: format!("{}: Punkt {}", label, pt.name), frame: JFrame::from_axis(pt.p, V3::Z) });
            }
        }
        for (n, d) in [("X", V3::X), ("Y", V3::Y), ("Z", V3::Z)] {
            out.push(RefItem { label: format!("Baugruppenachse {} durch den Ursprung", n), frame: JFrame::from_axis(V3::ZERO, d) });
        }
        out
    }

    // ---------------------------------------------------------------- windows

    pub fn mech_windows(&mut self, ctx: &egui::Context) {
        self.mech_tick(ctx);
        if !self.mech.active {
            return;
        }
        if self.mech.tree {
            self.mech_tree_window(ctx);
        }
        if self.mech.joint.is_some() {
            self.mech_joint_window(ctx);
        }
        if self.mech.gear.is_some() {
            self.mech_gear_window(ctx);
        }
        if self.mech.cam.is_some() {
            self.mech_cam_window(ctx);
        }
        if self.mech.motor.is_some() {
            self.mech_motor_window(ctx);
        }
        if self.mech.analysis.is_some() {
            self.mech_analysis_window(ctx);
        }
        if self.mech.dragging {
            self.mech_drag_window(ctx);
        }
        if self.mech.play.is_some() {
            self.mech_playback_window(ctx);
        }
        if self.mech.measures {
            self.mech_measures_window(ctx);
        }
        if self.mech.measure_dlg.is_some() {
            self.mech_measure_dlg(ctx);
        }
    }

    fn mech_tree_window(&mut self, ctx: &egui::Context) {
        let Some(m) = self.mech().cloned() else { return };
        let mut open = true;
        let mut act: Option<Box<dyn FnOnce(&mut App)>> = None;
        let names: HashMap<u64, String> = self.asm.as_ref().map(|a| a.data.components.iter().map(|c| (c.id, self.mech_body_label(c.id))).collect()).unwrap_or_default();
        let name = |id: u64| if id == GROUND { "Grund".to_string() } else { names.get(&id).cloned().unwrap_or_default() };
        let dof = self.mech.dof;
        egui::Window::new(RichText::new("Mechanismusbaum").strong()).id(egui::Id::new("mech_tree")).open(&mut open).default_pos(pos2(8.0, 170.0)).default_width(300.0).resizable(true).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} beweglich(e) Körper", m.moving().len())));
                if let Some(d) = dof {
                    ui.label(RichText::new(format!("· {} Freiheitsgrad(e)", d)).strong().color(if d == 0 { Color32::from_rgb(190, 120, 0) } else { Color32::from_rgb(20, 120, 50) }));
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                egui::CollapsingHeader::new(RichText::new(format!("Grund ({})", m.ground.len() + 1)).strong()).default_open(true).show(ui, |ui| {
                    ui.label("Baugruppe");
                    for g in &m.ground {
                        ui.label(name(*g));
                    }
                });
                egui::CollapsingHeader::new(RichText::new(format!("Verbindungen ({})", m.joints.len())).strong()).default_open(true).show(ui, |ui| {
                    for j in &m.joints {
                        ui.horizontal(|ui| {
                            let lim = if j.limits.iter().any(|l| l.is_some()) { " · Grenzen" } else { "" };
                            let r = ui.selectable_label(false, format!("{} ({}){}", j.name, j.kind.name(), lim)).on_hover_text(mm::joint_summary(&m, j, &name));
                            let id = j.id;
                            if r.clicked() {
                                act = Some(Box::new(move |s: &mut App| s.mech_edit_joint(id)));
                            }
                            r.context_menu(|ui| {
                                if ui.button("Editieren").clicked() {
                                    act = Some(Box::new(move |s: &mut App| s.mech_edit_joint(id)));
                                    ui.close_menu();
                                }
                                if ui.button("Löschen").clicked() {
                                    act = Some(Box::new(move |s: &mut App| s.mech_commit("Verbindung gelöscht.", false, |m, _| m.remove_joint(id))));
                                    ui.close_menu();
                                }
                            });
                        });
                    }
                });
                if !m.gears.is_empty() || !m.cams.is_empty() {
                    egui::CollapsingHeader::new(RichText::new(format!("Zahnrad- und Kurvenpaare ({})", m.gears.len() + m.cams.len())).strong()).default_open(true).show(ui, |ui| {
                        for g in &m.gears {
                            let id = g.id;
                            ui.selectable_label(false, format!("{} (i = {})", g.name, fmt(g.ratio()))).context_menu(|ui| {
                                if ui.button("Löschen").clicked() {
                                    act = Some(Box::new(move |s: &mut App| s.mech_commit("Zahnradpaar gelöscht.", false, |m, _| m.gears.retain(|x| x.id != id))));
                                    ui.close_menu();
                                }
                            });
                        }
                        for c in &m.cams {
                            let id = c.id;
                            ui.selectable_label(false, format!("{} ({})", c.name, c.profile.name())).context_menu(|ui| {
                                if ui.button("Löschen").clicked() {
                                    act = Some(Box::new(move |s: &mut App| s.mech_commit("Kurvenpaar gelöscht.", false, |m, _| m.cams.retain(|x| x.id != id))));
                                    ui.close_menu();
                                }
                            });
                        }
                    });
                }
                egui::CollapsingHeader::new(RichText::new(format!("Servomotoren ({})", m.motors.len())).strong()).default_open(true).show(ui, |ui| {
                    for mo in &m.motors {
                        let id = mo.id;
                        let unit = m.joint(mo.joint).and_then(|j| j.kind.coords().get(mo.coord)).map(|c| c.unit()).unwrap_or("");
                        let what = if mo.mode == MotorMode::Velocity { format!("{}/s", unit) } else { unit.to_string() };
                        let r = ui.selectable_label(false, format!("{} → {} · {} [{}]", mo.name, m.joint(mo.joint).map(|j| j.name.as_str()).unwrap_or("?"), mo.profile.name(), what));
                        if r.clicked() {
                            act = Some(Box::new(move |s: &mut App| s.mech_edit_motor(id)));
                        }
                        r.context_menu(|ui| {
                            if ui.button("Löschen").clicked() {
                                act = Some(Box::new(move |s: &mut App| s.mech_commit("Servomotor gelöscht.", false, |m, _| m.motors.retain(|x| x.id != id))));
                                ui.close_menu();
                            }
                        });
                    }
                });
                egui::CollapsingHeader::new(RichText::new(format!("Analysen ({})", m.analyses.len())).strong()).default_open(true).show(ui, |ui| {
                    for (i, an) in m.analyses.iter().enumerate() {
                        let res = m.result(&an.name);
                        let state = match res {
                            Some(r) if r.complete() => format!(" · {} Bilder", r.times.len()),
                            Some(_) => " · unvollständig".into(),
                            None => String::new(),
                        };
                        let r = ui.selectable_label(false, format!("{} ({} s){}", an.name, fmt(an.end - an.start), state));
                        if r.clicked() {
                            act = Some(Box::new(move |s: &mut App| s.mech_edit_analysis(i)));
                        }
                        let name = an.name.clone();
                        r.context_menu(|ui| {
                            if res.is_some() && ui.button("Wiedergabe").clicked() {
                                let n = name.clone();
                                act = Some(Box::new(move |s: &mut App| s.mech.play = Some(Playback { analysis: n, frame: 0.0, playing: true, speed: 1.0, repeat: true, shown: None })));
                                ui.close_menu();
                            }
                            if ui.button("Löschen").clicked() {
                                let n = name.clone();
                                act = Some(Box::new(move |s: &mut App| {
                                    s.mech.play = None;
                                    s.mech_commit("Analyse gelöscht.", true, |m, _| {
                                        m.analyses.retain(|a| a.name != n);
                                        m.results.retain(|r| r.analysis != n);
                                    })
                                }));
                                ui.close_menu();
                            }
                        });
                    }
                });
                egui::CollapsingHeader::new(RichText::new(format!("Messungen ({})", m.measures.len())).strong()).default_open(false).show(ui, |ui| {
                    for me in &m.measures {
                        ui.label(format!("{} ({}, {})", me.name, me.quantity.name(), me.unit(&m)));
                    }
                });
            });
        });
        if let Some(f) = act {
            f(self);
        }
        if !open {
            self.mech.tree = false;
        }
    }

    fn mech_joint_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.mech.joint.clone() else { return };
        let comps: Vec<u64> = std::iter::once(GROUND).chain(self.asm.as_ref().map(|a| a.data.components.iter().filter(|c| !c.suppressed).map(|c| c.id).collect::<Vec<_>>()).unwrap_or_default()).collect();
        let labels: Vec<String> = comps.iter().map(|c| self.mech_body_label(*c)).collect();
        let kind = mm::JOINT_KINDS[d.kind];
        let refs = self.mech_refs(d.a, d.b, kind);
        let (mut ok, mut cancel) = (false, false);
        mech_window(if d.edit.is_some() { "Verbindung editieren" } else { "Verbindung definieren" }, "mech_joint").default_pos(pos2(340.0, 170.0)).show(ctx, |ui| {
            egui::Grid::new("mj_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut d.name);
                ui.end_row();
                ui.label("Typ");
                egui::ComboBox::from_id_salt("mj_kind").selected_text(kind.name()).width(200.0).show_ui(ui, |ui| {
                    for (i, k) in mm::JOINT_KINDS.iter().enumerate() {
                        ui.selectable_value(&mut d.kind, i, k.name()).on_hover_text(k.hint());
                    }
                });
                ui.end_row();
                for (lab, which) in [("Körper 1", 0), ("Körper 2", 1)] {
                    ui.label(lab);
                    let cur = if which == 0 { d.a } else { d.b };
                    let ci = comps.iter().position(|c| *c == cur).unwrap_or(0);
                    egui::ComboBox::from_id_salt(("mj_body", which)).selected_text(labels[ci].clone()).width(200.0).show_ui(ui, |ui| {
                        for (i, c) in comps.iter().enumerate() {
                            let mut v = cur;
                            if ui.selectable_value(&mut v, *c, &labels[i]).clicked() {
                                if which == 0 {
                                    d.a = v;
                                } else {
                                    d.b = v;
                                }
                            }
                        }
                    });
                    ui.end_row();
                }
                ui.label(if kind.needs_axis() { "Achse" } else { "Punkt" });
                let cur = if d.reference < refs.len() { refs[d.reference].label.clone() } else { "Benutzerdefiniert / im Grafikfenster gewählt".into() };
                egui::ComboBox::from_id_salt("mj_ref").selected_text(cur).width(260.0).show_ui(ui, |ui| {
                    for (i, r) in refs.iter().enumerate() {
                        if ui.selectable_label(d.reference == i, &r.label).clicked() {
                            d.reference = i;
                            d.origin = v3_text(r.frame.o);
                            d.axis = v3_text(r.frame.z);
                        }
                    }
                });
                ui.end_row();
                ui.label("Ursprung (x; y; z)");
                if ui.text_edit_singleline(&mut d.origin).changed() {
                    d.reference = usize::MAX;
                }
                ui.end_row();
                ui.label(if kind == JointKind::Planar { "Ebenennormale" } else { "Richtung" });
                if ui.add_enabled(kind.needs_axis(), egui::TextEdit::singleline(&mut d.axis)).changed() {
                    d.reference = usize::MAX;
                }
                ui.end_row();
            });
            ui.label(RichText::new(kind.hint()).italics().color(Color32::from_rgb(92, 98, 108)));
            let coords = kind.coords();
            d.limits.resize(coords.len(), (false, "-90".into(), "90".into()));
            if !coords.is_empty() {
                ui.separator();
                ui.label(RichText::new("Gelenkgrenzen (bezogen auf die zusammengebaute Lage)").strong());
                for (i, c) in coords.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (on, lo, hi) = &mut d.limits[i];
                        ui.checkbox(on, format!("{} [{}]", c.name(), c.unit()));
                        ui.add_enabled(*on, egui::TextEdit::singleline(lo).desired_width(56.0));
                        ui.label("bis");
                        ui.add_enabled(*on, egui::TextEdit::singleline(hi).desired_width(56.0));
                    });
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.add_enabled(d.a != d.b, egui::Button::new("OK")).clicked() {
                    ok = true;
                }
                if ui.button("Abbrechen").clicked() {
                    cancel = true;
                }
                if d.a == d.b {
                    ui.label(RichText::new("Zwei verschiedene Körper wählen.").color(Color32::from_rgb(200, 36, 28)));
                }
            });
        });
        if cancel {
            self.mech.joint = None;
            return;
        }
        if ok {
            let (Some(o), Some(z)) = (parse_v3(&d.origin), parse_v3(&d.axis).filter(|v| v.length() > 1e-9)) else {
                self.say("Ursprung und Richtung als x; y; z eingeben.", MsgKind::Error);
                self.mech.joint = Some(d);
                return;
            };
            let Some(ctx) = self.mech_ctx() else { return };
            let world = JFrame::from_axis(o, z);
            let kind = mm::JOINT_KINDS[d.kind];
            let limits: Vec<Option<[f64; 2]>> = d.limits.iter().map(|(on, lo, hi)| if *on { num(lo).zip(num(hi)).map(|(a, b)| [a.min(b), a.max(b)]) } else { None }).collect();
            let (pa, pb) = (ctx.placement(d.a), ctx.placement(d.b));
            let edit = d.edit;
            let name = d.name.clone();
            let (a, b) = (d.a, d.b);
            self.mech.joint = None;
            self.mech_commit(if edit.is_some() { "Verbindung geändert." } else { "Verbindung erzeugt." }, false, move |m, _| {
                let id = edit.unwrap_or_else(|| m.new_id());
                let mut j = Joint::new(id, &name, kind, a, b, world, &pa, &pb);
                j.limits = limits;
                match m.joint_mut(id) {
                    Some(old) => {
                        if old.kind != kind {
                            m.motors.retain(|x| x.joint != id);
                        }
                        *m.joint_mut(id).unwrap() = j;
                    }
                    None => m.joints.push(j),
                }
            });
            if let Some(dof) = self.mech.dof {
                self.say(format!("Mechanismus hat {} Freiheitsgrad(e).", dof), MsgKind::Info);
            }
            return;
        }
        self.mech.joint = Some(d);
    }

    fn mech_gear_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.mech.gear.clone() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let cands: Vec<u32> = m.joints.iter().filter(|j| matches!(j.kind, JointKind::Pin | JointKind::Cylinder | JointKind::Slider)).map(|j| j.id).collect();
        let (mut ok, mut cancel) = (false, false);
        mech_window("Zahnradpaar", "mech_gear").default_pos(pos2(340.0, 170.0)).show(ctx, |ui| {
            egui::Grid::new("mg").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                for (lab, which) in [("Rad 1 (Verbindung)", 0), ("Rad 2 (Verbindung)", 1)] {
                    ui.label(lab);
                    let cur = if which == 0 { d.ja } else { d.jb };
                    egui::ComboBox::from_id_salt(("mg_j", which)).selected_text(self.joint_label(cur)).width(220.0).show_ui(ui, |ui| {
                        for j in &cands {
                            if ui.selectable_label(cur == *j, self.joint_label(*j)).clicked() {
                                if which == 0 {
                                    d.ja = *j;
                                } else {
                                    d.jb = *j;
                                }
                            }
                        }
                    });
                    ui.end_row();
                    let slider = m.joint(cur).is_some_and(|j| j.kind == JointKind::Slider);
                    ui.label(if slider { "Zahnstange" } else { "Teilkreisradius [mm]" });
                    let t = if which == 0 { &mut d.ra } else { &mut d.rb };
                    ui.add_enabled(!slider, egui::TextEdit::singleline(t).desired_width(80.0));
                    ui.end_row();
                }
            });
            ui.checkbox(&mut d.internal, "Innenverzahnung / gleicher Drehsinn");
            if let (Some(a), Some(b)) = (num(&d.ra), num(&d.rb)) {
                ui.label(RichText::new(format!("Übersetzung i = {}", fmt(a / b.max(1e-9)))).italics());
            }
            ui.horizontal(|ui| {
                ok = ui.add_enabled(d.ja != d.jb, egui::Button::new("OK")).clicked();
                cancel = ui.button("Abbrechen").clicked();
            });
        });
        if cancel {
            self.mech.gear = None;
            return;
        }
        if ok {
            let (ra, rb) = (num(&d.ra).unwrap_or(1.0).max(1e-6), num(&d.rb).unwrap_or(1.0).max(1e-6));
            self.mech.gear = None;
            self.mech_commit("Zahnradpaar erzeugt.", false, move |m, _| {
                let id = m.new_id();
                let n = format!("Zahnradpaar_{}", m.gears.len() + 1);
                m.gears.push(GearPair { id, name: n, ja: d.ja, jb: d.jb, ra, rb, internal: d.internal, enabled: true });
            });
            return;
        }
        self.mech.gear = Some(d);
    }

    fn mech_cam_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.mech.cam.clone() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let pins: Vec<u32> = m.joints.iter().filter(|j| j.kind == JointKind::Pin).map(|j| j.id).collect();
        let bodies: Vec<u64> = self.asm.as_ref().map(|a| a.data.components.iter().map(|c| c.id).collect()).unwrap_or_default();
        let (mut ok, mut cancel, mut repoint) = (false, false, false);
        mech_window("Kurvenpaar", "mech_cam").default_pos(pos2(340.0, 170.0)).show(ctx, |ui| {
            egui::Grid::new("mc").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Kurvenscheibe (Drehachse)");
                egui::ComboBox::from_id_salt("mc_j").selected_text(self.joint_label(d.joint)).width(220.0).show_ui(ui, |ui| {
                    for j in &pins {
                        if ui.selectable_label(d.joint == *j, self.joint_label(*j)).clicked() {
                            d.joint = *j;
                            repoint = true;
                        }
                    }
                });
                ui.end_row();
                ui.label("Stößel");
                egui::ComboBox::from_id_salt("mc_f").selected_text(self.mech_body_label(d.follower)).width(220.0).show_ui(ui, |ui| {
                    for b in &bodies {
                        if ui.selectable_label(d.follower == *b, self.mech_body_label(*b)).clicked() {
                            d.follower = *b;
                            repoint = true;
                        }
                    }
                });
                ui.end_row();
                ui.label("Kontur");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut d.from_geometry, false, "Exzenterscheibe");
                    ui.radio_value(&mut d.from_geometry, true, "Aus der Geometrie");
                });
                ui.end_row();
                ui.label("Scheibenradius [mm]");
                ui.add_enabled(!d.from_geometry, egui::TextEdit::singleline(&mut d.radius).desired_width(80.0));
                ui.end_row();
                ui.label("Exzentrizität [mm]");
                ui.add_enabled(!d.from_geometry, egui::TextEdit::singleline(&mut d.offset).desired_width(80.0));
                ui.end_row();
                ui.label("Rollenradius [mm]");
                ui.add(egui::TextEdit::singleline(&mut d.roller).desired_width(80.0));
                ui.end_row();
                ui.label("Rollenmittelpunkt (Welt)");
                ui.text_edit_singleline(&mut d.point);
                ui.end_row();
            });
            ui.label(RichText::new("Die Exzentrizität wird entlang der x-Richtung der Drehachse in der aktuellen Lage gemessen.").italics().color(Color32::from_rgb(92, 98, 108)));
            ui.horizontal(|ui| {
                ok = ui.button("OK").clicked();
                cancel = ui.button("Abbrechen").clicked();
            });
        });
        if cancel {
            self.mech.cam = None;
            return;
        }
        if repoint {
            self.mech.cam = Some(d);
            self.mech_cam_default_point();
            return;
        }
        if ok {
            let Some(ctx) = self.mech_ctx() else { return };
            let Some(j) = m.joint(d.joint).cloned() else { return };
            let cam = if m.is_ground(j.b) { j.a } else { j.b };
            let frame = if cam == j.b { j.fb } else { j.fa };
            let Some(pw) = parse_v3(&d.point) else {
                self.say("Rollenmittelpunkt als x; y; z eingeben.", MsgKind::Error);
                self.mech.cam = Some(d);
                return;
            };
            let roller = num(&d.roller).unwrap_or(0.0).max(0.0);
            let profile = if d.from_geometry {
                let part = self.asm.as_ref().and_then(|a| a.data.component(cam).and_then(|c| a.res.parts.get(&c.part)).cloned());
                let Some(part) = part else { return };
                // section through the follower point's height
                let mut f = frame;
                let lp = ctx.placement(cam).inverse().point(pw);
                f.o += f.z * (lp - f.o).dot(f.z);
                CamProfile::Polar { radii: mm::profile_from_part(&part.polys, &f, 360) }
            } else {
                CamProfile::Eccentric { radius: num(&d.radius).unwrap_or(30.0), offset: num(&d.offset).unwrap_or(0.0) }
            };
            let point = ctx.placement(d.follower).inverse().point(pw);
            let follower = d.follower;
            self.mech.cam = None;
            self.mech_commit("Kurvenpaar erzeugt.", false, move |m, _| {
                let id = m.new_id();
                let n = format!("Kurvenpaar_{}", m.cams.len() + 1);
                m.cams.push(CamPair { id, name: n, cam, frame, profile, follower, point, roller, enabled: true });
            });
            return;
        }
        self.mech.cam = Some(d);
    }

    fn mech_motor_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.mech.motor.clone() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let cands: Vec<u32> = m.joints.iter().filter(|j| !j.kind.coords().is_empty()).map(|j| j.id).collect();
        let coords = m.joint(d.joint).map(|j| j.kind.coords().to_vec()).unwrap_or_default();
        d.coord = d.coord.min(coords.len().saturating_sub(1));
        let unit = coords.get(d.coord).map(|c| c.unit()).unwrap_or("");
        let (mut ok, mut cancel) = (false, false);
        mech_window(if d.edit.is_some() { "Servomotor editieren" } else { "Servomotor" }, "mech_motor").default_pos(pos2(340.0, 170.0)).show(ctx, |ui| {
            egui::Grid::new("mm").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Angetriebene Verbindung");
                egui::ComboBox::from_id_salt("mm_j").selected_text(self.joint_label(d.joint)).width(220.0).show_ui(ui, |ui| {
                    for j in &cands {
                        if ui.selectable_label(d.joint == *j, self.joint_label(*j)).clicked() {
                            d.joint = *j;
                            d.coord = 0;
                        }
                    }
                });
                ui.end_row();
                ui.label("Bewegungsachse");
                egui::ComboBox::from_id_salt("mm_c").selected_text(coords.get(d.coord).map(|c| c.name()).unwrap_or("-")).show_ui(ui, |ui| {
                    for (i, c) in coords.iter().enumerate() {
                        ui.selectable_value(&mut d.coord, i, c.name());
                    }
                });
                ui.end_row();
                ui.label("Vorgabe");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut d.velocity, false, "Position");
                    ui.radio_value(&mut d.velocity, true, "Geschwindigkeit");
                });
                ui.end_row();
                ui.label("Verlauf");
                egui::ComboBox::from_id_salt("mm_p").selected_text(PROFILES[d.profile]).show_ui(ui, |ui| {
                    for (i, p) in PROFILES.iter().enumerate() {
                        ui.selectable_value(&mut d.profile, i, *p);
                    }
                });
                ui.end_row();
                let u = if d.velocity { format!("{}/s", unit) } else { unit.to_string() };
                match d.profile {
                    0 => {
                        ui.label(format!("Wert [{}]", u));
                        ui.add(egui::TextEdit::singleline(&mut d.a).desired_width(80.0));
                        ui.end_row();
                    }
                    1 => {
                        ui.label(format!("Anfangswert [{}]", u));
                        ui.add(egui::TextEdit::singleline(&mut d.a).desired_width(80.0));
                        ui.end_row();
                        ui.label(format!("Steigung [{}/s]", u));
                        ui.add(egui::TextEdit::singleline(&mut d.b).desired_width(80.0));
                        ui.end_row();
                    }
                    2 => {
                        for (l, t) in [("Amplitude", &mut d.amp), ("Periode [s]", &mut d.period), ("Phase [°]", &mut d.phase), ("Mittelwert", &mut d.a)] {
                            ui.label(if l == "Amplitude" || l == "Mittelwert" { format!("{} [{}]", l, u) } else { l.to_string() });
                            ui.add(egui::TextEdit::singleline(t).desired_width(80.0));
                            ui.end_row();
                        }
                    }
                    _ => {
                        ui.label(format!("Zeit [s]  Wert [{}]", u));
                        ui.add(egui::TextEdit::multiline(&mut d.table).desired_rows(4).desired_width(140.0));
                        ui.end_row();
                    }
                }
            });
            // preview of the profile over 0..4 s
            let prof = motor_profile(&d);
            let pts: Vec<[f64; 2]> = (0..=80).map(|i| {
                let t = i as f64 * 0.05;
                [t, if d.velocity { prof.value(t) } else { prof.value(t) }]
            }).collect();
            plot(ui, &[(String::from(if d.velocity { "Geschwindigkeit" } else { "Position" }), pts, PLOT_COLORS[0])], 300.0, 110.0, None, "s");
            ui.horizontal(|ui| {
                ok = ui.add_enabled(!cands.is_empty(), egui::Button::new("OK")).clicked();
                cancel = ui.button("Abbrechen").clicked();
            });
        });
        if cancel {
            self.mech.motor = None;
            return;
        }
        if ok {
            let profile = motor_profile(&d);
            let mode = if d.velocity { MotorMode::Velocity } else { MotorMode::Position };
            self.mech.motor = None;
            self.mech_commit(if d.edit.is_some() { "Servomotor geändert." } else { "Servomotor erzeugt." }, false, move |m, _| match d.edit.and_then(|id| m.motors.iter_mut().find(|x| x.id == id)) {
                Some(mo) => {
                    mo.joint = d.joint;
                    mo.coord = d.coord;
                    mo.mode = mode;
                    mo.profile = profile;
                }
                None => {
                    let id = m.new_id();
                    let n = format!("Motor_{}", m.motors.len() + 1);
                    m.motors.push(Motor { id, name: n, joint: d.joint, coord: d.coord, mode, profile, enabled: true });
                }
            });
            return;
        }
        self.mech.motor = Some(d);
    }

    fn mech_analysis_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.mech.analysis.clone() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let (mut run, mut save, mut cancel) = (false, false, false);
        mech_window("Mechanismusanalyse", "mech_analysis").default_pos(pos2(340.0, 170.0)).show(ctx, |ui| {
            egui::Grid::new("ma").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut d.name);
                ui.end_row();
                ui.label("Typ");
                ui.label("Kinematik (Position, Geschwindigkeit, Beschleunigung)");
                ui.end_row();
                ui.label("Startzeit [s]");
                ui.add(egui::TextEdit::singleline(&mut d.start).desired_width(70.0));
                ui.end_row();
                ui.label("Endzeit [s]");
                ui.add(egui::TextEdit::singleline(&mut d.end).desired_width(70.0));
                ui.end_row();
                ui.label("Bildrate [1/s]");
                ui.add(egui::TextEdit::singleline(&mut d.rate).desired_width(70.0));
                ui.end_row();
                ui.label("Durchdringung");
                egui::ComboBox::from_id_salt("ma_i").selected_text(INTERF[d.interference].name()).width(220.0).show_ui(ui, |ui| {
                    for (i, x) in INTERF.iter().enumerate() {
                        ui.selectable_value(&mut d.interference, i, x.name());
                    }
                });
                ui.end_row();
            });
            if let (Some(s), Some(e), Some(r)) = (num(&d.start), num(&d.end), num(&d.rate)) {
                ui.label(RichText::new(format!("{} Bilder", ((e - s) * r).round().max(1.0) as usize + 1)).italics());
            }
            ui.separator();
            ui.label(RichText::new("Motoren").strong());
            // motors added since the dialog opened
            for mo in &m.motors {
                if !d.motors.iter().any(|x| x.0 == mo.id) {
                    d.motors.push((mo.id, mo.enabled));
                }
            }
            if d.motors.is_empty() {
                ui.label(RichText::new("Kein Servomotor definiert: zuerst einen Servomotor anlegen.").color(Color32::from_rgb(190, 120, 0)));
            }
            for (id, on) in &mut d.motors {
                let mo = m.motors.iter().find(|x| x.id == *id);
                if let Some(mo) = mo {
                    ui.checkbox(on, format!("{} → {}", mo.name, m.joint(mo.joint).map(|j| j.name.as_str()).unwrap_or("?")));
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                run = ui.add_enabled(d.motors.iter().any(|x| x.1), egui::Button::new("Ausführen")).clicked();
                save = ui.button("OK").clicked();
                cancel = ui.button("Abbrechen").clicked();
            });
        });
        if cancel {
            self.mech.analysis = None;
            return;
        }
        if run || save {
            let (Some(start), Some(end), Some(rate)) = (num(&d.start), num(&d.end), num(&d.rate)) else {
                self.say("Zeiten und Bildrate als Zahlen eingeben.", MsgKind::Error);
                self.mech.analysis = Some(d);
                return;
            };
            if end <= start || rate <= 0.0 {
                self.say("Die Endzeit muss nach der Startzeit liegen und die Bildrate positiv sein.", MsgKind::Error);
                self.mech.analysis = Some(d);
                return;
            }
            let frames = ((end - start) * rate).round();
            if frames > 5000.0 {
                self.say("Höchstens 5000 Bilder pro Analyse.", MsgKind::Error);
                self.mech.analysis = Some(d);
                return;
            }
            let motors: Vec<u32> = d.motors.iter().filter(|x| x.1).map(|x| x.0).collect();
            let an = Analysis { name: d.name.trim().to_string(), start, end, rate, motors, interference: INTERF[d.interference] };
            let edit = d.edit;
            self.mech.analysis = None;
            let an2 = an.clone();
            self.mech_commit("", true, move |m, _| {
                let old = edit.and_then(|i| m.analyses.get(i)).map(|a| a.name.clone());
                if let Some(o) = &old {
                    m.results.retain(|r| r.analysis != *o && r.analysis != an2.name);
                }
                match edit.filter(|i| *i < m.analyses.len()) {
                    Some(i) => m.analyses[i] = an2,
                    None => {
                        m.analyses.retain(|a| a.name != an2.name);
                        m.analyses.push(an2)
                    }
                }
            });
            if run {
                self.mech_run(an);
            }
            return;
        }
        self.mech.analysis = Some(d);
    }

    /// Starts an analysis on a background thread.
    pub fn mech_run(&mut self, an: Analysis) {
        let (Some(ctx), Some(m)) = (self.mech_ctx(), self.mech().cloned()) else { return };
        self.mech.play = None;
        self.mech.dragging = false;
        let name = an.name.clone();
        let job = Job::spawn(move |sh| {
            *sh.stage.lock().unwrap() = "Lagen lösen".into();
            let r = mm::run(&m, &an, &ctx, |f| {
                sh.progress.store((f as f32).to_bits(), Ordering::Relaxed);
                !sh.cancel.load(Ordering::Relaxed)
            });
            Ok(r)
        });
        self.say(format!("Analyse {} läuft …", name), MsgKind::Info);
        self.mech.job = Some((name, job));
    }

    /// Runs an analysis to the end on this thread (demo scenes, scripts).
    pub fn mech_run_blocking(&mut self, an: &Analysis) {
        let (Some(ctx), Some(m)) = (self.mech_ctx(), self.mech().cloned()) else { return };
        let r = mm::run(&m, an, &ctx, |_| true);
        if let Some(a) = &mut self.asm {
            a.data.mechanism.set_result(r);
        }
    }

    fn mech_drag_window(&mut self, ctx: &egui::Context) {
        let Some(m) = self.mech().cloned() else { return };
        let mut open = true;
        let mut set: Option<(u32, usize, f64)> = None;
        let mut vals = self.mech.drag_values.clone();
        egui::Window::new(RichText::new("Ziehen").strong()).id(egui::Id::new("mech_drag")).open(&mut open).default_pos(pos2(340.0, 170.0)).default_width(320.0).show(ctx, |ui| {
            ui.label("Einen beweglichen Körper im Grafikfenster greifen und ziehen, oder eine Gelenkachse einstellen:");
            ui.add_space(4.0);
            egui::Grid::new("md").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                for (j, c) in m.coord_keys() {
                    let Some(joint) = m.joint(j) else { continue };
                    let coord = joint.kind.coords()[c];
                    let v = vals.entry((j, c)).or_insert(0.0);
                    ui.label(format!("{} · {}", joint.name, coord.name()));
                    let (lo, hi) = match joint.limit(c) {
                        Some([a, b]) => (a, b),
                        None if coord.is_rot() => (-360.0, 360.0),
                        None => (-200.0, 200.0),
                    };
                    let r = ui.add(egui::Slider::new(v, lo..=hi).suffix(format!(" {}", coord.unit())).max_decimals(2));
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        set = Some((j, c, *v));
                    }
                    if m.motor_on(j, c).is_some() {
                        ui.label(RichText::new("M").color(Color32::from_rgb(200, 40, 30))).on_hover_text("von einem Servomotor angetrieben");
                    } else {
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
        });
        self.mech.drag_values = vals;
        if let Some((j, c, v)) = set {
            self.mech_push_undo();
            self.mech_set_axis(j, c, v);
        }
        if !open {
            self.mech.dragging = false;
            self.mech.grab = None;
        }
    }

    fn mech_playback_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.mech.play.clone() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let Some(run) = m.result(&p.analysis).cloned() else {
            self.mech.play = None;
            return;
        };
        let n = run.times.len();
        let mut open = true;
        let mut export = false;
        let central = ctx.available_rect();
        egui::Window::new(RichText::new(format!("Wiedergabe – {}", p.analysis)).strong())
            .id(egui::Id::new("mech_play"))
            .open(&mut open)
            .default_pos(pos2(central.center().x - 260.0, central.bottom() - 190.0))
            .default_width(520.0)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("⏮").on_hover_text("Anfang").clicked() {
                        p.frame = 0.0;
                        p.playing = false;
                    }
                    if ui.button("◀").on_hover_text("Bild zurück").clicked() {
                        p.frame = (p.frame.round() - 1.0).max(0.0);
                        p.playing = false;
                    }
                    if ui.button(if p.playing { "⏸" } else { "▶" }).on_hover_text(if p.playing { "Anhalten" } else { "Abspielen" }).clicked() {
                        if !p.playing && p.frame >= (n - 1) as f32 {
                            p.frame = 0.0;
                        }
                        p.playing = !p.playing;
                    }
                    if ui.button("▶|").on_hover_text("Bild vor").clicked() {
                        p.frame = (p.frame.round() + 1.0).min((n - 1) as f32);
                        p.playing = false;
                    }
                    if ui.button("⏭").on_hover_text("Ende").clicked() {
                        p.frame = (n - 1) as f32;
                        p.playing = false;
                    }
                    ui.separator();
                    ui.label("Tempo");
                    egui::ComboBox::from_id_salt("mp_speed").selected_text(format!("{}×", fmt(p.speed as f64))).width(60.0).show_ui(ui, |ui| {
                        for s in [0.1f32, 0.25, 0.5, 1.0, 2.0, 4.0] {
                            ui.selectable_value(&mut p.speed, s, format!("{}×", fmt(s as f64)));
                        }
                    });
                    ui.checkbox(&mut p.repeat, "Wiederholen");
                });
                // timeline with interference marks
                let f = (p.frame.round() as usize).min(n.saturating_sub(1));
                let w = ui.available_width().max(300.0);
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click_and_drag());
                let pa = ui.painter();
                let bar = egui::Rect::from_min_max(pos2(rect.left() + 6.0, rect.top() + 12.0), pos2(rect.right() - 6.0, rect.top() + 20.0));
                pa.rect_filled(bar, 3.0, Color32::from_rgb(214, 219, 225));
                let x_of = |i: f32| bar.left() + bar.width() * if n > 1 { i / (n - 1) as f32 } else { 0.0 };
                for h in &run.hits {
                    let x = x_of(h.frame as f32);
                    pa.line_segment([pos2(x, bar.top() - 3.0), pos2(x, bar.bottom() + 3.0)], Stroke::new(2.0_f32, Color32::from_rgb(220, 40, 30)));
                }
                for s in &run.stops {
                    let x = x_of(s.0 as f32);
                    pa.circle_filled(pos2(x, bar.bottom() + 6.0), 2.0, Color32::from_rgb(200, 130, 20));
                }
                let filled = egui::Rect::from_min_max(bar.min, pos2(x_of(p.frame), bar.max.y));
                pa.rect_filled(filled, 3.0, Color32::from_rgb(90, 140, 210));
                pa.circle_filled(pos2(x_of(p.frame), bar.center().y), 7.0, Color32::from_rgb(38, 104, 198));
                if let Some(pos) = resp.interact_pointer_pos() {
                    if resp.dragged() || resp.clicked() {
                        p.frame = (((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0) * (n.saturating_sub(1)) as f32).round();
                        p.playing = false;
                    }
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("t = {} s", fmt(run.times.get(f).copied().unwrap_or(0.0)))).monospace());
                    ui.label(format!("Bild {} / {}", f + 1, n));
                    let here: Vec<_> = run.hits.iter().filter(|h| h.frame == f).collect();
                    if here.is_empty() {
                        ui.label(RichText::new("keine Durchdringung").color(Color32::from_rgb(20, 130, 50)));
                    } else {
                        for h in here {
                            ui.label(RichText::new(format!("⚠ {} ↔ {}: {} mm³", self.mech_body_label(h.a), self.mech_body_label(h.b), fmt(h.volume))).color(Color32::from_rgb(200, 36, 28)));
                        }
                    }
                });
                if let Some(msg) = &run.message {
                    ui.label(RichText::new(msg).color(Color32::from_rgb(190, 120, 0)));
                }
                let pairs = run.hit_pairs();
                if !pairs.is_empty() {
                    ui.collapsing(format!("Durchdringungen ({} Paar(e))", pairs.len()), |ui| {
                        for (a, b, v, fr) in pairs {
                            if ui.link(format!("{} ↔ {}: max. {} mm³ bei t = {} s", self.mech_body_label(a), self.mech_body_label(b), fmt(v), fmt(run.times[fr]))).clicked() {
                                p.frame = fr as f32;
                                p.playing = false;
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui.button("Bewegung als CSV kopieren").clicked() {
                        export = true;
                    }
                });
            });
        if export {
            let mut s = String::from("t");
            for (j, c) in &run.coord_keys {
                if let Some(joint) = m.joint(*j) {
                    let co = joint.kind.coords()[*c];
                    s.push_str(&format!(";{} {} [{}]", joint.name, co.name(), co.unit()));
                }
            }
            s.push('\n');
            for (i, t) in run.times.iter().enumerate() {
                s.push_str(&fmt(*t));
                for v in &run.coords[i] {
                    s.push(';');
                    s.push_str(&fmt(*v));
                }
                s.push('\n');
            }
            ctx.copy_text(s);
            self.say("Gelenkwerte aller Bilder in die Zwischenablage kopiert.", MsgKind::Success);
        }
        if !open {
            self.mech.play = None;
            self.asm_regenerate(false);
            return;
        }
        if self.mech.play.is_some() {
            let shown = self.mech.play.as_ref().and_then(|x| x.shown);
            p.shown = shown;
            self.mech.play = Some(p);
        }
    }

    fn mech_measures_window(&mut self, ctx: &egui::Context) {
        let Some(m) = self.mech().cloned() else { return };
        let Some(mctx) = self.mech_ctx() else { return };
        let mut open = true;
        let mut add = false;
        let mut remove = None;
        let mut copy = false;
        if self.mech.plot_run.is_empty() || m.result(&self.mech.plot_run).is_none() {
            self.mech.plot_run = m.results.last().map(|r| r.analysis.clone()).unwrap_or_default();
        }
        let mut run_name = self.mech.plot_run.clone();
        let mut plotted = self.mech.plotted.clone();
        plotted.retain(|i| *i < m.measures.len());
        let cursor = self.mech.play.as_ref().filter(|p| p.analysis == run_name).and_then(|p| m.result(&p.analysis).and_then(|r| r.times.get(p.frame.round() as usize).copied()));
        egui::Window::new(RichText::new("Messungen").strong()).id(egui::Id::new("mech_measures")).open(&mut open).default_pos(pos2(900.0, 170.0)).default_width(460.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Ergebnis");
                egui::ComboBox::from_id_salt("mme_run").selected_text(if run_name.is_empty() { "–".to_string() } else { run_name.clone() }).show_ui(ui, |ui| {
                    for r in &m.results {
                        ui.selectable_value(&mut run_name, r.analysis.clone(), &r.analysis);
                    }
                });
                if ui.button("Neue Messung …").clicked() {
                    add = true;
                }
            });
            ui.separator();
            if m.measures.is_empty() {
                ui.label(RichText::new("Noch keine Messung. Mit „Neue Messung“ einen Punkt oder eine Gelenkachse auswählen.").italics());
            }
            let run = m.result(&run_name);
            egui::Grid::new("mme").num_columns(5).striped(true).show(ui, |ui| {
                for h in ["", "Name", "Größe", "Min", "Max"] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for (i, me) in m.measures.iter().enumerate() {
                    let mut on = plotted.contains(&i);
                    if ui.checkbox(&mut on, "").changed() {
                        if on {
                            plotted.push(i);
                        } else {
                            plotted.retain(|x| *x != i);
                        }
                    }
                    let r = ui.label(RichText::new(&me.name).color(PLOT_COLORS[i % PLOT_COLORS.len()]));
                    r.context_menu(|ui| {
                        if ui.button("Löschen").clicked() {
                            remove = Some(i);
                            ui.close_menu();
                        }
                    });
                    ui.label(format!("{} [{}]", me.quantity.name(), me.unit(&m)));
                    if let Some(run) = run {
                        let s = mm::series(&m, me, run, &mctx);
                        let lo = s.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
                        let hi = s.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
                        ui.label(if lo.is_finite() { fmt(lo) } else { "–".into() });
                        ui.label(if hi.is_finite() { fmt(hi) } else { "–".into() });
                    } else {
                        ui.label("–");
                        ui.label("–");
                    }
                    ui.end_row();
                }
            });
            if let Some(run) = run {
                let series: Vec<(String, Vec<[f64; 2]>, Color32)> =
                    plotted.iter().filter_map(|i| m.measures.get(*i).map(|me| (format!("{} [{}]", me.name, me.unit(&m)), mm::series(&m, me, run, &mctx), PLOT_COLORS[*i % PLOT_COLORS.len()]))).collect();
                if !series.is_empty() {
                    ui.separator();
                    plot(ui, &series, 440.0, 220.0, cursor, "t [s]");
                    if ui.button("Werte als CSV kopieren").clicked() {
                        copy = true;
                    }
                }
            } else {
                ui.label(RichText::new("Für Diagramme zuerst eine Analyse ausführen.").color(Color32::from_rgb(190, 120, 0)));
            }
        });
        if copy {
            if let Some(run) = m.result(&run_name) {
                let cols: Vec<(String, Vec<[f64; 2]>)> = plotted.iter().filter_map(|i| m.measures.get(*i).map(|me| (format!("{} [{}]", me.name, me.unit(&m)), mm::series(&m, me, run, &mctx)))).collect();
                let mut s = String::from("t [s]");
                for c in &cols {
                    s.push(';');
                    s.push_str(&c.0);
                }
                s.push('\n');
                for (k, t) in run.times.iter().enumerate() {
                    s.push_str(&fmt(*t));
                    for c in &cols {
                        s.push(';');
                        s.push_str(&fmt(c.1[k][1]));
                    }
                    s.push('\n');
                }
                ctx.copy_text(s);
                self.say("Messwerte in die Zwischenablage kopiert.", MsgKind::Success);
            }
        }
        self.mech.plot_run = run_name;
        self.mech.plotted = plotted;
        if let Some(i) = remove {
            self.mech.plotted.retain(|x| *x != i);
            self.mech.plotted.iter_mut().for_each(|x| {
                if *x > i {
                    *x -= 1
                }
            });
            self.mech_commit("Messung gelöscht.", true, move |m, _| {
                m.measures.remove(i);
            });
        }
        if add {
            let body = m.moving().first().copied().unwrap_or(GROUND);
            let joint = m.joints.first().map(|j| j.id).unwrap_or(0);
            let point = self.mech_body_centre(body);
            self.mech.measure_dlg = Some(MeasureDlg { kind: 0, comp: body, point: v3_text(point), comp2: body, point2: v3_text(point), joint, coord: 0, quantity: 1, axis: 3 });
        }
        if !open {
            self.mech.measures = false;
        }
    }

    /// A body's box centre in its own coordinates.
    fn mech_body_centre(&self, id: u64) -> V3 {
        self.asm.as_ref().and_then(|a| a.data.component(id).and_then(|c| a.res.parts.get(&c.part))).map(|p| if p.topo.bbox.is_empty() { V3::ZERO } else { p.topo.bbox.center() }).unwrap_or(V3::ZERO)
    }

    fn mech_measure_dlg(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.mech.measure_dlg.clone() else { return };
        let Some(m) = self.mech().cloned() else { return };
        let bodies: Vec<u64> = self.asm.as_ref().map(|a| a.data.components.iter().map(|c| c.id).collect()).unwrap_or_default();
        let (mut ok, mut cancel) = (false, false);
        mech_window("Messung definieren", "mech_measure").default_pos(pos2(560.0, 220.0)).show(ctx, |ui| {
            egui::Grid::new("mmd").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Art");
                egui::ComboBox::from_id_salt("mmd_k").selected_text(["Punkt", "Gelenkachse", "Abstand zweier Punkte"][d.kind]).show_ui(ui, |ui| {
                    for (i, n) in ["Punkt", "Gelenkachse", "Abstand zweier Punkte"].iter().enumerate() {
                        ui.selectable_value(&mut d.kind, i, *n);
                    }
                });
                ui.end_row();
                match d.kind {
                    1 => {
                        ui.label("Verbindung");
                        egui::ComboBox::from_id_salt("mmd_j").selected_text(self.joint_label(d.joint)).show_ui(ui, |ui| {
                            for j in m.joints.iter().filter(|j| !j.kind.coords().is_empty()) {
                                ui.selectable_value(&mut d.joint, j.id, self.joint_label(j.id));
                            }
                        });
                        ui.end_row();
                        let coords = m.joint(d.joint).map(|j| j.kind.coords().to_vec()).unwrap_or_default();
                        d.coord = d.coord.min(coords.len().saturating_sub(1));
                        ui.label("Achse");
                        egui::ComboBox::from_id_salt("mmd_c").selected_text(coords.get(d.coord).map(|c| c.name()).unwrap_or("-")).show_ui(ui, |ui| {
                            for (i, c) in coords.iter().enumerate() {
                                ui.selectable_value(&mut d.coord, i, c.name());
                            }
                        });
                        ui.end_row();
                    }
                    _ => {
                        let pairs = if d.kind == 2 { 2 } else { 1 };
                        for k in 0..pairs {
                            ui.label(if k == 0 { "Körper" } else { "Körper 2" });
                            let cur = if k == 0 { d.comp } else { d.comp2 };
                            let mut pick = None;
                            egui::ComboBox::from_id_salt(("mmd_b", k)).selected_text(self.mech_body_label(cur)).show_ui(ui, |ui| {
                                for b in &bodies {
                                    if ui.selectable_label(cur == *b, self.mech_body_label(*b)).clicked() {
                                        pick = Some(*b);
                                    }
                                }
                            });
                            if let Some(b) = pick {
                                let c = v3_text(self.mech_body_centre(b));
                                if k == 0 {
                                    d.comp = b;
                                    d.point = c;
                                } else {
                                    d.comp2 = b;
                                    d.point2 = c;
                                }
                            }
                            ui.end_row();
                            ui.label("Punkt im Teil (x; y; z)");
                            ui.text_edit_singleline(if k == 0 { &mut d.point } else { &mut d.point2 });
                            ui.end_row();
                        }
                        if d.kind == 0 {
                            ui.label("Komponente");
                            egui::ComboBox::from_id_salt("mmd_ax").selected_text(AXES[d.axis].name()).show_ui(ui, |ui| {
                                for (i, a) in AXES.iter().enumerate() {
                                    ui.selectable_value(&mut d.axis, i, a.name());
                                }
                            });
                            ui.end_row();
                        }
                    }
                }
                ui.label("Größe");
                egui::ComboBox::from_id_salt("mmd_q").selected_text(QUANT[d.quantity].name()).show_ui(ui, |ui| {
                    for (i, q) in QUANT.iter().enumerate() {
                        ui.selectable_value(&mut d.quantity, i, q.name());
                    }
                });
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ok = ui.button("OK").clicked();
                cancel = ui.button("Abbrechen").clicked();
            });
        });
        if cancel {
            self.mech.measure_dlg = None;
            return;
        }
        if ok {
            let kind = match d.kind {
                1 => MeasureKind::Joint { joint: d.joint, coord: d.coord },
                2 => MeasureKind::Distance { ca: d.comp, pa: parse_v3(&d.point).unwrap_or(V3::ZERO), cb: d.comp2, pb: parse_v3(&d.point2).unwrap_or(V3::ZERO) },
                _ => MeasureKind::Point { comp: d.comp, p: parse_v3(&d.point).unwrap_or(V3::ZERO), axis: AXES[d.axis] },
            };
            let quantity = QUANT[d.quantity];
            self.mech.measure_dlg = None;
            let n = m.measures.len();
            self.mech.plotted.push(n);
            self.mech_commit("Messung erzeugt.", true, move |m, _| {
                let name = format!("Messung_{}", m.measures.len() + 1);
                m.measures.push(Measure { name, kind, quantity });
            });
            return;
        }
        self.mech.measure_dlg = Some(d);
    }
}

fn motor_profile(d: &MotorDlg) -> Profile {
    let n = |s: &str| num(s).unwrap_or(0.0);
    match d.profile {
        0 => Profile::Const { a: n(&d.a) },
        1 => Profile::Ramp { a: n(&d.a), b: n(&d.b) },
        2 => Profile::Sine { amp: n(&d.amp), period: num(&d.period).unwrap_or(1.0).max(1e-6), phase: n(&d.phase), offset: n(&d.a) },
        _ => {
            let mut pts: Vec<[f64; 2]> = d.table.lines().filter_map(|l| {
                let v: Vec<f64> = l.split([' ', '\t', ';']).filter_map(num).collect();
                (v.len() >= 2).then(|| [v[0], v[1]])
            }).collect();
            pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
            Profile::Table { pts }
        }
    }
}

/// A line plot of several series with axes, grid and an optional time cursor.
pub fn plot(ui: &mut egui::Ui, series: &[(String, Vec<[f64; 2]>, Color32)], w: f32, h: f32, cursor: Option<f64>, xlabel: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 2.0, Color32::WHITE);
    p.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, Color32::from_rgb(190, 196, 204)), egui::StrokeKind::Inside);
    let all = series.iter().flat_map(|s| s.1.iter());
    let (mut x0, mut x1, mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for q in all {
        x0 = x0.min(q[0]);
        x1 = x1.max(q[0]);
        y0 = y0.min(q[1]);
        y1 = y1.max(q[1]);
    }
    if !x0.is_finite() {
        return;
    }
    if x1 - x0 < 1e-12 {
        x1 = x0 + 1.0;
    }
    if y1 - y0 < 1e-9 {
        y0 -= 1.0;
        y1 += 1.0;
    }
    let pad = (y1 - y0) * 0.08;
    let (y0, y1) = (y0 - pad, y1 + pad);
    let inner = egui::Rect::from_min_max(pos2(rect.left() + 52.0, rect.top() + 8.0), pos2(rect.right() - 8.0, rect.bottom() - 30.0));
    let tx = |x: f64| inner.left() + ((x - x0) / (x1 - x0)) as f32 * inner.width();
    let ty = |y: f64| inner.bottom() - ((y - y0) / (y1 - y0)) as f32 * inner.height();
    let grid = Color32::from_rgb(230, 233, 237);
    let txt = Color32::from_rgb(80, 86, 96);
    let font = egui::FontId::proportional(10.0);
    for k in 0..=4 {
        let y = y0 + (y1 - y0) * k as f64 / 4.0;
        p.line_segment([pos2(inner.left(), ty(y)), pos2(inner.right(), ty(y))], Stroke::new(1.0_f32, grid));
        p.text(pos2(inner.left() - 4.0, ty(y)), egui::Align2::RIGHT_CENTER, fmt_axis(y), font.clone(), txt);
        let x = x0 + (x1 - x0) * k as f64 / 4.0;
        p.line_segment([pos2(tx(x), inner.top()), pos2(tx(x), inner.bottom())], Stroke::new(1.0_f32, grid));
        p.text(pos2(tx(x), inner.bottom() + 3.0), egui::Align2::CENTER_TOP, fmt_axis(x), font.clone(), txt);
    }
    if y0 < 0.0 && y1 > 0.0 {
        p.line_segment([pos2(inner.left(), ty(0.0)), pos2(inner.right(), ty(0.0))], Stroke::new(1.0_f32, Color32::from_rgb(170, 176, 186)));
    }
    p.text(pos2(inner.center().x, rect.bottom() - 2.0), egui::Align2::CENTER_BOTTOM, xlabel, font.clone(), txt);
    for (i, (name, pts, col)) in series.iter().enumerate() {
        let line: Vec<egui::Pos2> = pts.iter().map(|q| pos2(tx(q[0]), ty(q[1]))).collect();
        p.add(egui::Shape::line(line, Stroke::new(1.8_f32, *col)));
        p.text(pos2(inner.left() + 6.0, inner.top() + 2.0 + 13.0 * i as f32), egui::Align2::LEFT_TOP, name, font.clone(), *col);
    }
    if let Some(t) = cursor {
        let x = tx(t);
        p.line_segment([pos2(x, inner.top()), pos2(x, inner.bottom())], Stroke::new(1.2_f32, Color32::from_rgb(40, 44, 52)));
    }
}

fn fmt_axis(v: f64) -> String {
    let a = v.abs();
    if a >= 1000.0 {
        format!("{:.0}", v)
    } else if a >= 10.0 {
        format!("{:.1}", v).replace('.', ",")
    } else {
        format!("{:.2}", v).replace('.', ",")
    }
}

// ---------------------------------------------------------------- demo

fn feat(id: u64, name: &str, kind: FeatureKind) -> Feature {
    Feature { id, name: name.into(), suppressed: false, hidden: false, kind }
}

fn extrude_front(sk: crate::sketch::sketch::Sketch, depth: f64, remove: bool, symmetric: bool) -> FeatureKind {
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(FRONT_ID));
    e.sketch = sk;
    e.depth = Dim::v(depth);
    e.remove = remove;
    if symmetric {
        e.depth_type = DepthType::Symmetric;
    }
    FeatureKind::Extrude(e)
}

/// A link with bored ends: `len` between the hole centres along +X, 5 mm thick.
fn link_part(name: &str, len: f64, color: [f32; 3]) -> ModelData {
    use crate::sketch::sketch::Sketch;
    let mut m = ModelData::new_part(name);
    m.features.push(feat(10, "Lasche", extrude_front(Sketch::rect(len + 16.0, 16.0, len / 2.0, 0.0), 5.0, false, false)));
    let mut holes = Sketch::default();
    for x in [0.0, len] {
        let c = holes.add_point(V2::new(x, 0.0));
        holes.add_circle(c, 3.0);
    }
    m.features.push(feat(11, "Bohrungen", extrude_front(holes, 40.0, true, true)));
    m.next_id = 20;
    m.appearance.color = color;
    m
}

/// Demo mechanism: a crank–rocker four-bar on a base plate with a stop block in the coupler's
/// path, a servo motor on the crank, an analysis with interference check and two measures.
pub fn demo_assembly() -> AssemblyData {
    use crate::sketch::sketch::Sketch;
    let (a, b, c, d) = (40.0, 120.0, 80.0, 100.0);
    let mut asm = AssemblyData::new("KURBELSCHWINGE");
    let mut base = ModelData::new_part("GRUNDPLATTE");
    base.features.push(feat(10, "Platte", {
        let FeatureKind::Extrude(mut e) = extrude_front(Sketch::rect(220.0, 150.0, 50.0, 30.0), 6.0, false, false) else { unreachable!() };
        e.flip = true;
        FeatureKind::Extrude(e)
    }));
    base.next_id = 20;
    base.appearance.color = [0.62, 0.66, 0.72];
    let mut stop = ModelData::new_part("ANSCHLAG");
    stop.features.push(feat(10, "Block", extrude_front(Sketch::rect(16.0, 16.0, 0.0, 0.0), 22.0, false, false)));
    stop.next_id = 20;
    stop.appearance.color = [0.86, 0.57, 0.53];
    asm.add_part(base, None);
    asm.add_part(link_part("KURBEL", a, [0.92, 0.70, 0.36]), None);
    asm.add_part(link_part("KOPPEL", b, [0.55, 0.69, 0.88]), None);
    asm.add_part(link_part("SCHWINGE", c, [0.48, 0.74, 0.55]), None);
    asm.add_part(stop, None);
    let link_at = |p: V2, q: V2, z: f64| {
        let e = q - p;
        Placement { rot: glam::DQuat::from_rotation_z(e.y.atan2(e.x)), pos: V3::new(p.x, p.y, z) }
    };
    let pa = V2::new(0.0, 0.0);
    let pd = V2::new(d, 0.0);
    let pb = V2::new(0.0, a);
    // C: intersection of the coupler and rocker circles (upper branch)
    let pc = {
        let dist = (pd - pb).length();
        let x = (b * b - c * c + dist * dist) / (2.0 * dist);
        let h = (b * b - x * x).max(0.0).sqrt();
        let e = (pd - pb) / dist;
        pb + e * x + V2::new(-e.y, e.x) * h
    };
    let mut base_c = am::Component::new(100, "GRUNDPLATTE", Placement::default());
    base_c.constraints.push(am::AsmConstraint::new(am::AsmCType::Default));
    asm.components.push(base_c);
    asm.components.push(am::Component::new(101, "KURBEL", link_at(pa, pb, 0.0)));
    asm.components.push(am::Component::new(102, "KOPPEL", link_at(pb, pc, 5.0)));
    asm.components.push(am::Component::new(103, "SCHWINGE", link_at(pd, pc, 10.0)));
    let mut stop_c = am::Component::new(104, "ANSCHLAG", Placement::translation(V3::new(150.0, 70.0, 0.0)));
    stop_c.constraints.push(am::AsmConstraint::new(am::AsmCType::Fix));
    asm.components.push(stop_c);
    asm.next_id = 105;
    let m = &mut asm.mechanism;
    m.ground = vec![100, 104];
    let z = |p: V2| JFrame::from_axis(V3::new(p.x, p.y, 0.0), V3::Z);
    let pl: HashMap<u64, Placement> = asm.components.iter().map(|c| (c.id, c.placement)).collect();
    let pl = |id: u64| pl.get(&id).copied().unwrap_or_default();
    for (name, ja, jb, at) in [("Kurbellager", 100, 101, pa), ("Koppelgelenk_1", 101, 102, pb), ("Koppelgelenk_2", 102, 103, pc), ("Schwingenlager", 103, 100, pd)] {
        let id = m.new_id();
        m.joints.push(Joint::new(id, name, JointKind::Pin, ja, jb, z(at), &pl(ja), &pl(jb)));
    }
    let crank = m.joints[0].id;
    let rocker = m.joints[3].id;
    m.joint_mut(rocker).unwrap().limits = vec![Some([-60.0, 60.0])];
    let id = m.new_id();
    m.motors.push(Motor { id, name: "Antrieb".into(), joint: crank, coord: 0, mode: MotorMode::Velocity, profile: Profile::Const { a: 180.0 }, enabled: true });
    m.analyses.push(Analysis { name: "Umlauf".into(), start: 0.0, end: 2.0, rate: 30.0, motors: vec![], interference: InterfMode::Unconnected });
    m.measures.push(Measure { name: "Koppelpunkt".into(), kind: MeasureKind::Point { comp: 102, p: V3::new(b / 2.0, 0.0, 2.5), axis: Component3::Magnitude }, quantity: Quantity::Velocity });
    m.measures.push(Measure { name: "Schwingenwinkel".into(), kind: MeasureKind::Joint { joint: rocker, coord: 0 }, quantity: Quantity::Position });
    asm
}

impl App {
    /// FREO_DEMO=mech:<ribbon|tree|joint|motor|analysis|play|measures|drag>
    pub fn mech_demo(&mut self, which: &str) {
        let data = demo_assembly();
        self.data = data.skeleton.clone();
        self.asm = Some(super::assembly::AsmSession::new(data));
        self.asm_regenerate(false);
        self.fit_pending = true;
        // looking at the linkage plane, slightly from above
        self.camera.rot = glam::DQuat::from_axis_angle(V3::Y, 20f64.to_radians()) * glam::DQuat::from_axis_angle(V3::X, -(15f64.to_radians()));
        self.show_planes = false;
        self.show_axes = false;
        self.show_points = false;
        self.show_csys = false;
        self.mech_open();
        let an = self.mech().and_then(|m| m.analyses.first().cloned());
        let needs_run = matches!(which, "play" | "measures" | "hits");
        if needs_run {
            if let Some(an) = &an {
                self.mech_run_blocking(an);
            }
        }
        match which {
            "joint" => self.mech_edit_joint(self.mech().map(|m| m.joints[1].id).unwrap_or(0)),
            "motor" => {
                let id = self.mech().and_then(|m| m.motors.first().map(|x| x.id)).unwrap_or(0);
                self.mech_edit_motor(id);
            }
            "analysis" => self.mech_edit_analysis(0),
            "play" | "hits" => {
                let name = an.map(|a| a.name).unwrap_or_default();
                // the frame with the largest interference, or the middle
                let f = self.mech().and_then(|m| m.result(&name)).map(|r| r.hit_pairs().first().map(|h| h.3).unwrap_or(r.times.len() / 2)).unwrap_or(0);
                self.mech.play = Some(Playback { analysis: name, frame: f as f32, playing: false, speed: 1.0, repeat: true, shown: None });
            }
            "measures" => {
                self.mech.measures = true;
                self.mech.plotted = vec![0, 1];
                let name = an.map(|a| a.name).unwrap_or_default();
                self.mech.plot_run = name.clone();
                self.mech.play = Some(Playback { analysis: name, frame: 20.0, playing: false, speed: 1.0, repeat: true, shown: None });
            }
            "drag" => {
                self.mech.dragging = true;
                self.mech_read_drag_values();
            }
            _ => {}
        }
    }
}
