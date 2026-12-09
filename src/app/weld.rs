//! The Schweißen application of an assembly: its ribbon tab, the seam dashboard (Kehlnaht,
//! Stumpfnaht, Punktnaht, Lochnaht), picking edges and face pairs between components, the
//! ISO 2553 weld symbols in the graphics window and in drawings, and the weld table.
//! The engine lives in `crate::model::weld`.

use super::dlgkit::{btn, chk, combo, cwin, hline, lbl, lbl_bold, lbl_dim, pad};
use super::icons::Icon;
use super::ribbon::{group, large, rich_tip, small, stack};
use super::*;
use crate::kernel::topology::{EdgeRef, FaceRef};
use crate::model::weld::{self as wd, Groove, IsoSymbol, SymPrim, Weld, WeldRef, WeldSet, WeldType};
use eframe::egui::{self, pos2, vec2, Color32, Pos2, RichText, Stroke};

/// State of the welding application.
#[derive(Default)]
pub struct WeldUi {
    /// the Schweißen tab is shown (the application is running)
    pub active: bool,
    /// seam being created or redefined
    pub edit: Option<WeldEdit>,
    pub table_open: bool,
    pub setup_open: bool,
    /// seam highlighted in the table
    pub sel: Option<u64>,
}

pub struct WeldEdit {
    pub weld: Weld,
    pub is_new: bool,
    /// first face of a face pair, waiting for the second
    pub pending: Option<(u64, FaceRef)>,
    pub intermittent: bool,
    pub seg: f64,
    pub pitch: f64,
}


fn type_icon(t: WeldType) -> Icon {
    match t {
        WeldType::Fillet => Icon::WeldFillet,
        WeldType::Groove => Icon::WeldGroove,
        WeldType::Spot => Icon::WeldSpot,
        WeldType::Plug => Icon::WeldPlug,
    }
}

impl App {
    fn welds(&self) -> Option<&WeldSet> {
        self.asm.as_ref().map(|a| &a.data.welds)
    }

