//! Formenbau (Werkzeuge ▸ Fertigung ▸ Formenbau, or Datei ▸ Neu ▸ Fertigung ▸ Formenbau): the
//! mould design application. A reference part with shrinkage and a workpiece around it,
//! the draft analysis coloured on the part with its undercuts, parting line and parting
//! surface from the silhouette, sprue, runner, gate and cooling bores, the split into core
//! and cavity (on a worker thread), the opening of the mould played back along the pull
//! direction, and the halves written as STL or STEP. The engine is `crate::apps::mould`.

use super::dlgkit::{chk, cwin};
use super::export::{self, Format};
use super::icons::{self, Icon};
use super::render::FrameData;
use super::ribbon::{drop_menu, group, large, menu_row, small, stack, theme::*};
use super::*;
use crate::apps::mold::DraftClass;
use crate::apps::mould::{self, Cooling, Gate, MouldModel, MouldSetup, Runner, Split, Sprue};
use crate::kernel::csg::CPolygon;
use crate::kernel::topology::Topology;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};
use std::hash::{Hash, Hasher};

const COL_PART: [f32; 3] = [0.95, 0.76, 0.30];
const COL_CAVITY: [f32; 3] = [0.58, 0.80, 0.64];
const COL_CORE: [f32; 3] = [0.56, 0.67, 0.88];
const COL_FEED: [f32; 3] = [0.92, 0.42, 0.20];
const COL_COOL: [f32; 3] = [0.25, 0.55, 0.95];

/// The split halves with their topology (for the edges).
pub struct SplitOut {
    pub split: Split,
    pub topo_cavity: Topology,
    pub topo_core: Topology,
}

type SplitJob = Arc<Mutex<Option<Result<SplitOut, String>>>>;

pub struct MouldUi {
    pub open: bool,
    /// name of the mould model (Datei ▸ Neu ▸ Fertigung)
    pub name: String,
    pub setup: MouldSetup,
    pub dir_idx: usize,
    /// reference part: name, solid, and the part generation it was taken from
    pub reference: Option<(String, Arc<Vec<CPolygon>>, u64)>,
    ref_counter: u64,
    pub model: Option<Arc<MouldModel>>,
    model_key: u64,
    pub error: Option<String>,
    pub split: Option<Arc<SplitOut>>,
    split_key: u64,
    job: Option<(SplitJob, u64, std::time::Instant)>,
    // display
    pub show_part: bool,
    pub show_workpiece: bool,
    pub show_draft: bool,
    pub show_undercut: bool,
    pub show_parting: bool,
    pub show_surface: bool,
    pub show_feed: bool,
    pub show_cavity: bool,
    pub show_core: bool,
    /// opening of the mould, 0 closed … 1 open
    pub open_t: f64,
    pub playing: bool,
    last: Option<std::time::Instant>,
    scene: Option<(u64, Arc<ModelBuffers>)>,
    counter: u64,
    fitted: bool,
    // dialogs
    pub shrink_dlg: bool,
    pub workpiece_dlg: bool,
    pub feed_dlg: bool,
    /// File ▸ New: Fertigung chosen as type
    pub new_mfg: bool,
}

impl Default for MouldUi {
    fn default() -> Self {
        MouldUi {
            open: false,
            name: String::new(),
            setup: MouldSetup::default(),
            dir_idx: 0,
            reference: None,
            ref_counter: 0,
            model: None,
            model_key: 0,
            error: None,
            split: None,
            split_key: 0,
            job: None,
            show_part: true,
            show_workpiece: true,
            show_draft: true,
            show_undercut: true,
            show_parting: true,
            show_surface: false,
            show_feed: true,
            show_cavity: true,
            show_core: true,
            open_t: 0.0,
            playing: false,
            last: None,
            scene: None,
            counter: 0,
            fitted: false,
            shrink_dlg: false,
            workpiece_dlg: false,
            feed_dlg: false,
            new_mfg: false,
        }
    }
}

impl MouldUi {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    fn key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", self.setup).hash(&mut h);
        self.reference.as_ref().map(|r| r.2).hash(&mut h);
        h.finish()
    }
    /// The split shown belongs to the current settings.
    pub fn fresh(&self) -> bool {
        self.split.is_some() && self.split_key == self.key()
    }
    /// How far the halves travel when the mould opens.
    fn travel(&self) -> f64 {
        self.model.as_ref().map(|m| (m.wp_hi.z - m.wp_lo.z) * 1.15).unwrap_or(50.0)
    }
}

/// Writes one body of the mould (core, cavity or moulded part) as STL, STEP or another format.
pub fn write_body(polys: &[CPolygon], name: &str, fmt: Format, path: &std::path::Path) -> Result<(), String> {
    let r = RegenResult { polys: polys.to_vec(), topo: Arc::new(Topology::new(polys)), ..Default::default() };
    export::write(&r, &ModelData::new_part(name), fmt, path)
}