    /// Every seam with its plate thicknesses for the Tipps card. Resolving the seams walks the
    /// parts' topology, so the answer is kept for a second, or until the seams change.
    pub(super) fn weld_facts(&self, ctx_ui: &egui::Context) -> Vec<super::tipps_rules::WeldFacts> {
        let Some(a) = self.asm.as_ref() else { return vec![] };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            serde_json::to_string(&a.data.welds).unwrap_or_default().hash(&mut h);
            a.data.components.len().hash(&mut h);
            h.finish()
        };
        let now = ctx_ui.input(|i| i.time);
        let id = egui::Id::new("weld_facts");
        type Cached = (u64, f64, std::sync::Arc<Vec<super::tipps_rules::WeldFacts>>);
        if let Some((k, at, v)) = ctx_ui.data(|d| d.get_temp::<Cached>(id)) {
            if k == key && now - at < 1.0 {
                return v.iter().map(clone_facts).collect();
            }
        }
        let ctx = wd::Ctx::of(&a.data, &a.res);
        let facts: Vec<super::tipps_rules::WeldFacts> = a
            .data
            .welds
            .welds
            .iter()
            .filter(|w| !w.suppressed)
            .map(|w| {
                let (mut t_min, mut t_max, mut error) = (0.0_f64, 0.0_f64, None);
                match wd::seams(w, &ctx) {
                    Ok(seams) => {
                        let ts: Vec<f64> = seams.iter().flat_map(|q| [q.thick_c, q.thick_p, q.thick]).filter(|t| *t > 0.0).collect();
                        t_min = ts.iter().cloned().fold(f64::INFINITY, f64::min);
                        t_max = ts.iter().cloned().fold(0.0, f64::max);
                        if !t_min.is_finite() {
                            t_min = 0.0;
                        }
                    }
                    Err(e) => error = Some(e),
                }
                super::tipps_rules::WeldFacts {
                    name: w.name.clone(),
                    ty: w.ty,
                    size: if w.ty == WeldType::Fillet { w.throat(std::f64::consts::FRAC_PI_2) } else { w.size },
                    t_min,
                    t_max,
                    segment: w.intermittent.map(|(l, _)| l),
                    field: w.field,
                    error,
                }
            })
            .collect();
        let shared = std::sync::Arc::new(facts);
        ctx_ui.data_mut(|d| d.insert_temp(id, (key, now, shared.clone())));
        shared.iter().map(clone_facts).collect()
    }

    /// Anwendungen ▸ Schweißen in an assembly: starts (or ends) the welding application.
    pub fn weld_app_toggle(&mut self) {
        if self.weld.active {
            self.weld_app_close();
            return;
        }
        if !self.in_asm() {
            return;
        }
        self.weld.active = true;
        self.tab = Tab::Weld;
        self.say("Schweißen: Nähte zwischen den Komponenten definieren. Kante oder zwei Flächen wählen, dann die Nahtart.", MsgKind::Info);
    }

    pub fn weld_app_close(&mut self) {
        self.weld.active = false;
        self.weld.edit = None;
        self.weld.table_open = false;
        self.weld.setup_open = false;
        if self.tab == Tab::Weld {
            self.tab = Tab::Apps;
        }
    }

    // ------------------------------------------------------------ ribbon

    pub fn weld_ribbon(&mut self, ui: &mut egui::Ui) {
        if !self.in_asm() {
            self.weld_app_close();
            return;
        }
        let free = self.weld.edit.is_none() && !self.busy();
        let n = self.welds().map(|w| w.welds.len()).unwrap_or(0);
        group(ui, "Einrichten", |ui| {
            if rich_tip(
                large(ui, Icon::WeldSetup, "Schweiß-\nparameter", true, self.weld.setup_open),
                Icon::WeldSetup,
                "Schweißparameter",
                "Zusatzwerkstoff und Anzeige der Schweißnähte festlegen.",
            )
            .clicked()
            {
                self.weld.setup_open = !self.weld.setup_open;
            }
        });
        group(ui, "Nähte", |ui| {
            for (t, label, text) in [
                (WeldType::Fillet, "Kehlnaht", "Kehlnaht in der Ecke zwischen zwei Komponenten: a-Maß oder Schenkellänge, durchgehend oder unterbrochen."),
                (WeldType::Groove, "Stumpfnaht", "Stumpfnaht an der Fuge zweier Komponenten: I-, V-, Y- oder HV-Naht mit Fugenvorbereitung."),
                (WeldType::Spot, "Punktnaht", "Schweißpunkte entlang einer Kante oder zwischen zwei aufeinanderliegenden Flächen."),
                (WeldType::Plug, "Lochnaht", "Lochnähte: Bohrungen im oberen Blech, mit Schweißgut gefüllt."),
            ] {
                if rich_tip(large(ui, type_icon(t), label, free, self.weld.edit.as_ref().is_some_and(|e| e.weld.ty == t)), type_icon(t), label, text).clicked() {
                    self.weld_start(t);
                }
            }
        });
        group(ui, "Nahtvorbereitung", |ui| {
            let sel = self.weld.sel.and_then(|id| self.welds().and_then(|s| s.welds.iter().find(|w| w.id == id)).cloned());
            let can = sel.as_ref().is_some_and(|w| matches!(w.ty, WeldType::Groove | WeldType::Plug)) && free;
            let on = sel.as_ref().is_some_and(|w| w.prepare);
            if rich_tip(
                large(ui, Icon::WeldPrep, "Kanten-\nvorbereitung", can, on && can),
                Icon::WeldPrep,
                "Kantenvorbereitung",
                "Fugenflanken, Stegabstand und Lochbohrungen der gewählten Naht in die Bauteile schneiden oder wieder entfernen.",
            )
            .clicked()
            {
                if let Some(w) = sel {
                    let id = w.id;
                    let label = if w.prepare { format!("{}: Kantenvorbereitung entfernt.", w.name) } else { format!("{}: Kantenvorbereitung in die Bauteile geschnitten.", w.name) };
                    self.asm_commit(&label, |d| {
                        if let Some(w) = d.welds.welds.iter_mut().find(|w| w.id == id) {
                            w.prepare = !w.prepare;
                        }
                    });
                }
            }
        });
        group(ui, "Anmerkungen", |ui| {
            let (sym, drw) = self.welds().map(|w| (w.symbols, w.in_drawings)).unwrap_or((true, true));
            if rich_tip(large(ui, Icon::WeldSymbol, "Schweiß-\nsymbole", n > 0, sym), Icon::WeldSymbol, "Schweißsymbole", "Schweißsymbole nach ISO 2553 als 3D-Anmerkungen an den Nähten anzeigen.").clicked() {
                if let Some(a) = &mut self.asm {
                    a.data.welds.symbols = !sym;
                }
            }
            stack(ui, |ui| {
                if small(ui, Icon::WeldSymbol, "In Zeichnungen zeigen", n > 0, drw).clicked() {
                    if let Some(a) = &mut self.asm {
                        a.data.welds.in_drawings = !drw;
                        self.dirty = true;
                    }
                }
            });
        });
        group(ui, "Informationen", |ui| {
            if rich_tip(
                large(ui, Icon::WeldTable, "Schweißnaht-\ntabelle", true, self.weld.table_open),
                Icon::WeldTable,
                "Schweißnahttabelle",
                "Alle Nähte mit Art, Symbol, Nahtlänge, Anzahl und Masse des Zusatzwerkstoffs; Nähte bearbeiten, unterdrücken und löschen.",
            )
            .clicked()
            {
                self.weld.table_open = !self.weld.table_open;
            }
            stack(ui, |ui| {
                if small(ui, Icon::Export, "Tabelle exportieren", n > 0, false).clicked() {
                    self.weld_export_csv();
                }
            });
        });
        group(ui, "Schließen", |ui| {
            if rich_tip(large(ui, Icon::Cancel, "Schweißen\nschließen", free, false), Icon::Cancel, "Schweißen schließen", "Die Anwendung Schweißen beenden. Die Nähte bleiben in der Baugruppe gespeichert.").clicked() {
                self.weld_app_close();
            }
        });
    }

    // ------------------------------------------------------------ dashboard

    pub fn weld_start(&mut self, t: WeldType) {
        let Some(set) = self.welds() else { return };
        let mut w = Weld::new(set.next_id(), t);
        w.groove = Groove::V;
        w.angle = w.groove.default_angle();
        let mut e = WeldEdit { weld: w, is_new: true, pending: None, intermittent: false, seg: 50.0, pitch: 100.0 };
        // what is already selected becomes the first references
        let picks = std::mem::take(&mut self.selection);
        for p in picks {
            self.weld_take_pick(&mut e, p);
        }
        self.weld.edit = Some(e);
        self.say(
            match t {
                WeldType::Fillet => "Kehlnaht: Kante einer Komponente wählen, die auf einer anderen aufliegt, oder zwei Flächen (freie Fläche, dann Auflagefläche).",
                WeldType::Groove => "Stumpfnaht: obere Kante an der Fuge zweier Komponenten wählen.",
                WeldType::Spot => "Punktnaht: Kante des oberen Blechs oder zwei aufeinanderliegende Flächen wählen.",
                WeldType::Plug => "Lochnaht: Kante des oberen Blechs oder zwei aufeinanderliegende Flächen wählen.",
            },
            MsgKind::Prompt,
        );
    }

    pub fn weld_redefine(&mut self, id: u64) {
        let Some(w) = self.welds().and_then(|s| s.welds.iter().find(|w| w.id == id)).cloned() else { return };
        let (intermittent, seg, pitch) = match w.intermittent {
            Some((l, p)) => (true, l, p),
            None => (false, 50.0, 100.0),
        };
        self.weld.active = true;
        self.tab = Tab::Weld;
        self.weld.edit = Some(WeldEdit { weld: w, is_new: false, pending: None, intermittent, seg, pitch });
    }

    /// A pick in the graphics window while the dashboard waits for references.
    pub fn weld_click(&mut self, p: Option<Pick>) -> bool {
        let Some(mut e) = self.weld.edit.take() else { return false };
        if let Some(p) = p {
            self.weld_take_pick(&mut e, p);
        }
        self.weld.edit = Some(e);
        true
    }

    fn weld_take_pick(&mut self, e: &mut WeldEdit, p: Pick) {
        let Some(v) = self.asm_view() else { return };
        let t = &v.display.topo;
        match p {
            Pick::Edge(ci) => {
                let Some(c) = t.chains.get(ci) else { return };
                let Some(&comp) = v.display.tag_owner.get(&t.face_tag(c.face_a)) else { return };
                let Some(x) = v.shown.get(&comp).map(|pl| pl.inverse()) else { return };
                let r = t.edge_ref(ci);
                let edge = EdgeRef { a: x.point(r.a), m: x.point(r.m), b: x.point(r.b), n1: x.vector(r.n1), n2: x.vector(r.n2), closed: r.closed };
                let wr = WeldRef::Edge { comp, edge };
                if let Some(i) = e.weld.refs.iter().position(|q| matches!(q, WeldRef::Edge { comp: c2, edge: e2 } if *c2 == comp && (e2.m - edge.m).length() < 1e-6)) {
                    e.weld.refs.remove(i);
                } else {
                    e.weld.refs.push(wr);
                }
                e.pending = None;
                self.selection.clear();
            }
            Pick::Face(f) => {
                let Some(face) = t.faces.get(f) else { return };
                if !face.planar {
                    self.say("Schweißen: nur ebene Flächen können eine Naht begrenzen.", MsgKind::Warning);
                    return;
                }
                let Some(&comp) = v.display.tag_owner.get(&t.face_tag(f)) else { return };
                let Some(x) = v.shown.get(&comp).map(|pl| pl.inverse()) else { return };
                let fr = t.face_ref(f);
                let local = FaceRef { point: x.point(fr.point), normal: x.vector(fr.normal) };
                match e.pending.take() {
                    Some((a, fa)) if a != comp => {
                        e.weld.refs.push(WeldRef::Faces { a, fa, b: comp, fb: local });
                        self.selection.clear();
                    }
                    _ => {
                        e.pending = Some((comp, local));
                        self.selection = vec![p];
                    }
                }
            }
            _ => {}
        }
    }

    fn weld_ctx_table(&self, w: &Weld) -> Option<wd::WeldTable> {
        let a = self.asm.as_ref()?;
        let set = WeldSet { welds: vec![w.clone()], ..a.data.welds.clone() };
        Some(wd::table(&set, &wd::Ctx::of(&a.data, &a.res)))
    }

    fn weld_finish(&mut self, ok: bool) {
        let Some(mut e) = self.weld.edit.take() else { return };
        self.selection.clear();
        if !ok {
            self.say("Schweißnaht abgebrochen.", MsgKind::Info);
            return;
        }
        if e.weld.refs.is_empty() {
            self.say("Schweißnaht: keine Referenzen gewählt.", MsgKind::Warning);
            self.weld.edit = Some(e);
            return;
        }
        e.weld.intermittent = (e.intermittent && e.weld.ty != WeldType::Spot && e.weld.ty != WeldType::Plug).then_some((e.seg, e.pitch.max(e.seg + 0.1)));
        let w = e.weld;
        let id = w.id;
        let label = format!("{} ({}) {}.", w.name, w.ty.name(), if e.is_new { "erzeugt" } else { "geändert" });
        self.asm_commit(&label, |d| match d.welds.welds.iter_mut().find(|x| x.id == id) {
            Some(x) => *x = w,
            None => d.welds.welds.push(w),
        });
        self.weld.sel = Some(id);
    }

    pub fn weld_windows(&mut self, ctx: &egui::Context) {
        if self.weld.active && !self.in_asm() {
            self.weld_app_close();
        }
        if self.weld.edit.is_some() {
            self.weld_dashboard(ctx);
        }
        if self.weld.table_open {
            self.weld_table_window(ctx);
        }
        if self.weld.setup_open {
            self.weld_setup_window(ctx);
        }
    }

    fn weld_dashboard(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.weld.edit.take() else { return };
        let table = self.weld_ctx_table(&{
            let mut w = e.weld.clone();
            w.intermittent = (e.intermittent && !matches!(w.ty, WeldType::Spot | WeldType::Plug)).then_some((e.seg, e.pitch.max(e.seg + 0.1)));
            w
        });
        let ref_names: Vec<String> = e
            .weld
            .refs
            .iter()
            .map(|r| {
                let part = |c: u64| self.component(c).map(|c| c.part.clone()).unwrap_or_default();
                match r {
                    WeldRef::Edge { comp, .. } => format!("Kante · {}", part(*comp)),
                    WeldRef::Faces { a, b, .. } => format!("Flächen · {} / {}", part(*a), part(*b)),
                }
            })
            .collect();
        let pending = e.pending.map(|(c, _)| self.component(c).map(|c| c.part.clone()).unwrap_or_default());
        let mut finish = None;
        let title = e.weld.ty.name();
        cwin(ctx, "weld_dash", title, false, pos2(380.0, 150.0), 380.0, |ui| {
            pad(ui, 10.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                lbl_bold(ui, "Referenzen");
                let mut remove = None;
                egui::Frame::NONE.fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, Color32::from_gray(190))).inner_margin(4.0).show(ui, |ui| {
                    ui.set_min_width(340.0);
                    if ref_names.is_empty() && pending.is_none() {
                        lbl_dim(ui, "Kante oder zwei Flächen im Modell wählen");
                    }
                    for (i, n) in ref_names.iter().enumerate() {
                        ui.horizontal(|ui| {
                            lbl(ui, n);
                            if ui.small_button("✕").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(p) = &pending {
                        lbl_dim(ui, &format!("Fläche · {} – zweite Fläche wählen", p));
                    }
                });
                if let Some(i) = remove {
                    e.weld.refs.remove(i);
                }
                hline(ui);
                egui::Grid::new("weld_params").num_columns(2).spacing(vec2(10.0, 5.0)).show(ui, |ui| {
                    let w = &mut e.weld;
                    lbl(ui, "Name");
                    ui.add(egui::TextEdit::singleline(&mut w.name).desired_width(160.0));
                    ui.end_row();
                    match w.ty {
                        WeldType::Fillet => {
                            lbl(ui, "Nahtmaß");
                            ui.horizontal(|ui| {
                                let mut k = w.leg as usize;
                                if combo(ui, "weld_leg", 120.0, &mut k, &["a-Maß", "Schenkellänge z"], true, None) {
                                    w.leg = k == 1;
                                }
                                ui.add(egui::DragValue::new(&mut w.size).speed(0.1).range(0.5..=50.0).suffix(" mm"));
                            });
                            ui.end_row();
                        }
                        WeldType::Groove => {
                            lbl(ui, "Fugenform");
                            let mut k = Groove::ALL.iter().position(|g| *g == w.groove).unwrap_or(1);
                            let names: Vec<&str> = Groove::ALL.iter().map(|g| g.name()).collect();
                            if combo(ui, "weld_groove", 120.0, &mut k, &names, true, None) {
                                w.groove = Groove::ALL[k];
                                w.angle = w.groove.default_angle();
                                if w.groove == Groove::I && w.gap == 0.0 {
                                    w.gap = 2.0;
                                }
                            }
                            ui.end_row();
                            if w.groove != Groove::I {
                                lbl(ui, if w.groove == Groove::HV { "Flankenwinkel β" } else { "Öffnungswinkel α" });
                                ui.add(egui::DragValue::new(&mut w.angle).speed(0.5).range(10.0..=120.0).suffix(" °"));
                                ui.end_row();
                            }
                            lbl(ui, "Stegabstand b");
                            ui.add(egui::DragValue::new(&mut w.gap).speed(0.1).range(0.0..=10.0).suffix(" mm"));
                            ui.end_row();
                            if w.groove == Groove::Y {
                                lbl(ui, "Steghöhe c");
                                ui.add(egui::DragValue::new(&mut w.root).speed(0.1).range(0.0..=20.0).suffix(" mm"));
                                ui.end_row();
                            }
                            lbl(ui, "Nahtdicke s");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut w.size).speed(0.1).range(0.0..=100.0).suffix(" mm"));
                                lbl_dim(ui, "0 = Blechdicke");
                            });
                            ui.end_row();
                        }
                        WeldType::Spot | WeldType::Plug => {
                            lbl(ui, if w.ty == WeldType::Spot { "Punktdurchmesser d" } else { "Lochdurchmesser d" });
                            ui.add(egui::DragValue::new(&mut w.size).speed(0.1).range(1.0..=60.0).suffix(" mm"));
                            ui.end_row();
                            lbl(ui, "Teilung");
                            ui.add(egui::DragValue::new(&mut w.pitch).speed(0.5).range(2.0..=1000.0).suffix(" mm"));
                            ui.end_row();
                        }
                    }
                    if matches!(w.ty, WeldType::Fillet | WeldType::Groove) {
                        lbl(ui, "Nahtlänge");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut w.length).speed(1.0).range(0.0..=100000.0).suffix(" mm"));
                            lbl_dim(ui, "0 = ganze Kante");
                        });
                        ui.end_row();
                        lbl(ui, "Unterbrochen");
                        ui.horizontal(|ui| {
                            chk(ui, &mut e.intermittent, "", true);
                            ui.add_enabled(e.intermittent, egui::DragValue::new(&mut e.seg).speed(0.5).range(1.0..=10000.0).prefix("l = ").suffix(" mm"));
                            ui.add_enabled(e.intermittent, egui::DragValue::new(&mut e.pitch).speed(0.5).range(2.0..=10000.0).prefix("Teilung ").suffix(" mm"));
                        });
                        ui.end_row();
                    }
                    let w = &mut e.weld;
                    lbl(ui, "Prozess (ISO 4063)");
                    let mut k = wd::PROCESSES.iter().position(|p| p.0 == w.process).unwrap_or(0);
                    let names: Vec<String> = wd::PROCESSES.iter().map(|p| format!("{} {}", p.0, p.1)).collect();
                    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                    if combo(ui, "weld_proc", 220.0, &mut k, &refs, true, None) {
                        w.process = wd::PROCESSES[k].0;
                    }
                    ui.end_row();
                });
                ui.horizontal_wrapped(|ui| {
                    let w = &mut e.weld;
                    chk(ui, &mut w.all_around, "Ringsum", true);
                    chk(ui, &mut w.field, "Baustellennaht", true);
                    if w.ty == WeldType::Fillet {
                        chk(ui, &mut w.both_sides, "Beidseitig", true);
                    }
                    if matches!(w.ty, WeldType::Groove | WeldType::Plug) {
                        chk(ui, &mut w.prepare, "Kantenvorbereitung", true);
                    }
                });
                hline(ui);
                match table.as_ref().and_then(|t| t.rows.first()) {
                    Some(r) if r.error.is_none() && !e.weld.refs.is_empty() => {
                        ui.horizontal(|ui| {
                            lbl_dim(ui, "Symbol");
                            ui.label(RichText::new(&r.symbol).size(15.0).color(Color32::from_rgb(20, 60, 140)));
                        });
                        let txt = if matches!(e.weld.ty, WeldType::Spot | WeldType::Plug) {
                            format!("{} Stück · Zusatzwerkstoff {:.3} kg", r.count, r.mass)
                        } else {
                            format!("Nahtlänge {:.0} mm in {} Abschnitt(en) · Volumen {:.0} mm³ · Zusatzwerkstoff {:.3} kg", r.length, r.count, r.volume, r.mass)
                        };
                        lbl_dim(ui, &txt);
                    }
                    Some(r) if !e.weld.refs.is_empty() => {
                        ui.label(RichText::new(format!("⚠ {}", r.error.clone().unwrap_or_default())).color(Color32::from_rgb(170, 70, 0)));
                    }
                    _ => {}
                }
                ui.horizontal(|ui| {
                    ui.add_space(ui.available_width() - 190.0);
                    if btn(ui, "OK", 90.0, 1) {
                        finish = Some(true);
                    }
                    if btn(ui, "Abbrechen", 90.0, 0) {
                        finish = Some(false);
                    }
                });
            });
        });
        self.weld.edit = Some(e);
        if let Some(ok) = finish {
            self.weld_finish(ok);
        }
    }

    // ------------------------------------------------------------ table and setup

    pub fn weld_table_now(&self) -> Option<wd::WeldTable> {
        let a = self.asm.as_ref()?;
        Some(wd::table(&a.data.welds, &wd::Ctx::of(&a.data, &a.res)))
    }

    fn weld_export_csv(&mut self) {
        let (Some(t), Some(a)) = (self.weld_table_now(), self.asm.as_ref()) else { return };
        let csv = wd::table_csv(&a.data.name, &a.data.welds, &t);
        let name = format!("{}_schweissnaehte.csv", a.data.name.to_lowercase());
        let dir = self.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| self.browser_dir.clone());
        let p = dir.join(name);
        match std::fs::write(&p, csv) {
            Ok(()) => self.say(format!("Schweißnahttabelle nach {} exportiert.", p.display()), MsgKind::Success),
            Err(e) => self.say(format!("Export fehlgeschlagen: {}", e), MsgKind::Error),
        }
    }

    fn weld_table_window(&mut self, ctx: &egui::Context) {
        let Some(t) = self.weld_table_now() else { return };
        let filler = self.welds().map(|s| wd::FILLERS[s.filler.min(wd::FILLERS.len() - 1)].0).unwrap_or("");
        let supp: Vec<(u64, bool)> = self.welds().map(|s| s.welds.iter().map(|w| (w.id, w.suppressed)).collect()).unwrap_or_default();
        let mut act: Option<(u64, u8)> = None;
        let mut sel = self.weld.sel;
        let open = cwin(ctx, "weld_table", "Schweißnahttabelle", true, pos2(300.0, 420.0), 860.0, |ui| {
            pad(ui, 10.0, |ui| {
                lbl_dim(ui, &format!("Zusatzwerkstoff: {}", filler));
                egui::Grid::new("weld_tab").striped(true).num_columns(9).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                    for h in ["Nr.", "Naht", "Art", "Symbol (ISO 2553)", "Prozess", "Länge", "Anzahl", "Zusatzwerkstoff", ""] {
                        ui.label(RichText::new(h).strong());
                    }
                    ui.end_row();
                    for (i, r) in t.rows.iter().enumerate() {
                        let is = sel == Some(r.id);
                        if ui.selectable_label(is, format!("{}", i + 1)).clicked() {
                            sel = Some(r.id);
                        }
                        if ui.selectable_label(is, &r.name).clicked() {
                            sel = Some(r.id);
                        }
                        ui.label(&r.kind);
                        match &r.error {
                            Some(e) => ui.label(RichText::new(format!("⚠ {}", e)).color(Color32::from_rgb(170, 70, 0))),
                            None => ui.label(RichText::new(&r.symbol).color(Color32::from_rgb(20, 60, 140))),
                        };
                        ui.label(format!("{}", r.process));
                        ui.label(if r.length > 0.0 { format!("{:.0} mm", r.length) } else { "–".into() });
                        ui.label(format!("{}", r.count));
                        ui.label(format!("{:.3} kg", r.mass));
                        ui.horizontal(|ui| {
                            if ui.small_button("Bearbeiten").clicked() {
                                act = Some((r.id, 0));
                            }
                            if ui.small_button("Löschen").clicked() {
                                act = Some((r.id, 1));
                            }
                        });
                        ui.end_row();
                    }
                    ui.label("");
                    ui.label(RichText::new("Summe").strong());
                    ui.label("");
                    ui.label("");
                    ui.label("");
                    ui.label(RichText::new(format!("{:.0} mm", t.length)).strong());
                    ui.label(RichText::new(format!("{}", t.count)).strong());
                    ui.label(RichText::new(format!("{:.3} kg", t.mass)).strong());
                    ui.end_row();
                });
                let hidden = supp.iter().filter(|s| s.1).count();
                if hidden > 0 {
                    lbl_dim(ui, &format!("{} unterdrückte Naht/Nähte nicht aufgeführt.", hidden));
                }
                if t.rows.is_empty() {
                    lbl_dim(ui, "Noch keine Schweißnähte. Im Register Schweißen eine Nahtart wählen.");
                }
            });
        });
        self.weld.sel = sel;
        if !open {
            self.weld.table_open = false;
        }
        match act {
            Some((id, 0)) => self.weld_redefine(id),
            Some((id, _)) => {
                let name = self.welds().and_then(|s| s.welds.iter().find(|w| w.id == id)).map(|w| w.name.clone()).unwrap_or_default();
                self.asm_commit(&format!("{} gelöscht.", name), |d| d.welds.welds.retain(|w| w.id != id));
                if self.weld.sel == Some(id) {
                    self.weld.sel = None;
                }
            }
            None => {}
        }
    }

    fn weld_setup_window(&mut self, ctx: &egui::Context) {
        let Some(a) = &mut self.asm else { return };
        let mut f = a.data.welds.filler;
        let mut changed = false;
        let open = cwin(ctx, "weld_setup", "Schweißparameter", true, pos2(330.0, 160.0), 380.0, |ui| {
            pad(ui, 10.0, |ui| {
                lbl(ui, "Zusatzwerkstoff");
                let names: Vec<&str> = wd::FILLERS.iter().map(|x| x.0).collect();
                changed = combo(ui, "weld_filler", 340.0, &mut f, &names, true, None);
                lbl_dim(ui, &format!("Dichte {:.2} g/cm³", wd::FILLERS[f].1 * 1e6));
                hline(ui);
                chk(ui, &mut a.data.welds.symbols, "Schweißsymbole im Grafikfenster", true);
                chk(ui, &mut a.data.welds.in_drawings, "Schweißsymbole und -tabelle in Zeichnungen", true);
            });
        });
        if changed {
            a.data.welds.filler = f;
            self.dirty = true;
        }
        if !open {
            self.weld.setup_open = false;
        }
    }

    // ------------------------------------------------------------ graphics

    /// Seam paths of the dashboard's seam (and the selected one) as coloured lines.
    pub fn weld_lines(&self, lines: &mut Vec<f32>) {
        let Some(a) = &self.asm else { return };
        if !self.weld.active || a.place.is_some() {
            return;
        }
        let ctx = wd::Ctx::of(&a.data, &a.res);
        let mut push = |p: V3, q: V3, c: [f32; 4]| {
            lines.extend_from_slice(&[p.x as f32, p.y as f32, p.z as f32, c[0], c[1], c[2], c[3], q.x as f32, q.y as f32, q.z as f32, c[0], c[1], c[2], c[3]]);
        };
        let mut show = |w: &Weld, c: [f32; 4]| {
            let Ok(g) = wd::geometry(w, &ctx) else { return };
            for s in &g.seams {
                let n = s.st.len();
                let segs = if s.closed { n } else { n.saturating_sub(1) };
                for i in 0..segs {
                    push(s.st[i].p, s.st[(i + 1) % n].p, c);
                }
            }
        };
        if let Some(e) = &self.weld.edit {
            let mut w = e.weld.clone();
            w.intermittent = (e.intermittent && !matches!(w.ty, WeldType::Spot | WeldType::Plug)).then_some((e.seg, e.pitch.max(e.seg + 0.1)));
            show(&w, [0.95, 0.35, 0.05, 1.0]);
        }
        if let Some(w) = self.weld.sel.and_then(|id| a.data.welds.welds.iter().find(|w| w.id == id)) {
            if self.weld.edit.is_none() {
                show(w, [0.1, 0.75, 0.2, 1.0]);
            }
        }
    }

    /// Translucent preview of the dashboard's seam.
    pub fn weld_glass(&self, glass: &mut Vec<f32>) {
        let (Some(a), Some(e)) = (&self.asm, &self.weld.edit) else { return };
        let ctx = wd::Ctx::of(&a.data, &a.res);
        let mut w = e.weld.clone();
        w.intermittent = (e.intermittent && !matches!(w.ty, WeldType::Spot | WeldType::Plug)).then_some((e.seg, e.pitch.max(e.seg + 0.1)));
        let Ok(g) = wd::geometry(&w, &ctx) else { return };
        let c = [1.0f32, 0.55, 0.1, 0.55];
        for b in &g.beads {
            for p in b {
                for k in 1..p.v.len() - 1 {
                    for q in [p.v[0].p, p.v[k].p, p.v[k + 1].p] {
                        glass.extend_from_slice(&[q.x as f32, q.y as f32, q.z as f32, c[0], c[1], c[2], c[3]]);
                    }
                }
            }
        }
    }

    /// ISO 2553 weld symbols at the seams (3D annotations).
    pub fn draw_weld_symbols(&self, painter: &egui::Painter, to_screen: &dyn Fn(V3) -> Option<Pos2>) {
        let Some(a) = &self.asm else { return };
        if !a.data.welds.symbols || a.place.is_some() || a.exploded || a.data.welds.is_empty() || self.sim_showing() {
            return;
        }
        let ctx = wd::Ctx::of(&a.data, &a.res);
        let h = 11.0f64;
        let mut used: Vec<Pos2> = vec![];
        for w in a.data.welds.welds.iter().filter(|w| !w.suppressed) {
            let Ok(g) = wd::geometry(w, &ctx) else { continue };
            let Some(s) = g.seams.first() else { continue };
            let edge: f64 = g.seams.iter().map(|s| s.length()).sum();
            let sym = IsoSymbol::of(w, edge, g.count);
            let m = s.mid();
            let t = {
                let l = s.length();
                safe_norm(s.at((l / 2.0 + 1.0).min(l)).p - s.at((l / 2.0 - 1.0).max(0.0)).p, V3::X)
            };
            // the arrow touches the bead on its outside
            let out = safe_norm(m.no - m.nc, V3::Y);
            let tip3 = match w.ty {
                WeldType::Fillet => m.p + out * (w.size * 0.5),
                _ => m.p,
            };
            let _ = t;
            let (Some(tip), Some(dirp)) = (to_screen(tip3), to_screen(tip3 + out * 10.0)) else { continue };
            let mut d = dirp - tip;
            if d.length() < 1e-3 {
                d = vec2(1.0, -1.0);
            }
            let d = d.normalized();
            let mut j = tip + d * 46.0 + vec2(0.0, -10.0 * d.y.signum());
            while used.iter().any(|u| (*u - j).length() < 30.0) {
                j.y -= 30.0;
            }
            used.push(j);
            let right = d.x >= 0.0;
            let sel = self.weld.sel == Some(w.id);
            let col = if sel { Color32::from_rgb(20, 150, 40) } else { Color32::from_rgb(40, 70, 160) };
            painter.line_segment([tip, j], Stroke::new(1.3_f32, col));
            let ad = (tip - j).normalized();
            let n = vec2(-ad.y, ad.x);
            painter.add(egui::Shape::convex_polygon(vec![tip, tip - ad * 9.0 + n * 3.2, tip - ad * 9.0 - n * 3.2], col, Stroke::NONE));
            paint_symbol(painter, &sym, j, h, right, col);
            let _ = &self.weld;
            if sel {
                painter.text(j + vec2(0.0, 16.0), egui::Align2::LEFT_TOP, &w.name, egui::FontId::proportional(11.0), col);
            }
        }
    }

    // ------------------------------------------------------------ drawings

    /// Weld symbols of a drawing view (sheet coordinates).
    pub fn weld_view_prims(&self, g: &super::drawing::ViewGeom, pos: V2, h: f64, out: &mut Vec<super::drawing::Prim>) {
        use super::drawing::{Dash, Prim};
        let Some(a) = &self.asm else { return };
        if !a.data.welds.in_drawings || a.data.welds.is_empty() {
            return;
        }
        let ctx = wd::Ctx::of(&a.data, &a.res);
        let c = [0, 0, 0];
        let mut used: Vec<V2> = vec![];
        for w in a.data.welds.welds.iter().filter(|w| !w.suppressed) {
            let Ok(geo) = wd::geometry(w, &ctx) else { continue };
            let Some(s) = geo.seams.first() else { continue };
            let edge: f64 = geo.seams.iter().map(|s| s.length()).sum();
            let sym = IsoSymbol::of(w, edge, geo.count);
            // seams seen end-on are labelled in another view
            let (p0, p1) = (g.world(pos, s.st[0].p), g.world(pos, s.st[s.st.len() - 1].p));
            if (p1 - p0).length() < 1.0 && !s.closed && !matches!(w.ty, WeldType::Spot | WeldType::Plug) {
                continue;
            }
            let m = s.mid();
            let out3 = safe_norm(m.no - m.nc, V3::Y);
            let tip3 = if w.ty == WeldType::Fillet { m.p + out3 * (w.size * 0.5) } else { m.p };
            let tip = g.world(pos, tip3);
            let mut d = g.world(pos, tip3 + out3 * 10.0) - tip;
            if d.length() < 1e-6 {
                // seen end-on: lead up and to the right
                d = V2::new(1.0, 1.0);
            }
            let d = d.normalize();
            let mut j = tip + d * (h * 4.0) + V2::new(0.0, h * d.y.signum());
            while used.iter().any(|u| (*u - j).length() < h * 2.5) {
                j.y += h * 2.5;
            }
            used.push(j);
            let right = d.x >= 0.0;
            out.push(Prim::Line { pts: vec![tip, j], w: 0.25, c, dash: Dash::Solid });
            let ad = safe_norm2(tip - j, V2::X);
            let n = V2::new(-ad.y, ad.x);
            out.push(Prim::Fill { pts: vec![tip, tip - ad * h * 0.9 + n * h * 0.25, tip - ad * h * 0.9 - n * h * 0.25], c });
            for p in sym.prims(h, right) {
                match p {
                    SymPrim::Line(pts, dash) => out.push(Prim::Line { pts: pts.iter().map(|q| j + *q).collect(), w: 0.25, c, dash: if dash { Dash::Hidden } else { Dash::Solid } }),
                    SymPrim::Circle(cc, r, fill) => out.push(Prim::Circle { c: j + cc, r, w: 0.25, col: c, dash: Dash::Solid, fill }),
                    SymPrim::Fill(pts) => out.push(Prim::Fill { pts: pts.iter().map(|q| j + *q).collect(), c }),
                    SymPrim::Text(at, text, ha) => out.push(Prim::Text { pos: j + at, text: drawing_text(&text), h: h * 0.7, angle: 0.0, halign: ha, valign: 0, c }),
                }
            }
        }
    }

    /// The weld table of a drawing sheet, in the bottom left corner.
    pub fn weld_sheet_table(&self, sheet: &crate::model::drawing::Sheet, h: f64, out: &mut Vec<super::drawing::Prim>) {
        use super::drawing::{Dash, Prim};
        let Some(a) = &self.asm else { return };
        if !a.data.welds.in_drawings || a.data.welds.is_empty() {
            return;
        }
        let Some(t) = self.weld_table_now() else { return };
        let c = [0, 0, 0];
        let cols: [(&str, f64); 6] = [("Nr.", 10.0), ("Naht", 26.0), ("Art", 40.0), ("Symbol", 44.0), ("Länge mm", 20.0), ("Zusatzw. kg", 22.0)];
        let w: f64 = cols.iter().map(|c| c.1).sum();
        let rh = h * 1.9;
        // bottom left corner of the frame, beside the title block
        let (fmin, _) = sheet.frame();
        let (lo, _) = sheet.title_block();
        let n = t.rows.len() + 2;
        let x0 = fmin.x + 4.0;
        let y0 = lo.y + rh * n as f64;
        for k in 0..=n {
            let y = y0 - rh * k as f64;
            out.push(Prim::Line { pts: vec![V2::new(x0, y), V2::new(x0 + w, y)], w: if k == 0 || k == 1 || k == n || k == n - 1 { 0.5 } else { 0.25 }, c, dash: Dash::Solid });
        }
        let mut x = x0;
        for (ci, (title, cw)) in cols.iter().enumerate() {
            out.push(Prim::Line { pts: vec![V2::new(x, y0), V2::new(x, y0 - rh * n as f64)], w: if ci == 0 { 0.5 } else { 0.25 }, c, dash: Dash::Solid });
            out.push(Prim::Text { pos: V2::new(x + cw / 2.0, y0 - rh * 0.5), text: (*title).into(), h: h * 0.75, angle: 0.0, halign: 0, valign: 0, c });
            let cell = |r: &wd::WeldRow, i: usize| match ci {
                0 => (i + 1).to_string(),
                1 => r.name.clone(),
                2 => r.kind.replace("Stumpfnaht ", ""),
                3 => drawing_text(&r.symbol),
                4 => {
                    if r.length > 0.0 {
                        format!("{:.0}", r.length)
                    } else {
                        format!("{} St.", r.count)
                    }
                }
                _ => format!("{:.3}", r.mass),
            };
            for (i, r) in t.rows.iter().enumerate() {
                out.push(Prim::Text { pos: V2::new(x + 1.5, y0 - rh * (i as f64 + 1.5)), text: cell(r, i), h: h * 0.75, angle: 0.0, halign: -1, valign: 0, c });
            }
            let total = match ci {
                1 => "Summe".to_string(),
                4 => format!("{:.0}", t.length),
                5 => format!("{:.3}", t.mass),
                _ => String::new(),
            };
            out.push(Prim::Text { pos: V2::new(x + 1.5, y0 - rh * (n as f64 - 0.5)), text: total, h: h * 0.75, angle: 0.0, halign: -1, valign: 0, c });
            x += cw;
        }
        out.push(Prim::Line { pts: vec![V2::new(x0 + w, y0), V2::new(x0 + w, y0 - rh * n as f64)], w: 0.5, c, dash: Dash::Solid });
        out.push(Prim::Text { pos: V2::new(x0, y0 + rh * 0.6), text: "SCHWEISSNAHTTABELLE".into(), h: h * 0.8, angle: 0.0, halign: -1, valign: 0, c });
    }

    // ------------------------------------------------------------ demo

    /// FREO_DEMO=weld[:table|:dash|:drawing|:groove]: a welded frame with every seam type.
    pub fn weld_demo(&mut self, which: &str) {
        let data = demo_assembly();
        self.data = data.skeleton.clone();
        self.asm = Some(super::assembly::AsmSession::new(data));
        self.asm_regenerate(false);
        self.weld.active = true;
        self.tab = Tab::Weld;
        self.fit_pending = true;
        self.weld.sel = Some(2);
        self.show_planes = false;
        match which {
            "table" => self.weld.table_open = true,
            "dash" => {
                self.weld_redefine(3);
            }
            "fillet" => {
                self.weld_start(WeldType::Fillet);
                if let Some(e) = &mut self.weld.edit {
                    let a = self.asm.as_ref().unwrap();
                    e.weld.refs = a.data.welds.welds[0].refs.clone();
                    e.weld.size = 5.0;
                    e.intermittent = true;
                    e.seg = 40.0;
                    e.pitch = 70.0;
                }
            }
            "drawing" => {
                let nd = super::drawui::NewDrawing {
                    name: "RAHMEN".into(),
                    size: crate::model::drawing::SheetSize::A3,
                    orient: crate::model::drawing::Orientation::Landscape,
                    template: true,
                    projection: crate::model::drawing::Projection::First,
                };
                self.new_drawing(&nd);
                if let Some(d) = &mut self.drw {
                    d.data.drawn_by = "SCHWEISSEN".into();
                    d.sel.clear();
                }
            }
            _ => {}
        }
    }
}

/// Texts for drawings: the stroke font knows no symbol characters.
fn drawing_text(s: &str) -> String {
    s.replace('×', "x").replace("◯ ", "").replace("⚑ ", "").replace('◺', "").replace('‖', "").replace('⊬', "").replace('○', "").replace('⊓', "").replace("  ", " ")
}

/// Paints a weld symbol with its junction at `j` (screen, y down).
pub fn paint_symbol(painter: &egui::Painter, sym: &IsoSymbol, j: Pos2, h: f64, right: bool, col: Color32) {
    let to = |p: V2| pos2(j.x + p.x as f32, j.y - p.y as f32);
    let st = Stroke::new(1.3_f32, col);
    for p in sym.prims(h, right) {
        match p {
            SymPrim::Line(pts, dash) => {
                let pts: Vec<Pos2> = pts.iter().map(|q| to(*q)).collect();
                if dash {
                    for w in pts.windows(2) {
                        painter.extend(egui::Shape::dashed_line(&[w[0], w[1]], Stroke::new(1.0_f32, col), 5.0, 3.0));
                    }
                } else {
                    painter.add(egui::Shape::line(pts, st));
                }
            }
            SymPrim::Circle(c, r, fill) => {
                if fill {
                    painter.circle_filled(to(c), r as f32, col);
                } else {
                    painter.circle_stroke(to(c), r as f32, st);
                }
            }
            SymPrim::Fill(pts) => {
                painter.add(egui::Shape::convex_polygon(pts.iter().map(|q| to(*q)).collect(), col, Stroke::NONE));
            }
            SymPrim::Text(at, text, ha) => {
                let al = match ha {
                    -1 => egui::Align2::LEFT_CENTER,
                    1 => egui::Align2::RIGHT_CENTER,
                    _ => egui::Align2::CENTER_CENTER,
                };
                // the label sits on a white patch so it stays readable over the model
                let font = egui::FontId::proportional(h as f32 * 1.05);
                let galley = painter.layout_no_wrap(text.clone(), font.clone(), col);
                let r = al.anchor_size(to(at), galley.size()).expand(1.5);
                painter.rect_filled(r, 2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 200));
                painter.text(to(at), al, text, font, col);
            }
        }
    }
}