/// A drafted housing for the demo and the tests: 80 × 50 × 25 mm, 2° draft on the walls, shelled
/// 2.5 mm from below, a boss inside and a Ø6 cross hole through the long walls (an undercut).
pub fn demo_part() -> ModelData {
    let mut m = ModelData::new_part("GEHAEUSE");
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(TOP_ID));
    e.sketch = Sketch::rect(80.0, 50.0, 0.0, 0.0);
    e.depth = Dim::v(25.0);
    e.taper = Dim::v(-2.0);
    m.features.push(Feature { id: 10, name: "Profil 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(e) });
    let FeatureKind::Shell(mut s) = FeatureKind::new_shell() else { unreachable!() };
    s.faces = vec![FaceRef { point: V3::new(0.0, 0.0, 0.0), normal: -V3::Y }];
    s.thickness = Dim::v(2.5);
    m.features.push(Feature { id: 11, name: "Schale 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Shell(s) });
    let FeatureKind::Extrude(mut b) = FeatureKind::new_extrude() else { unreachable!() };
    b.plane = Some(PlaneRef::Datum(TOP_ID));
    b.sketch = Sketch::circle(5.0, 22.0, 0.0);
    b.depth = Dim::v(23.0);
    m.features.push(Feature { id: 12, name: "Dom 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(b) });
    let FeatureKind::Extrude(mut h) = FeatureKind::new_extrude() else { unreachable!() };
    h.plane = Some(PlaneRef::Datum(FRONT_ID));
    h.sketch = Sketch::circle(3.0, -18.0, 12.0);
    h.depth_type = DepthType::Symmetric;
    h.depth = Dim::v(80.0);
    h.remove = true;
    m.features.push(Feature { id: 13, name: "Querbohrung".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(h) });
    m.next_id = 20;
    m
}

fn push_poly(out: &mut Vec<f32>, p: &CPolygon, off: V3, col: [f32; 3]) {
    let n = p.plane.n;
    for k in 1..p.v.len().saturating_sub(1) {
        for &j in &[0, k, k + 1] {
            let v = p.v[j].p + off;
            out.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32, n.x as f32, n.y as f32, n.z as f32, col[0], col[1], col[2]]);
        }
    }
}

fn push_edges(out: &mut Vec<f32>, t: &Topology, off: V3) {
    for &(a, b) in &t.draw_edges {
        for v in [t.positions[a] + off, t.positions[b] + off] {
            out.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32]);
        }
    }
}

fn push_line(out: &mut Vec<f32>, a: V3, b: V3, c: [f32; 4]) {
    out.extend_from_slice(&[a.x as f32, a.y as f32, a.z as f32, c[0], c[1], c[2], c[3], b.x as f32, b.y as f32, b.z as f32, c[0], c[1], c[2], c[3]]);
}

fn push_glass_quad(out: &mut Vec<f32>, q: [V3; 4], c: [f32; 4]) {
    for t in [[0, 1, 2], [0, 2, 3]] {
        for i in t {
            let v = q[i];
            out.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32, c[0], c[1], c[2], c[3]]);
        }
    }
}

fn num(ui: &mut egui::Ui, label: &str, v: &mut f64, lo: f64, hi: f64, unit: &str, dec: usize) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.set_min_height(24.0);
        ui.label(RichText::new(label).size(13.0).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            ui.add_sized(vec2(34.0, 22.0), egui::Label::new(RichText::new(unit).size(12.5).color(DIM_TEXT)));
            let speed = ((hi - lo) / 400.0).max(10f64.powi(-(dec as i32)));
            changed = ui.add_sized(vec2(72.0, 22.0), egui::DragValue::new(v).range(lo..=hi).speed(speed).max_decimals(dec)).changed();
        });
    });
    changed
}

fn section(ui: &mut egui::Ui, icon: Icon, title: &str) {
    ui.add_space(6.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, Color32::from_rgb(230, 234, 236));
    icons::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 12.0, r.center().y), vec2(16.0, 16.0)), icon, true);
    ui.painter().text(pos2(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, title, FontId::proportional(13.0), LABEL);
    ui.add_space(2.0);
}

fn line(ui: &mut egui::Ui, k: &str, v: String) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(k).size(12.5).color(DIM_TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(v).size(12.5).color(TEXT));
        });
    });
}

fn n(v: f64) -> String {
    crate::apps::num(v)
}

fn c32(c: [f32; 3]) -> Color32 {
    Color32::from_rgb((c[0].min(1.0) * 255.0) as u8, (c[1].min(1.0) * 255.0) as u8, (c[2].min(1.0) * 255.0) as u8)
}

impl App {
    // ------------------------------------------------------------------ open / close

    pub fn mould_open(&mut self) {
        if self.in_asm() {
            self.say("Formenbau: bitte ein Teil öffnen – Baugruppen werden nicht unterstützt.", MsgKind::Warning);
            return;
        }
        self.mould.open = true;
        self.tab = Tab::Mould;
        if self.mould.name.is_empty() {
            self.mould.name = format!("{}_FORM", self.data.name);
        }
        let stale = self.mould.reference.as_ref().map(|r| r.2) != Some(self.result.generation);
        if (self.mould.reference.is_none() || stale) && !self.result.polys.is_empty() {
            self.mould_take_part();
        }
        self.mould.fitted = false;
    }

    pub fn mould_close(&mut self) {
        self.mould.open = false;
        self.mould.playing = false;
        self.tab = Tab::Tools;
        self.fit_pending = true;
    }

    /// Datei ▸ Neu ▸ Fertigung ▸ Formenbau: the open part becomes the reference model; without
    /// one a new part is started and the reference is read from a file.
    pub fn mould_new(&mut self, name: &str) {
        let has_part = !self.creo.home && !self.in_asm() && !self.result.polys.is_empty();
        if !has_part {
            if !self.confirm_discard() {
                return;
            }
            self.new_part_named(name);
            self.mould.reference = None;
        }
        self.mould.name = name.to_string();
        self.mould_open();
        if !has_part {
            self.say("Formenbau: Referenzmodell wählen (Referenzmodell ▸ Aus Datei …) oder das Teil modellieren und „Aktuelles Teil“ übernehmen.", MsgKind::Info);
        }
    }

    /// The open part becomes the reference model.
    pub fn mould_take_part(&mut self) {
        if self.result.polys.is_empty() {
            self.say("Formenbau: das Teil hat noch keine Volumengeometrie.", MsgKind::Warning);
            return;
        }
        self.mould.reference = Some((self.data.name.clone(), Arc::new(self.result.polys.clone()), self.result.generation));
        self.mould.split = None;
        self.mould.fitted = false;
    }