/// The demo frame: a base plate with an upright fillet welded on (one side continuous, the
/// other intermittent in the field), a post welded all around, two plates butt welded with a
/// prepared V groove, a strap spot welded onto them and a cover plug welded to the base.
pub fn demo_assembly() -> crate::model::assembly::AssemblyData {
    use crate::model::assembly::*;
    use crate::model::regen;
    let block = |name: &str, x: f64, y: f64, z: f64, col: [f32; 3]| {
        let mut m = ModelData::new_part(name);
        let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
        e.plane = Some(PlaneRef::Datum(TOP_ID));
        e.sketch = Sketch::rect(x, z, 0.0, 0.0);
        e.depth = Dim::v(y);
        m.features.push(Feature { id: 10, name: "Profil 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(e) });
        m.next_id = 20;
        m.appearance.color = col;
        m
    };
    let parts = [
        block("GRUNDPLATTE", 300.0, 12.0, 200.0, [0.62, 0.66, 0.72]),
        block("STEG", 200.0, 120.0, 10.0, [0.55, 0.69, 0.88]),
        block("PFOSTEN", 20.0, 60.0, 20.0, [0.92, 0.70, 0.36]),
        block("BLECH", 150.0, 10.0, 120.0, [0.48, 0.74, 0.55]),
        block("LASCHE", 60.0, 3.0, 100.0, [0.78, 0.56, 0.78]),
        block("DECKEL", 80.0, 4.0, 60.0, [0.85, 0.80, 0.45]),
    ];
    let mut asm = AssemblyData::new("RAHMEN");
    for p in &parts {
        asm.add_part(p.clone(), None);
    }
    let place = |id: u64, part: &str, pos: V3| {
        let mut c = Component::new(id, part, Placement::translation(pos));
        c.constraints.push(AsmConstraint::new(AsmCType::Fix));
        c
    };
    asm.components.push(place(100, "GRUNDPLATTE", V3::ZERO));
    asm.components.push(place(101, "STEG", V3::new(-30.0, 12.0, -50.0)));
    asm.components.push(place(102, "PFOSTEN", V3::new(-100.0, 12.0, 40.0)));
    asm.components.push(place(103, "BLECH", V3::new(225.0, 2.0, 0.0)));
    asm.components.push(place(104, "BLECH", V3::new(375.0, 2.0, 0.0)));
    asm.components.push(place(105, "LASCHE", V3::new(425.0, 12.0, 0.0)));
    asm.components.push(place(106, "DECKEL", V3::new(70.0, 12.0, 40.0)));
    asm.next_id = 107;
    let r: Vec<regen::RegenResult> = parts.iter().map(regen::run).collect();
    // edge of a part (local) between faces with normals n1 and n2, nearest `near`
    let edge = |pi: usize, n1: V3, n2: V3, near: V3| -> EdgeRef {
        let t = &r[pi].topo;
        let i = (0..t.chains.len())
            .filter(|&i| {
                let k = t.chains[i].points.len() / 2;
                let (a, b) = (t.chains[i].n_a[k], t.chains[i].n_b[k]);
                (a.dot(n1) > 0.99 && b.dot(n2) > 0.99) || (a.dot(n2) > 0.99 && b.dot(n1) > 0.99)
            })
            .min_by(|&a, &b| t.chains[a].distance_to(near).partial_cmp(&t.chains[b].distance_to(near)).unwrap())
            .unwrap();
        t.edge_ref(i)
    };
    let face = |pi: usize, n: V3| -> FaceRef {
        let t = &r[pi].topo;
        t.face_ref((0..t.faces.len()).find(|&f| t.faces[f].planar && t.faces[f].normal.dot(n) > 0.999).unwrap())
    };
    let mut w1 = Weld::new(1, WeldType::Fillet);
    w1.size = 5.0;
    w1.refs.push(WeldRef::Edge { comp: 101, edge: edge(1, -V3::Y, V3::Z, V3::new(0.0, 0.0, 5.0)) });
    let mut w2 = Weld::new(2, WeldType::Fillet);
    w2.size = 4.0;
    w2.all_around = true;
    w2.refs.push(WeldRef::Edge { comp: 102, edge: edge(2, -V3::Y, V3::X, V3::new(10.0, 0.0, 0.0)) });
    let mut w3 = Weld::new(3, WeldType::Groove);
    w3.groove = Groove::V;
    w3.angle = 60.0;
    w3.gap = 2.0;
    w3.refs.push(WeldRef::Edge { comp: 103, edge: edge(3, V3::Y, V3::X, V3::new(75.0, 10.0, 0.0)) });
    let mut w4 = Weld::new(4, WeldType::Spot);
    w4.size = 6.0;
    w4.pitch = 30.0;
    w4.refs.push(WeldRef::Faces { a: 105, fa: face(4, -V3::Y), b: 104, fb: face(3, V3::Y) });
    let mut w5 = Weld::new(5, WeldType::Plug);
    w5.size = 10.0;
    w5.pitch = 40.0;
    w5.refs.push(WeldRef::Faces { a: 106, fa: face(5, -V3::Y), b: 100, fb: face(0, V3::Y) });
    let mut w6 = Weld::new(6, WeldType::Fillet);
    w6.size = 4.0;
    w6.intermittent = Some((40.0, 80.0));
    w6.field = true;
    w6.refs.push(WeldRef::Faces { a: 101, fa: face(1, -V3::Z), b: 100, fb: face(0, V3::Y) });
    asm.welds.welds = vec![w1, w2, w3, w4, w5, w6];
    asm
}

fn clone_facts(f: &super::tipps_rules::WeldFacts) -> super::tipps_rules::WeldFacts {
    super::tipps_rules::WeldFacts { name: f.name.clone(), ty: f.ty, size: f.size, t_min: f.t_min, t_max: f.t_max, segment: f.segment, field: f.field, error: f.error.clone() }
}