    /// A reference model from a SolidWork part, STEP or STL file.
    pub fn mould_load_reference(&mut self, path: &std::path::Path) {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let name = path.file_stem().map(|s| s.to_string_lossy().to_uppercase()).unwrap_or_default();
        let polys: Result<Vec<CPolygon>, String> = match ext.as_str() {
            "pfprt" => std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<ModelData>(&s).map_err(|e| e.to_string()))
                .map(|d| regen::run(&d).polys),
            "stl" | "step" | "stp" => {
                let imp = if ext == "stl" {
                    std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| crate::model::step_import::import_stl(&b))
                } else {
                    std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| crate::model::step_import::import(&t))
                };
                imp.map(|r| {
                    let mut out = vec![];
                    for f in &r.faces {
                        for t in &f.tris {
                            let pts = [f.verts[t[0] as usize].0, f.verts[t[1] as usize].0, f.verts[t[2] as usize].0];
                            out.extend(CPolygon::flat(&pts, 0));
                        }
                    }
                    crate::kernel::csg::orient_outward(out)
                })
            }
            _ => Err("unbekanntes Format".into()),
        };
        match polys {
            Ok(p) if !p.is_empty() => {
                self.mould.ref_counter += 1;
                self.mould.reference = Some((name, Arc::new(p), u64::MAX - self.mould.ref_counter));
                self.mould.split = None;
                self.mould.fitted = false;
            }
            Ok(_) => self.say("Formenbau: das Referenzmodell enthält keine Volumengeometrie.", MsgKind::Warning),
            Err(e) => self.say(format!("Formenbau: Referenzmodell nicht lesbar: {}", e), MsgKind::Error),
        }
    }

    fn mould_pick_reference(&mut self) {
        let Some(p) = rfd::FileDialog::new()
            .set_title("Referenzmodell wählen")
            .set_directory(self.work_dir())
            .add_filter("Teil, STEP oder STL", &["pfprt", "step", "stp", "stl"])
            .pick_file()
        else {
            return;
        };
        self.mould_load_reference(&p);
    }

    // ------------------------------------------------------------------ computing

    /// Shrinkage, workpiece, draft and parting line for the current settings.
    pub fn mould_sync(&mut self) {
        let key = self.mould.key();
        if self.mould.model.is_some() && self.mould.model_key == key {
            return;
        }
        self.mould.model_key = key;
        self.mould.model = None;
        self.mould.error = None;
        let Some((_, polys, _)) = self.mould.reference.clone() else { return };
        match mould::prepare(&polys, &self.mould.setup) {
            Ok(m) => self.mould.model = Some(Arc::new(m)),
            Err(e) => self.mould.error = Some(e),
        }
        self.mould.scene = None;
    }

    /// Splits the workpiece into core and cavity on a worker thread.
    pub fn mould_split(&mut self) {
        if self.mould.job.is_some() {
            return;
        }
        self.mould_sync();
        let Some(m) = self.mould.model.clone() else {
            self.say("Formenbau: zuerst ein Referenzmodell wählen.", MsgKind::Warning);
            return;
        };
        let out: SplitJob = Arc::new(Mutex::new(None));
        let o2 = out.clone();
        std::thread::spawn(move || {
            let r = mould::split(&m).map(|s| {
                let topo_cavity = Topology::new(&s.cavity);
                let topo_core = Topology::new(&s.core);
                SplitOut { split: s, topo_cavity, topo_core }
            });
            if let Ok(mut g) = o2.lock() {
                *g = Some(r);
            }
        });
        self.mould.job = Some((out, self.mould.key(), std::time::Instant::now()));
    }

    /// Splits on this thread (scripted demos).
    pub fn mould_split_blocking(&mut self) {
        self.mould_split();
        while let Some((j, _, _)) = &self.mould.job {
            if j.lock().map(|g| g.is_some()).unwrap_or(true) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        self.mould_poll();
    }

    fn mould_poll(&mut self) {
        let done = match &self.mould.job {
            Some((j, _, _)) => j.lock().ok().and_then(|mut g| g.take()),
            None => return,
        };
        let Some(r) = done else { return };
        let (_, key, started) = self.mould.job.take().unwrap();
        match r {
            Ok(s) => {
                let msg = format!(
                    "Formenbau: Form geteilt in {:.1} s – Kavität {} cm³, Kern {} cm³.",
                    started.elapsed().as_secs_f64(),
                    n(s.split.vol_cavity / 1000.0),
                    n(s.split.vol_core / 1000.0)
                );
                self.mould.split = Some(Arc::new(s));
                self.mould.split_key = key;
                self.mould.open_t = 1.0;
                self.mould.scene = None;
                self.say(msg, MsgKind::Success);
            }
            Err(e) => self.say(format!("Formenbau: {}", e), MsgKind::Error),
        }
    }

    pub fn mould_tick(&mut self, ctx: &egui::Context) {
        if self.mould.open && self.tab != Tab::Mould {
            self.mould.open = false;
            self.mould.playing = false;
        }
        if self.mould.job.is_some() {
            self.mould_poll();
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        if self.mould.playing {
            let now = std::time::Instant::now();
            let dt = self.mould.last.map(|l| now.duration_since(l).as_secs_f64()).unwrap_or(0.0).min(0.1);
            self.mould.last = Some(now);
            self.mould.open_t = (self.mould.open_t + dt / 2.0).min(1.0);
            if self.mould.open_t >= 1.0 {
                self.mould.playing = false;
            }
            ctx.request_repaint();
        } else {
            self.mould.last = None;
        }
    }

    fn mould_play(&mut self) {
        if self.mould.playing {
            self.mould.playing = false;
            return;
        }
        if !self.mould.fresh() {
            self.mould_split();
        }
        self.mould.open_t = 0.0;
        self.mould.playing = true;
    }

    // ------------------------------------------------------------------ export

    fn mould_export(&mut self, which: usize, fmt: Format) {
        let polys: Vec<CPolygon> = match which {
            0 | 1 => {
                let Some(s) = self.mould.split.clone().filter(|_| self.mould.fresh()) else {
                    self.say("Formenbau: zuerst „Volumen teilen“ – Kern und Kavität sind noch nicht (neu) berechnet.", MsgKind::Warning);
                    return;
                };
                if which == 0 {
                    s.split.core.clone()
                } else {
                    s.split.cavity.clone()
                }
            }
            _ => match &self.mould.model {
                Some(m) => m.part.clone(),
                None => return,
            },
        };
        let what = ["KERN", "KAVITAET", "FORMTEIL"][which.min(2)];
        let (ext, label) = if fmt == Format::Step { ("stp", "STEP") } else { ("stl", "STL") };
        let file = format!("{}_{}.{}", self.mould.name, what.to_lowercase(), ext);
        let Some(path) = rfd::FileDialog::new().set_title(format!("{} als {} exportieren", what, label)).set_directory(self.work_dir()).set_file_name(&file).add_filter(label, &[ext]).save_file()
        else {
            return;
        };
        match write_body(&polys, &format!("{}_{}", self.mould.name, what), fmt, &path) {
            Ok(()) => self.say(format!("Formenbau: {} gespeichert: {}", what, path.display()), MsgKind::Success),
            Err(e) => self.say(format!("Formenbau: Export fehlgeschlagen: {}", e), MsgKind::Error),
        }
    }

    // ------------------------------------------------------------------ ribbon

    pub fn mould_ribbon(&mut self, ui: &mut egui::Ui) {
        self.mould_sync();
        let busy = self.mould.busy();
        let has = self.mould.model.is_some();
        // ---- Referenzmodell
        let (refr, _) = group(ui, "Referenzmodell", |ui| {
            let r = large(ui, Icon::Part, "Referenz-\nmodell", !busy, false).on_hover_text("Referenzmodell: das offene Teil übernehmen oder ein Teil, STEP oder STL laden");
            stack(ui, |ui| {
                if small(ui, Icon::Taper, "Schwindung", !busy && has, self.mould.shrink_dlg).on_hover_text("Schwindungsaufmaß isotrop oder je Achse").clicked() {
                    self.mould.shrink_dlg = !self.mould.shrink_dlg;
                }
                if small(ui, Icon::Body, "Werkstück", !busy && has, self.mould.workpiece_dlg).on_hover_text("Formblock um das Referenzmodell (Aufmaß je Seite)").clicked() {
                    self.mould.workpiece_dlg = !self.mould.workpiece_dlg;
                }
            });
            (r, ())
        });
        let mut take = false;
        let mut pick = false;
        drop_menu(ui, "mould_ref", &refr, |ui| {
            ui.set_min_width(260.0);
            if menu_row(ui, Some(Icon::Part), "Aktuelles Teil übernehmen", "", !self.result.polys.is_empty(), false).clicked() {
                take = true;
            }
            if menu_row(ui, Some(Icon::Open), "Aus Datei (Teil, STEP, STL) …", "", true, false).clicked() {
                pick = true;
            }
        });
        if take {
            self.mould_take_part();
        }
        if pick {
            self.mould_pick_reference();
        }
        // ---- Analyse
        let dir_r = group(ui, "Entformbarkeit", |ui| {
            if large(ui, Icon::DraftCheck, "Formschräge", has, self.mould.show_draft).on_hover_text("Flächen nach ihrer Formschräge zur Entformrichtung einfärben").clicked() {
                self.mould.show_draft = !self.mould.show_draft;
            }
            stack(ui, |ui| {
                let uc = self.mould.model.as_ref().map(|m| m.draft.undercut_faces.len()).unwrap_or(0);
                if small(ui, Icon::ShadowAnalysis, &format!("Hinterschnitte ({})", uc), has, self.mould.show_undercut).on_hover_text("Hinterschnittene Flächen rot markieren").clicked() {
                    self.mould.show_undercut = !self.mould.show_undercut;
                }
                let r = small(ui, Icon::Flip, &format!("Entformrichtung {}", mould::PULL_DIRS[self.mould.dir_idx].0), !busy, false).on_hover_text("Richtung, in der die Düsenseite öffnet");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Mindestschräge").size(12.5).color(TEXT));
                    ui.add(egui::DragValue::new(&mut self.mould.setup.min_draft).range(0.0..=15.0).speed(0.05).max_decimals(2).suffix("°"));
                });
                r
            })
        });
        let mut set_dir = None;
        drop_menu(ui, "mould_dir", &dir_r, |ui| {
            for (i, (n, _)) in mould::PULL_DIRS.iter().enumerate() {
                if menu_row(ui, Some(Icon::Flip), &format!("Entformen in {}", n), "", true, i == self.mould.dir_idx).clicked() {
                    set_dir = Some(i);
                }
            }
        });
        if let Some(i) = set_dir {
            self.mould.dir_idx = i;
            self.mould.setup.dir = mould::pull_dir(i);
            self.mould.setup.level = None;
        }
        // ---- Teilung
        group(ui, "Teilung", |ui| {
            if large(ui, Icon::SelChain, "Trennlinie", has, self.mould.show_parting).on_hover_text("Trennlinie aus der Silhouette in Entformrichtung").clicked() {
                self.mould.show_parting = !self.mould.show_parting;
            }
            if large(ui, Icon::Plane, "Trenn-\nfläche", has, self.mould.show_surface).on_hover_text("Ebene Trennfläche durch die Trennlinie bis zum Werkstückrand").clicked() {
                self.mould.show_surface = !self.mould.show_surface;
            }
            if busy {
                if large(ui, Icon::Close, "Teilen …", false, true).clicked() {}
            } else if large(ui, Icon::Cut, "Volumen\nteilen", has, self.mould.fresh()).on_hover_text("Werkstück minus Formteil und Angusssystem in Kern und Kavität teilen").clicked() {
                self.mould_split();
            }
        });
        // ---- Angusssystem und Kühlung
        group(ui, "Anguss & Kühlung", |ui| {
            stack(ui, |ui| {
                let s = &mut self.mould.setup;
                let mut on = s.sprue.is_some();
                if chk(ui, &mut on, "Angusskegel", has && !busy) {
                    s.sprue = on.then(Sprue::default);
                }
                let mut on = s.runner.is_some();
                if chk(ui, &mut on, "Verteiler", has && !busy) {
                    s.runner = on.then(Runner::default);
                }
                let mut on = s.gate.is_some();
                if chk(ui, &mut on, "Anschnitt", has && !busy) {
                    s.gate = on.then(Gate::default);
                }
            });
            stack(ui, |ui| {
                let s = &mut self.mould.setup;
                let mut on = s.cooling.is_some();
                if chk(ui, &mut on, "Kühlkanäle", has && !busy) {
                    s.cooling = on.then(Cooling::default);
                }
                if small(ui, Icon::Options, "Maße …", has, self.mould.feed_dlg).on_hover_text("Durchmesser und Lage von Anguss, Verteiler, Anschnitt und Kühlkanälen").clicked() {
                    self.mould.feed_dlg = !self.mould.feed_dlg;
                }
            });
        });
        // ---- Formöffnung
        group(ui, "Formöffnung", |ui| {
            let playing = self.mould.playing;
            if large(ui, if playing { Icon::SimPause } else { Icon::Simulate }, if playing { "Pause" } else { "Form\nöffnen" }, has, playing).on_hover_text("Die Formhälften fahren in Entformrichtung auseinander").clicked() {
                self.mould_play();
            }
            stack(ui, |ui| {
                if small(ui, Icon::Undo, "Form schließen", self.mould.split.is_some(), false).clicked() {
                    self.mould.playing = false;
                    self.mould.open_t = 0.0;
                }
                ui.add_enabled(self.mould.split.is_some(), egui::Slider::new(&mut self.mould.open_t, 0.0..=1.0).show_value(false));
            });
        });
        // ---- Ausgabe
        let fresh = self.mould.fresh();
        let mut exp = None;
        group(ui, "Ausgabe", |ui| {
            stack(ui, |ui| {
                if small(ui, Icon::Export, "Kern als STL", fresh, false).clicked() {
                    exp = Some((0, Format::StlBinary));
                }
                if small(ui, Icon::Export, "Kavität als STL", fresh, false).clicked() {
                    exp = Some((1, Format::StlBinary));
                }
                if small(ui, Icon::Export, "Formteil als STL", has, false).clicked() {
                    exp = Some((2, Format::StlBinary));
                }
            });
            stack(ui, |ui| {
                if small(ui, Icon::Export, "Kern als STEP", fresh, false).clicked() {
                    exp = Some((0, Format::Step));
                }
                if small(ui, Icon::Export, "Kavität als STEP", fresh, false).clicked() {
                    exp = Some((1, Format::Step));
                }
            });
        });
        if let Some((w, f)) = exp {
            self.mould_export(w, f);
        }
        group(ui, "Schließen", |ui| {
            if large(ui, Icon::Close, "Formenbau\nschließen", true, false).clicked() {
                self.mould_close();
            }
        });
    }

    // ------------------------------------------------------------------ panel

    pub fn mould_panel(&mut self, ui: &mut egui::Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        ui.painter().rect_filled(r.expand2(vec2(4.0, 0.0)), 0.0, TITLE_BG);
        icons::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(20.0, 20.0)), Icon::Mold, true);
        ui.painter().text(pos2(r.left() + 34.0, r.center().y), Align2::LEFT_CENTER, format!("Formenbau – {}", self.mould.name), FontId::proportional(14.0), TEXT);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
            self.mould_panel_body(ui);
        });
    }

    fn mould_panel_body(&mut self, ui: &mut egui::Ui) {
        let mu = &mut self.mould;
        section(ui, Icon::Part, "Referenzmodell");
        match &mu.reference {
            Some((name, p, _)) => {
                line(ui, "Teil", name.clone());
                line(ui, "Polygone", p.len().to_string());
            }
            None => {
                ui.label(RichText::new("Kein Referenzmodell. Referenzmodell ▸ Aktuelles Teil oder Aus Datei.").size(12.5).color(DIM_TEXT));
            }
        }
        let f = mu.setup.shrink.factors();
        line(ui, "Schwindung", if mu.setup.shrink.per_axis { format!("X {} · Y {} · Z {} %", n(mu.setup.shrink.pct[0]), n(mu.setup.shrink.pct[1]), n(mu.setup.shrink.pct[2])) } else { format!("{} % isotrop", n(mu.setup.shrink.pct[0])) });
        line(ui, "Faktor", format!("{} / {} / {}", n(f[0]), n(f[1]), n(f[2])));
        if let Some(e) = &mu.error {
            ui.label(RichText::new(e).size(12.5).color(Color32::from_rgb(196, 40, 30)));
        }
        let Some(m) = mu.model.clone() else { return };
        let ext = m.wp_hi - m.wp_lo;
        let pe = m.part_hi - m.part_lo;
        section(ui, Icon::Body, "Werkstück");
        line(ui, "Formteil", format!("{} × {} × {} mm", n(pe.x), n(pe.y), n(pe.z)));
        line(ui, "Werkstück", format!("{} × {} × {} mm", n(ext.x), n(ext.y), n(ext.z)));
        line(ui, "Entformrichtung", mould::PULL_DIRS[mu.dir_idx].0.to_string());
        section(ui, Icon::DraftCheck, "Formschräge");
        let total: f64 = m.draft.area.iter().sum::<f64>().max(1e-9);
        for (k, c) in DraftClass::ALL.iter().enumerate() {
            ui.horizontal(|ui| {
                let (sw, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                let col = c.color();
                ui.painter().rect_filled(sw, 0.0, c32([col[0], col[1], col[2]]));
                ui.label(RichText::new(c.label()).size(12.5).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("{} %", n(m.draft.area[k] / total * 100.0))).size(12.5).color(TEXT));
                });
            });
        }
        if m.draft.undercut_faces.is_empty() {
            ui.label(RichText::new("Keine Hinterschnitte – das Teil ist entformbar.").size(12.5).color(Color32::from_rgb(30, 130, 60)));
        } else {
            ui.label(
                RichText::new(format!("{} Hinterschnittfläche(n), {} mm² – Schieber oder Kernzug nötig.", m.draft.undercut_faces.len(), n(m.draft.undercut_area)))
                    .size(12.5)
                    .color(Color32::from_rgb(196, 40, 30)),
            );
        }
        section(ui, Icon::SelChain, "Trennlinie und Trennfläche");
        line(ui, "Trennebene", format!("{} mm", n(m.parting.level)));
        line(ui, "Länge der Trennlinie", format!("{} mm", n(m.parting.length())));
        let mut own = mu.setup.level.is_some();
        if chk(ui, &mut own, "Höhe der Trennebene vorgeben", !mu.busy()) {
            mu.setup.level = own.then_some(m.parting.level);
        }
        if let Some(l) = &mut mu.setup.level {
            num(ui, "Trennebene", l, m.part_lo.z, m.part_hi.z, "mm", 2);
        }
        section(ui, Icon::Cut, "Kern und Kavität");
        match (&mu.split, mu.fresh()) {
            (Some(s), fresh) => {
                let sp = &s.split;
                line(ui, "Werkstück", format!("{} cm³", n(sp.vol_workpiece / 1000.0)));
                line(ui, "Formteil", format!("{} cm³", n(sp.vol_part / 1000.0)));
                if sp.vol_feed > 0.0 {
                    line(ui, "Angusssystem", format!("{} cm³", n(sp.vol_feed / 1000.0)));
                }
                line(ui, "Kavität (Düsenseite)", format!("{} cm³", n(sp.vol_cavity / 1000.0)));
                line(ui, "Kern (Auswerferseite)", format!("{} cm³", n(sp.vol_core / 1000.0)));
                if !fresh {
                    ui.label(RichText::new("Einstellungen geändert – bitte neu teilen.").size(12.5).color(Color32::from_rgb(196, 90, 10)));
                }
            }
            _ => {
                ui.label(RichText::new(if mu.busy() { "Wird geteilt …" } else { "Noch nicht geteilt: Teilung ▸ Volumen teilen." }).size(12.5).color(DIM_TEXT));
            }
        }
        section(ui, Icon::DispShaded, "Anzeige");
        for (v, label) in [
            (&mut mu.show_part, "Formteil"),
            (&mut mu.show_workpiece, "Werkstück"),
            (&mut mu.show_feed, "Anguss und Kühlkanäle"),
            (&mut mu.show_cavity, "Kavität"),
            (&mut mu.show_core, "Kern"),
        ] {
            chk(ui, v, label, true);
        }
    }

    // ------------------------------------------------------------------ dialogs

    pub fn mould_windows(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Mould {
            return;
        }
        let mu = &mut self.mould;
        if mu.shrink_dlg {
            let s = &mut mu.setup.shrink;
            let mut org = mu.setup.origin;
            let part_c = mu.model.as_ref().map(|m| {
                let c = (m.part_lo + m.part_hi) * 0.5;
                m.frame.world(c)
            });
            mu.shrink_dlg = cwin(ctx, "mould_shrink", "Schwindung", false, pos2(460.0, 170.0), 340.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.radio_value(&mut s.per_axis, false, "Isotrop");
                    ui.radio_value(&mut s.per_axis, true, "Je Achse");
                });
                if s.per_axis {
                    for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
                        num(ui, &format!("Schwindung {}", a), &mut s.pct[i], -5.0, 10.0, "%", 3);
                    }
                } else {
                    num(ui, "Schwindung", &mut s.pct[0], -5.0, 10.0, "%", 3);
                }
                ui.label(RichText::new("Die Form wird um 1 + S/100 größer als das Formteil.").size(12.0).color(DIM_TEXT));
                ui.horizontal(|ui| {
                    ui.label("Bezug:");
                    if ui.radio(org == V3::ZERO, "KS-Ursprung").clicked() {
                        org = V3::ZERO;
                    }
                    if let Some(c) = part_c {
                        if ui.radio(org != V3::ZERO, "Teilmitte").clicked() {
                            org = c;
                        }
                    }
                });
                ui.add_space(6.0);
            });
            mu.setup.origin = org;
        }
        if mu.workpiece_dlg {
            let m = &mut mu.setup.margin;
            mu.workpiece_dlg = cwin(ctx, "mould_wp", "Werkstück", false, pos2(480.0, 190.0), 340.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                ui.add_space(6.0);
                ui.label(RichText::new("Aufmaß um das Formteil, je Seite").size(12.5).color(DIM_TEXT));
                num(ui, "Längs (e1)", &mut m[0], 1.0, 300.0, "mm", 1);
                num(ui, "Quer (e2)", &mut m[1], 1.0, 300.0, "mm", 1);
                num(ui, "In Entformrichtung", &mut m[2], 1.0, 300.0, "mm", 1);
                ui.add_space(6.0);
            });
        }
        if mu.feed_dlg {
            let s = &mut mu.setup;
            mu.feed_dlg = cwin(ctx, "mould_feed", "Anguss und Kühlung", false, pos2(500.0, 170.0), 360.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                ui.add_space(4.0);
                if let Some(sp) = &mut s.sprue {
                    lbl(ui, "Angusskegel");
                    num(ui, "Ø oben (Düse)", &mut sp.d_top, 1.0, 20.0, "mm", 1);
                    num(ui, "Ø an der Trennebene", &mut sp.d_bottom, 1.0, 30.0, "mm", 1);
                    num(ui, "Abstand zum Formteil", &mut sp.offset, 2.0, 200.0, "mm", 1);
                }
                if let Some(r) = &mut s.runner {
                    lbl(ui, "Verteiler");
                    num(ui, "Durchmesser", &mut r.dia, 1.0, 20.0, "mm", 1);
                }
                if let Some(g) = &mut s.gate {
                    lbl(ui, "Anschnitt");
                    num(ui, "Breite", &mut g.width, 0.3, 20.0, "mm", 2);
                    num(ui, "Höhe", &mut g.height, 0.2, 10.0, "mm", 2);
                    num(ui, "Länge", &mut g.length, 0.5, 20.0, "mm", 1);
                }
                if let Some(c) = &mut s.cooling {
                    lbl(ui, "Kühlkanäle");
                    num(ui, "Durchmesser", &mut c.dia, 2.0, 30.0, "mm", 1);
                    let mut k = c.count as f64;
                    if num(ui, "Anzahl je Hälfte", &mut k, 1.0, 12.0, "", 0) {
                        c.count = k.round() as usize;
                    }
                    num(ui, "Abstand zum Formteil", &mut c.clearance, 1.0, 100.0, "mm", 1);
                }
                if s.sprue.is_none() && s.runner.is_none() && s.gate.is_none() && s.cooling.is_none() {
                    ui.label(RichText::new("Anguss, Verteiler, Anschnitt oder Kühlkanäle im Menüband einschalten.").size(12.5).color(DIM_TEXT));
                }
                ui.add_space(6.0);
            });
        }
    }

    // ------------------------------------------------------------------ graphics

    fn mould_offsets(&self) -> (V3, V3) {
        let Some(m) = &self.mould.model else { return (V3::ZERO, V3::ZERO) };
        if self.mould.split.is_none() {
            return (V3::ZERO, V3::ZERO);
        }
        // ease in and out; the cavity (nozzle side) stays, the core and the part move back
        let t = self.mould.open_t.clamp(0.0, 1.0);
        let e = t * t * (3.0 - 2.0 * t);
        let s = self.mould.travel() * e;
        (m.frame.d * (s * 0.35), -m.frame.d * (s * 0.65))
    }

    fn mould_scene(&mut self) -> Arc<ModelBuffers> {
        let mu = &self.mould;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (mu.model_key, mu.split.as_ref().map(|s| Arc::as_ptr(s) as usize), mu.fresh()).hash(&mut h);
        (mu.show_part, mu.show_workpiece, mu.show_draft, mu.show_undercut, mu.show_feed, mu.show_cavity, mu.show_core).hash(&mut h);
        mu.open_t.to_bits().hash(&mut h);
        mu.setup.min_draft.to_bits().hash(&mut h);
        let key = h.finish();
        if let Some((k, b)) = &mu.scene {
            if *k == key {
                return b.clone();
            }
        }
        let (off_cav, off_core) = self.mould_offsets();
        let mu = &self.mould;
        let mut solid = vec![];
        let mut edges = vec![];
        if let Some(m) = &mu.model {
            let split = mu.split.as_ref().filter(|_| mu.fresh());
            if mu.show_part {
                let t = &m.topo;
                for pi in 0..t.polys.len() {
                    let cls = m.draft.class.get(pi).copied().unwrap_or(DraftClass::None);
                    let col = if mu.show_draft {
                        mould::draft_color(m.draft.angle[pi], cls, m.draft.min_draft)
                    } else if mu.show_undercut && cls == DraftClass::Undercut {
                        let c = DraftClass::Undercut.color();
                        [c[0], c[1], c[2]]
                    } else {
                        COL_PART
                    };
                    let p = &t.polys[pi];
                    let nn = t.planes[pi].n;
                    for k in 1..p.len() - 1 {
                        for &j in &[0, k, k + 1] {
                            let v = t.positions[p[j]] + off_core;
                            solid.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32, nn.x as f32, nn.y as f32, nn.z as f32, col[0], col[1], col[2]]);
                        }
                    }
                }
                push_edges(&mut edges, t, off_core);
            }
            match split {
                Some(s) => {
                    if mu.show_cavity {
                        for p in &s.split.cavity {
                            push_poly(&mut solid, p, off_cav, COL_CAVITY);
                        }
                        push_edges(&mut edges, &s.topo_cavity, off_cav);
                    }
                    if mu.show_core {
                        for p in &s.split.core {
                            push_poly(&mut solid, p, off_core, COL_CORE);
                        }
                        push_edges(&mut edges, &s.topo_core, off_core);
                    }
                }
                None => {
                    if mu.show_feed {
                        for b in &m.feed {
                            for p in b {
                                push_poly(&mut solid, p, V3::ZERO, COL_FEED);
                            }
                        }
                        for b in m.cool_cavity.iter().chain(&m.cool_core) {
                            for p in b {
                                push_poly(&mut solid, p, V3::ZERO, COL_COOL);
                            }
                        }
                    }
                }
            }
        }
        self.mould.counter += 1;
        let generation = (1u64 << 62) + self.mould.counter;
        let b = Arc::new(ModelBuffers { generation, solid, edges, bodies: Default::default(), dirty: None });
        self.mould.scene = Some((key, b.clone()));
        b
    }

    pub fn mould_viewport(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        super::ui::no_hand(ui.ctx(), resp.id);
        self.viewport_size = (rect.width().max(1.0), rect.height().max(1.0));
        let size = self.viewport_size;
        self.mould_sync();
        {
            let st = super::tipps_rules::MouldState {
                has_reference: self.mould.reference.is_some(),
                model: self.mould.model.as_deref(),
                setup: &self.mould.setup,
                split_done: self.mould.split.is_some(),
                running: self.mould.job.is_some(),
                error: self.mould.error.as_deref(),
            };
            super::tipps::card(ui, rect, "mould", &super::tipps_rules::mould(&st), 0.0);
        }
        let mut bb = crate::kernel::math::BBox::default();
        if let Some(m) = &self.mould.model {
            for p in &m.workpiece {
                for q in &p.v {
                    bb.add(q.p);
                }
            }
            if self.mould.split.is_some() {
                let s = self.mould.travel();
                bb.add(bb.max + m.frame.d * s * 0.35);
                bb.add(bb.min - m.frame.d * s * 0.65);
            }
        } else {
            bb.add(V3::splat(-50.0));
            bb.add(V3::splat(50.0));
        }
        if self.fit_pending || !self.mould.fitted {
            self.camera.fit(&bb, size.0 / size.1);
            self.fit_pending = false;
            self.mould.fitted = self.mould.model.is_some();
        }
        self.camera.depth = bb.diagonal() * 10.0 + 2000.0;
        // navigation as everywhere in SolidWork
        let (scroll, zoom, mods, pointer) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers, i.pointer.clone()));
        let local = |p: Pos2| (p.x - rect.min.x, p.y - rect.min.y);
        if let Some(hp) = resp.hover_pos() {
            if zoom != 1.0 {
                self.camera.zoom_at(1.0 / zoom as f64, local(hp), size);
            }
            if scroll.y != 0.0 || scroll.x != 0.0 {
                if mods.shift {
                    self.camera.pan(-scroll.x, -scroll.y, size.1);
                } else if mods.alt {
                    self.camera.orbit(-scroll.x, -scroll.y);
                } else {
                    self.camera.zoom_at((-scroll.y as f64 * 0.0025).exp(), local(hp), size);
                }
            }
        }
        let delta = pointer.delta();
        let orbit_btn = pointer.middle_down() || pointer.secondary_down() || pointer.primary_down();
        if resp.dragged() && orbit_btn && (delta.x != 0.0 || delta.y != 0.0) {
            if mods.shift {
                self.camera.pan(delta.x, delta.y, size.1);
            } else if mods.ctrl {
                self.camera.zoom_at((delta.y as f64 * 0.01).exp(), (size.0 / 2.0, size.1 / 2.0), size);
            } else {
                self.camera.orbit(delta.x, delta.y);
            }
        }
        // ---- frame
        let model = self.mould_scene();
        let (off_cav, off_core) = self.mould_offsets();
        let mut lines = vec![];
        let mut glass = vec![];
        let fresh = self.mould.fresh();
        if let Some(m) = self.mould.model.clone() {
            let f = &m.frame;
            let (lo, hi) = (m.wp_lo, m.wp_hi);
            let corners = |z: f64| [V3::new(lo.x, lo.y, z), V3::new(hi.x, lo.y, z), V3::new(hi.x, hi.y, z), V3::new(lo.x, hi.y, z)].map(|p| f.world(p));
            let split_shown = fresh && (self.mould.show_cavity || self.mould.show_core);
            if self.mould.show_workpiece && !split_shown {
                let c = [0.30, 0.36, 0.42, 0.9];
                let (b, t) = (corners(lo.z), corners(hi.z));
                for i in 0..4 {
                    push_line(&mut lines, b[i], b[(i + 1) % 4], c);
                    push_line(&mut lines, t[i], t[(i + 1) % 4], c);
                    push_line(&mut lines, b[i], t[i], c);
                }
                let gc = [0.55, 0.70, 0.86, 0.10];
                for q in [[b[0], b[1], b[2], b[3]], [t[0], t[1], t[2], t[3]], [b[0], b[1], t[1], t[0]], [b[1], b[2], t[2], t[1]], [b[2], b[3], t[3], t[2]], [b[3], b[0], t[0], t[3]]] {
                    push_glass_quad(&mut glass, q, gc);
                }
            }
            if self.mould.show_parting {
                let c = [0.85, 0.10, 0.55, 1.0];
                let lift = f.d * 0.05;
                for (a, b) in &m.parting.edges {
                    push_line(&mut lines, *a + off_core + lift, *b + off_core + lift, c);
                    push_line(&mut lines, *a + off_core - lift, *b + off_core - lift, c);
                }
            }
            if self.mould.show_surface {
                let q = corners(m.parting.level);
                let off = if split_shown { off_core } else { V3::ZERO };
                push_glass_quad(&mut glass, q.map(|p| p + off), [0.72, 0.45, 0.85, 0.28]);
                for i in 0..4 {
                    push_line(&mut lines, q[i] + off, q[(i + 1) % 4] + off, [0.55, 0.25, 0.70, 1.0]);
                }
            }
            if self.mould.split.is_some() && !split_shown && !fresh {
                // nothing: settings changed, the old halves are not drawn
            }
            if let (Some(sp), true) = (m.sprue_at, self.mould.show_feed && !split_shown) {
                let p = f.world(V3::new(sp.x, sp.y, hi.z));
                push_line(&mut lines, p, p + f.d * 15.0, [0.92, 0.42, 0.20, 1.0]);
            }
        }
        let frame = FrameData {
            mvp: self.camera.proj(size.0 / size.1) * self.camera.view(),
            view: self.camera.view(),
            model,
            color: [1.0, 1.0, 1.0],
            opacity: 1.0,
            style: if matches!(self.style, Style::Wireframe | Style::HiddenLine | Style::NoHidden) { self.style } else { Style::ShadedEdges },
            section: None,
            hl_tris: Arc::new(vec![]),
            hl_color: [0.0; 4],
            hover_tris: Arc::new(vec![]),
            overlay: Arc::new(vec![]),
            lines,
            glass,
            depth_bias: 0.0004,
        };
        let painter = ui.painter_at(rect);
        super::ui::graphics_background_bg(&painter, rect, self.creo.bg);
        if let Some(rend) = &self.renderer {
            let rend = rend.clone();
            let frame = Arc::new(frame);
            let cb = eframe::egui_glow::CallbackFn::new(move |_info, p| {
                rend.lock().unwrap().paint(p.gl(), &frame);
            });
            painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
        }
        // ---- overlays
        let font = FontId::proportional(12.5);
        if self.mould.show_draft && self.mould.model.is_some() && self.mould.show_part {
            let items: Vec<(String, [f32; 4])> = DraftClass::ALL.iter().map(|c| (c.label().to_string(), c.color())).collect();
            let w = 270.0;
            let h = 26.0 + items.len() as f32 * 20.0 + 6.0;
            let r = Rect::from_min_size(pos2(rect.left() + 14.0, rect.bottom() - h - 14.0), vec2(w, h));
            painter.rect_filled(r, 3.0, Color32::from_rgba_unmultiplied(250, 251, 252, 235));
            painter.rect_stroke(r, 3.0, Stroke::new(1.0_f32, Color32::from_rgb(170, 176, 184)), StrokeKind::Inside);
            let title = format!("Formschräge (mind. {}°) in {}", n(self.mould.setup.min_draft), mould::PULL_DIRS[self.mould.dir_idx].0);
            painter.text(r.left_top() + vec2(10.0, 14.0), Align2::LEFT_CENTER, title, font.clone(), Color32::from_rgb(40, 44, 50));
            for (i, (label, c)) in items.iter().enumerate() {
                let y = r.top() + 26.0 + i as f32 * 20.0 + 9.0;
                let sw = Rect::from_min_size(pos2(r.left() + 10.0, y - 7.0), vec2(18.0, 14.0));
                painter.rect_filled(sw, 0.0, c32([c[0], c[1], c[2]]));
                painter.rect_stroke(sw, 0.0, Stroke::new(1.0_f32, Color32::from_rgb(90, 96, 104)), StrokeKind::Inside);
                painter.text(pos2(r.left() + 36.0, y), Align2::LEFT_CENTER, label, font.clone(), Color32::from_rgb(40, 44, 50));
            }
        }
        // the pull direction as an arrow at the workpiece corner
        if let Some(m) = &self.mould.model {
            let cam = self.camera;
            let to = |p: V3| cam.project(p, size).map(|s| pos2(rect.min.x + s.0, rect.min.y + s.1));
            let base = m.frame.world(V3::new(m.wp_hi.x, m.wp_lo.y, m.wp_hi.z)) + off_cav * 0.0;
            let tip = base + m.frame.d * ((m.wp_hi.z - m.wp_lo.z) * 0.6);
            if let (Some(a), Some(b)) = (to(base), to(tip)) {
                let col = Color32::from_rgb(214, 48, 40);
                painter.arrow(a, b - a, Stroke::new(2.5_f32, col));
                painter.text(b + vec2(6.0, -4.0), Align2::LEFT_BOTTOM, "Entformrichtung", FontId::proportional(12.0), col);
            }
        }
        let msg = if self.mould.reference.is_none() {
            Some("Referenzmodell wählen: Referenzmodell ▸ Aktuelles Teil übernehmen oder Aus Datei …".to_string())
        } else if self.mould.busy() {
            Some("Werkstück wird in Kern und Kavität geteilt …".to_string())
        } else if self.mould.split.is_some() && !fresh {
            Some("Einstellungen geändert – Kern und Kavität bitte neu teilen.".to_string())
        } else {
            None
        };
        if let Some(t) = msg {
            painter.text(rect.center_top() + vec2(0.0, 52.0), Align2::CENTER_TOP, t, FontId::proportional(13.5), Color32::from_rgb(196, 90, 10));
        }
    }
}

fn lbl(ui: &mut egui::Ui, t: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(t).strong().size(13.0).color(LABEL));
}
