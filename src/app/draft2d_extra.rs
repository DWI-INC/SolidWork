//! 2D-Konstruktion, second part: sheets (Blätter) with frame and title block, the parametric
//! ribbon (geometric and dimensional constraints, parameters), the symbol library, and taking a
//! 2D drawing over into 3D (as a sketch of a new part, or as a part built from its views).

use super::*;
use crate::app::dlgkit::{self, btn, chk, combo, lbl, lbl_bold, lbl_dim};
use crate::app::icons::Icon;
use crate::app::ribbon::{group, group_drop, group_menu, large, menu_item, small, stack};
use crate::draft::{self, sheet, symbols};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke};
use serde_json::json;

/// Geometric constraints: (engine command, German label, glyph).
pub const GEOM: &[(&str, &str, &str)] = &[
    ("gchorizontal", "Horizontal", "H"),
    ("gcvertical", "Vertikal", "V"),
    ("gcparallel", "Parallel", "∥"),
    ("gcperpendicular", "Senkrecht", "⊥"),
    ("gctangent", "Tangential", "T"),
    ("gccoincident", "Koinzident", "•"),
    ("gcconcentric", "Konzentrisch", "◎"),
    ("gcequal", "Gleich", "="),
    ("gcfix", "Fixiert", "F"),
    ("gccollinear", "Kollinear", "K"),
    ("gcsymmetric", "Symmetrisch", "S"),
    ("gcsmooth", "Glatt (G2)", "G2"),
];

/// Dimensional constraints: (engine command, German label).
pub const DIMC: &[(&str, &str)] = &[
    ("dclinear", "Linear"),
    ("dcaligned", "Ausgerichtet"),
    ("dchorizontal", "Horizontal"),
    ("dcvertical", "Vertikal"),
    ("dcangular", "Winkel"),
    ("dcradius", "Radius"),
    ("dcdiameter", "Durchmesser"),
];

/// The glyph of a constraint kind as the engine names it ("Horizontal", "Parallel", …).
pub fn glyph_text(kind: &str) -> &'static str {
    let k = kind.to_ascii_lowercase();
    GEOM.iter().find(|(id, _, _)| id.trim_start_matches("gc") == k).map_or("?", |g| g.2)
}

/// German name of a constraint kind.
pub fn kind_label(kind: &str) -> &'static str {
    let k = kind.to_ascii_lowercase();
    GEOM.iter()
        .find(|(id, _, _)| id.trim_start_matches("gc") == k)
        .map(|g| g.1)
        .or_else(|| DIMC.iter().find(|(id, _)| id.trim_start_matches("dc") == k).map(|d| d.1))
        .unwrap_or("Bedingung")
}

/// The status line of the degrees of freedom ("Freiheitsgrade: 3 – unterbestimmt").
fn dof_line(n: &str, status: &str) -> String {
    if status == "unconstrained" {
        "Freiheitsgrade: noch keine Bedingungen".into()
    } else {
        format!("Freiheitsgrade: {n} – {}", dof_text(status))
    }
}

fn dof_text(status: &str) -> &'static str {
    match status {
        "unconstrained" => "keine Bedingungen",
        "under" => "unterbestimmt",
        "fully" => "vollständig bestimmt",
        "over" => "überbestimmt",
        _ => "unbekannt",
    }
}

impl App {
    // ------------------------------------------------------------------ sheet tabs

    /// The tab row under the drawing area: Modell, the sheets, and + for a new sheet.
    pub(super) fn d2_sheet_tabs(&mut self, ui: &mut egui::Ui, r: Rect) {
        let p = ui.painter();
        p.rect_filled(r, 0.0, PANEL_BG);
        p.line_segment([r.left_top(), r.right_top()], Stroke::new(1.0_f32, BORDER));
        let current = self.d2.s.layout_space();
        let mut names = vec![("Modell".to_string(), "Model".to_string())];
        names.extend(sheet::sheets(&self.d2.s).into_iter().map(|n| (n.clone(), n)));
        let mut x = r.left() + 6.0;
        let font = FontId::proportional(13.0);
        let mut goto = None;
        let mut menu: Option<(String, egui::Response)> = None;
        for (label, key) in &names {
            let on = match &current {
                Space::Model => key == "Model",
                Space::Paper(n) => n == key,
            };
            let w = ui.fonts(|f| f.layout_no_wrap(label.clone(), font.clone(), TEXT).size().x) + 22.0;
            let tr = Rect::from_min_size(pos2(x, r.top() + 1.0), vec2(w, r.height() - 3.0));
            let resp = ui.interact(tr, ui.id().with(("d2_tab", key)), Sense::click());
            let fill = if on { Color32::WHITE } else if resp.hovered() { HOVER_BG } else { PANEL_BG };
            ui.painter().rect_filled(tr, 2.0, fill);
            if on {
                ui.painter().rect_stroke(tr, 2.0, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
                ui.painter().line_segment([tr.left_bottom(), tr.right_bottom()], Stroke::new(2.0_f32, Color32::from_rgb(76, 160, 60)));
            }
            ui.painter().text(tr.center(), Align2::CENTER_CENTER, label, font.clone(), TEXT);
            let resp = resp.on_hover_text(if key == "Model" { "Die Konstruktion im Maßstab 1:1" } else { "Blatt: Rechtsklick für Schriftfeld, Umbenennen, Löschen" });
            if resp.clicked() && !on {
                goto = Some(key.clone());
            }
            if key != "Model" && resp.secondary_clicked() {
                menu = Some((key.clone(), resp));
            }
            x += w + 2.0;
        }
        let tr = Rect::from_min_size(pos2(x + 2.0, r.top() + 1.0), vec2(26.0, r.height() - 3.0));
        let resp = ui.interact(tr, ui.id().with("d2_tab_new"), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(tr, 2.0, HOVER_BG);
        }
        ui.painter().text(tr.center(), Align2::CENTER_CENTER, "+", FontId::proportional(16.0), TEXT);
        if resp.on_hover_text("Neues Blatt mit Rahmen und Schriftfeld").clicked() {
            self.d2_new_sheet_dialog();
        }
        if let Some((name, resp)) = menu {
            ui.memory_mut(|m| m.open_popup(egui::Id::new("d2_tab_menu")));
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("d2_tab_menu_for"), (name, resp.rect)));
        }
        let open: Option<(String, Rect)> = ui.ctx().data(|d| d.get_temp(egui::Id::new("d2_tab_menu_for")));
        if let Some((name, rect)) = open {
            let id = egui::Id::new("d2_tab_menu");
            if ui.memory(|m| m.is_popup_open(id)) {
                let resp = ui.interact(rect, ui.id().with("d2_tab_menu_anchor"), Sense::hover());
                egui::popup_above_or_below_widget(ui, id, &resp, egui::AboveOrBelow::Above, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                    ui.set_min_width(170.0);
                    if menu_item(ui, Icon::TitleBlock, "Schriftfeld …", true) {
                        self.d2_title_dialog(&name);
                    }
                    if menu_item(ui, Icon::Delete, "Blatt löschen", true) {
                        if self.d2.s.layout_space() == Space::Paper(name.clone()) {
                            self.d2.show_space("Model");
                        }
                        self.d2.run("layout.delete", json!({ "name": name }));
                    }
                });
            }
        }
        if let Some(k) = goto {
            self.d2.show_space(&k);
        }
        // on a sheet: what double click does
        if matches!(current, Space::Paper(_)) {
            let hint = if self.d2.s.space() == Space::Model { "Im Ansichtsfenster – Doppelklick außerhalb: zurück aufs Blatt" } else { "Doppelklick in ein Ansichtsfenster: dort die Konstruktion bearbeiten" };
            ui.painter().text(pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, hint, FontId::proportional(12.0), DIM_TEXT);
        }
    }

    pub fn d2_new_sheet_dialog(&mut self) {
        let today = chrono_like_today();
        self.d2.sheet_dlg = Some(SheetDlg {
            name: sheet::next_name(&self.d2.s),
            paper: 1,
            portrait: false,
            scale: 0,
            frame: true,
            fields: vec![
                ("BENENNUNG".into(), draft::title(&self.d2.s)),
                ("ZNR".into(), String::new()),
                ("WERKSTOFF".into(), String::new()),
                ("GEZ".into(), String::new()),
                ("DATUM".into(), today),
                ("GEPR".into(), String::new()),
            ],
        });
    }

    pub fn d2_title_dialog(&mut self, layout: &str) {
        match sheet::title_fields(&self.d2.s, layout) {
            Some((handle, fields)) => self.d2.title_dlg = Some(TitleDlg { handle, layout: layout.into(), rename: layout.into(), fields }),
            None => {
                self.d2.title_dlg = Some(TitleDlg { handle: String::new(), layout: layout.into(), rename: layout.into(), fields: Vec::new() });
            }
        }
    }

    /// Make the sheet the dialog describes.
    pub fn d2_make_sheet(&mut self, d: &SheetDlg) -> Result<f64, String> {
        let spec = sheet::SheetSpec {
            name: d.name.trim().to_string(),
            paper: draft::PAPERS[d.paper.min(draft::PAPERS.len() - 1)].1.into(),
            landscape: !d.portrait,
            scale: draft::SCALES[d.scale.min(draft::SCALES.len() - 1)].1,
            frame: d.frame,
            fields: d.fields.clone(),
        };
        if spec.name.is_empty() {
            return Err("Bitte einen Namen für das Blatt angeben.".into());
        }
        if sheet::sheets(&self.d2.s).iter().any(|n| n.eq_ignore_ascii_case(&spec.name)) {
            return Err(format!("Ein Blatt „{}“ gibt es schon.", spec.name));
        }
        if self.d2.s.running.is_some() {
            self.d2.s.cancel();
        }
        let r = sheet::new_sheet(&mut self.d2.s, &spec);
        self.d2.list = None;
        self.d2.fit = 2;
        r
    }

    // ------------------------------------------------------------------ dialogs

    pub(super) fn d2_extra_windows(&mut self, ctx: &egui::Context, at: egui::Pos2) {
        if let Some(mut d) = self.d2.sheet_dlg.clone() {
            let mut make = false;
            let keep = dlgkit::cwin(ctx, "d2_sheet_new", "Neues Blatt", false, at + vec2(120.0, 50.0), 400.0, |ui| {
                dlgkit::pad(ui, 10.0, |ui| {
                    egui::Grid::new("d2_sheet_g").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        lbl(ui, "Name");
                        ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(220.0));
                        ui.end_row();
                        let papers: Vec<&str> = draft::PAPERS.iter().map(|s| s.0).collect();
                        lbl(ui, "Format");
                        ui.horizontal(|ui| combo(ui, "d2_sh_paper", 220.0, &mut d.paper, &papers, true, None));
                        ui.end_row();
                        lbl(ui, "Ausrichtung");
                        let mut o = usize::from(d.portrait);
                        ui.horizontal(|ui| combo(ui, "d2_sh_or", 220.0, &mut o, &["Querformat", "Hochformat"], true, None));
                        d.portrait = o == 1;
                        ui.end_row();
                        let sc: Vec<&str> = draft::SCALES.iter().map(|s| s.0).collect();
                        lbl(ui, "Maßstab");
                        ui.horizontal(|ui| combo(ui, "d2_sh_sc", 220.0, &mut d.scale, &sc, true, None));
                        ui.end_row();
                        lbl(ui, "");
                        chk(ui, &mut d.frame, "Rahmen und Schriftfeld (ISO 5457)", true);
                        ui.end_row();
                    });
                    if d.frame {
                        ui.add_space(6.0);
                        lbl_bold(ui, "Schriftfeld");
                        egui::Grid::new("d2_sheet_f").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                            for (tag, v) in d.fields.iter_mut() {
                                let label = sheet::FIELDS.iter().find(|f| f.0 == tag).map_or(tag.as_str(), |f| f.1);
                                lbl(ui, label);
                                ui.add(egui::TextEdit::singleline(v).desired_width(220.0));
                                ui.end_row();
                            }
                        });
                        lbl_dim(ui, "Maßstab, Format und Blatt füllt SolidWork aus.");
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if btn(ui, "Blatt anlegen", 130.0, 1) {
                            make = true;
                        }
                    });
                });
            });
            self.d2.sheet_dlg = keep.then_some(d.clone());
            if make {
                match self.d2_make_sheet(&d) {
                    Ok(scale) => {
                        self.d2.sheet_dlg = None;
                        self.d2.s.echo(format!("Blatt „{}“ angelegt, Ansicht im Maßstab {}.", d.name.trim(), sheet::scale_label(scale)));
                    }
                    Err(e) => self.say(e, MsgKind::Error),
                }
            }
        }
        if let Some(mut d) = self.d2.title_dlg.clone() {
            let mut apply = false;
            let keep = dlgkit::cwin(ctx, "d2_title", &format!("Blatt „{}“", d.layout), false, at + vec2(140.0, 70.0), 380.0, |ui| {
                dlgkit::pad(ui, 10.0, |ui| {
                    egui::Grid::new("d2_title_g").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                        lbl(ui, "Name des Blatts");
                        ui.add(egui::TextEdit::singleline(&mut d.rename).desired_width(200.0));
                        ui.end_row();
                        for (tag, v) in d.fields.iter_mut() {
                            let label = sheet::FIELDS.iter().find(|f| f.0 == tag).map_or(tag.as_str(), |f| f.1);
                            lbl(ui, label);
                            ui.add(egui::TextEdit::singleline(v).desired_width(200.0));
                            ui.end_row();
                        }
                    });
                    if d.handle.is_empty() {
                        lbl_dim(ui, "Dieses Blatt hat kein Schriftfeld.");
                    }
                    ui.add_space(8.0);
                    if btn(ui, "Übernehmen", 120.0, 1) {
                        apply = true;
                    }
                });
            });
            self.d2.title_dlg = keep.then_some(d.clone());
            if apply {
                if !d.handle.is_empty() {
                    if let Err(e) = sheet::set_title_fields(&mut self.d2.s, &d.handle, &d.fields) {
                        self.say(e, MsgKind::Error);
                    }
                }
                let to = d.rename.trim();
                if !to.is_empty() && to != d.layout {
                    self.d2.run("layout.rename", json!({ "from": d.layout, "to": to }));
                }
                self.d2.list = None;
                self.d2.title_dlg = None;
            }
        }
        if self.d2.params_open {
            let rows = self.d2.s.doc().map(draft::constraints::parameter_table).unwrap_or_default();
            let dof = self.d2.s.doc().ok().and_then(|d| draft::constraints::dof(d, &[]).ok()).map(|r| (r.dof.map_or_else(|| "?".to_string(), |n| n.to_string()), format!("{:?}", r.status).to_lowercase()));
            let mut set: Option<(String, String)> = None;
            let mut add = false;
            let keep = dlgkit::cwin(ctx, "d2_params", "Parameter", false, at + vec2(160.0, 80.0), 440.0, |ui| {
                dlgkit::pad(ui, 10.0, |ui| {
                    if let Some((n, st)) = &dof {
                        lbl_dim(ui, &dof_line(n, st));
                        ui.add_space(4.0);
                    }
                    if rows.is_empty() {
                        lbl_dim(ui, "Noch keine Parameter. Bemaßungsbedingungen (Parametrisch ▸ Bemaßung)");
                        lbl_dim(ui, "legen Parameter an, z. B. d1 = 40; Ausdrücke wie d2 = d1/2 sind möglich.");
                    }
                    egui::Grid::new("d2_params_g").num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
                        if !rows.is_empty() {
                            for h in ["Name", "Ausdruck", "Wert", "Art"] {
                                lbl_bold(ui, h);
                            }
                            ui.end_row();
                        }
                        for r in &rows {
                            lbl(ui, &r.name);
                            let key = egui::Id::new(("d2_param_edit", r.name.clone()));
                            let mut text: String = ui.ctx().data(|d| d.get_temp(key)).unwrap_or_else(|| r.expr.clone());
                            let resp = ui.add(egui::TextEdit::singleline(&mut text).desired_width(150.0));
                            if resp.changed() {
                                ui.ctx().data_mut(|d| d.insert_temp(key, text.clone()));
                            }
                            if resp.lost_focus() {
                                ui.ctx().data_mut(|d| d.remove::<String>(key));
                                if text.trim() != r.expr {
                                    set = Some((r.name.clone(), text.trim().replace(',', ".")));
                                }
                            }
                            let v = r.value.map(|v| draft::de::num(v, 4)).unwrap_or_else(|| r.error.clone().unwrap_or_else(|| "–".into()));
                            lbl_dim(ui, &v);
                            lbl_dim(ui, if r.kind == "user" { "Benutzer" } else { "Bemaßung" });
                            ui.end_row();
                        }
                    });
                    ui.add_space(8.0);
                    if btn(ui, "Neuer Parameter", 140.0, 0) {
                        add = true;
                    }
                });
            });
            self.d2.params_open = keep;
            if let Some((name, expr)) = set {
                self.d2.run("parameters", json!({ "name": name, "expr": expr }));
                self.d2.list = None;
            }
            if add {
                let n = (1..).map(|i| format!("p{i}")).find(|n| !rows.iter().any(|r| &r.name == n)).unwrap_or_default();
                self.d2.run("parameters", json!({ "name": n, "expr": "10" }));
            }
        }
    }

    // ------------------------------------------------------------------ ribbon pages

    pub(super) fn d2_ribbon_param(&mut self, ui: &mut egui::Ui) {
        let (_, t) = group_drop(ui, "Geometrisch", |ui| {
            if large(ui, Icon::SkCheck, "Automatisch", true, self.d2.s.running.as_ref().is_some_and(|r| r.id == "autoconstrain"))
                .on_hover_text("Bedingungen für die gewählten Objekte automatisch setzen\n\nBefehl: AUTOBED oder AUTOCONSTRAIN")
                .clicked()
            {
                self.d2.start("autoconstrain");
            }
            for chunk in GEOM[..9].chunks(3) {
                stack(ui, |ui| {
                    for (id, label, _) in chunk {
                        let on = self.d2.s.running.as_ref().is_some_and(|r| r.id == *id);
                        if small(ui, geom_icon(id), label, true, on).on_hover_text(format!("Bedingung {label}: Objekte nacheinander wählen")).clicked() {
                            self.d2.start(id);
                        }
                    }
                });
            }
        });
        let mut start = None;
        group_menu(ui, "d2_geomc", &t, |ui| {
            for (id, label, _) in &GEOM[9..] {
                if menu_item(ui, geom_icon(id), label, true) {
                    start = Some(*id);
                }
            }
        });
        if let Some(id) = start {
            self.d2.start(id);
        }
        let (_, t) = group_drop(ui, "Bemaßung", |ui| {
            if large(ui, Icon::SkDimension, "Linear", true, self.d2.s.running.as_ref().is_some_and(|r| r.id == "dclinear")).on_hover_text("Bemaßungsbedingung: der Abstand wird zum Parameter").clicked() {
                self.d2.start("dclinear");
            }
            stack(ui, |ui| {
                for (id, label) in [DIMC[1], DIMC[5], DIMC[6]] {
                    if small(ui, dim_icon(id), label, true, false).clicked() {
                        self.d2.start(id);
                    }
                }
            });
        });
        let mut start = None;
        group_menu(ui, "d2_dimc", &t, |ui| {
            for (id, label) in [DIMC[2], DIMC[3], DIMC[4]] {
                if menu_item(ui, dim_icon(id), label, true) {
                    start = Some(id);
                }
            }
        });
        if let Some(id) = start {
            self.d2.start(id);
        }
        group(ui, "Verwalten", |ui| {
            if large(ui, Icon::Relations, "Parameter", true, self.d2.params_open).on_hover_text("Parameter und Ausdrücke der Bemaßungsbedingungen").clicked() {
                self.d2.params_open = !self.d2.params_open;
            }
            stack(ui, |ui| {
                if small(ui, Icon::ConDisplay, "Bedingungen zeigen", true, self.d2.show_constraints).on_hover_text("Bedingungssymbole an den Objekten zeigen").clicked() {
                    self.d2.show_constraints = !self.d2.show_constraints;
                }
                if small(ui, Icon::Delete, "Bedingungen löschen", true, false).on_hover_text("Alle Bedingungen der gewählten Objekte entfernen").clicked() {
                    self.d2.start("delconstraint");
                }
                if small(ui, Icon::TlInfoBadge, "Freiheitsgrade", true, false).on_hover_text("Wie weit die gewählten Objekte bestimmt sind").clicked() {
                    let sel: Vec<String> = self.d2.s.selection().iter().map(|h| h.hex()).collect();
                    let p = if sel.is_empty() { json!({}) } else { json!({ "handles": sel }) };
                    if let Some(v) = self.d2.run("constraints.dof", p) {
                        let st = v.get("status").and_then(|s| s.as_str()).unwrap_or("");
                        let n = v.get("dof").and_then(serde_json::Value::as_i64).unwrap_or(0);
                        self.d2.s.echo(dof_line(&n.to_string(), st));
                    }
                }
            });
        });
        self.d2_close_group(ui);
    }

    pub(super) fn d2_ribbon_sheet(&mut self, ui: &mut egui::Ui) {
        let on_sheet = matches!(self.d2.s.layout_space(), Space::Paper(_));
        let (_, t) = group_drop(ui, "Blatt", |ui| {
            if large(ui, Icon::NewSheet, "Neues Blatt", true, self.d2.sheet_dlg.is_some()).on_hover_text("Blatt mit Rahmen, Schriftfeld und Ansicht der Konstruktion").clicked() {
                self.d2_new_sheet_dialog();
            }
            stack(ui, |ui| {
                if small(ui, Icon::TitleBlock, "Schriftfeld", on_sheet, self.d2.title_dlg.is_some()).on_hover_text("Felder des Schriftfelds und Name des Blatts").clicked() {
                    if let Space::Paper(n) = self.d2.s.layout_space() {
                        self.d2_title_dialog(&n);
                    }
                }
                if small(ui, Icon::Part, "Modell", on_sheet, false).on_hover_text("Zurück zur Konstruktion").clicked() {
                    self.d2.show_space("Model");
                }
            });
        });
        let mut del = false;
        group_menu(ui, "d2_sheetm", &t, |ui| {
            del = menu_item(ui, Icon::Delete, "Blatt löschen", on_sheet);
        });
        if del {
            if let Space::Paper(n) = self.d2.s.layout_space() {
                self.d2.show_space("Model");
                self.d2.run("layout.delete", json!({ "name": n }));
            }
        }
        group(ui, "Ansichtsfenster", |ui| {
            if large(ui, Icon::GeneralView, "Ansichts-\nfenster", on_sheet, self.d2.s.running.as_ref().is_some_and(|r| r.id == "mview"))
                .on_hover_text("Weiteres Ansichtsfenster auf dem Blatt: zwei Ecken klicken")
                .clicked()
            {
                self.d2.start("mview");
            }
            ui.vertical(|ui| {
                ui.add_space(8.0);
                lbl_dim(ui, "Maßstab der Ansicht");
                let vps: Vec<String> = self
                    .d2
                    .s
                    .selection()
                    .iter()
                    .filter(|h| self.d2.s.doc().ok().and_then(|d| d.entity(**h)).is_some_and(|e| matches!(e.kind, crate::draft::doc::EntityKind::Viewport(_))))
                    .map(|h| h.hex())
                    .collect();
                let active = self.d2.s.state().ok().and_then(|st| st.active_viewport());
                let cur = active.as_ref().map(|(_, v)| v.scale()).or_else(|| {
                    vps.first().and_then(|h| crate::draft::doc::Handle::parse_hex(h)).and_then(|h| self.d2.s.doc().ok()?.entity(h).and_then(|e| match &e.kind {
                        crate::draft::doc::EntityKind::Viewport(v) => Some(v.scale()),
                        _ => None,
                    }))
                });
                let labels: Vec<String> = sheet::STANDARD_SCALES.iter().map(|s| sheet::scale_label(*s)).collect();
                let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                let mut i = cur.and_then(|c| sheet::STANDARD_SCALES.iter().position(|s| (s - c).abs() < 1e-9 * s.max(1.0))).unwrap_or(5);
                let enabled = on_sheet && (active.is_some() || !vps.is_empty());
                if ui.horizontal(|ui| combo(ui, "d2_vp_scale", 110.0, &mut i, &refs, enabled, None)).inner {
                    let handles: Vec<String> = match &active {
                        Some((h, _)) => vec![h.hex()],
                        None => vps.clone(),
                    };
                    for h in handles {
                        self.d2.run("viewport.set", json!({ "handle": h, "scale": sheet::STANDARD_SCALES[i] }));
                    }
                    self.d2.list = None;
                }
            });
        });
        group(ui, "Symbole", |ui| {
            if large(ui, Icon::UdfLib, "Symbol-\nbibliothek", true, self.d2.symbols_open).on_hover_text("Oberflächenzeichen, Bezüge, Schnittpfeile, Gewinde, Schrauben und Muttern").clicked() {
                self.d2.symbols_open = !self.d2.symbols_open;
            }
            stack(ui, |ui| {
                if small(ui, Icon::CreateComp, "Block erstellen", true, false).on_hover_text("Gewählte Objekte zu einem Block zusammenfassen").clicked() {
                    self.d2.start("block");
                }
                if small(ui, Icon::Explode, "Block zerlegen", true, false).clicked() {
                    self.d2.start("explode");
                }
            });
        });
        group(ui, "In 3D", |ui| {
            if large(ui, Icon::MoSketch, "Als Skizze", true, false).on_hover_text("Die Konstruktion (oder die gewählten Objekte) als Skizze in ein neues 3D-Teil übernehmen").clicked() {
                self.d2_to_sketch();
            }
            if large(ui, Icon::MoExtrude, "Als 3D-Teil", true, false)
                .on_hover_text("Aus den Ansichten der Konstruktion ein 3D-Teil aufbauen (Vorder-, Drauf- und Seitenansicht)")
                .clicked()
            {
                self.d2_to_part();
            }
        });
        self.d2_close_group(ui);
    }

    pub(super) fn d2_close_group(&mut self, ui: &mut egui::Ui) {
        group(ui, "Schließen", |ui| {
            if large(ui, Icon::Close, "Schließen", true, false).on_hover_text("Zurück zu Anwendungen").clicked() {
                self.d2_close();
            }
        });
    }

    // ------------------------------------------------------------------ symbol library

    pub(super) fn d2_symbols(&mut self, ui: &mut egui::Ui) {
        let lib = symbols::library();
        let mut groups: Vec<&str> = Vec::new();
        for s in &lib {
            if !groups.contains(&s.group) {
                groups.push(s.group);
            }
        }
        lbl_dim(ui, "Symbol anklicken, dann in der Zeichnung setzen;");
        lbl_dim(ui, "Rechtsklick oder Esc beendet.");
        let mut pick = None;
        for g in groups {
            egui::CollapsingHeader::new(g).id_salt(("d2_symg", g)).default_open(g == "Oberflächen").show(ui, |ui| {
                for s in lib.iter().filter(|s| s.group == g) {
                    let on = self.d2.placing.as_deref() == Some(s.name.as_str());
                    if ui.selectable_label(on, &s.label).clicked() {
                        pick = Some(s.name.clone());
                    }
                }
            });
        }
        let own = symbols::drawing_blocks(&self.d2.s);
        if !own.is_empty() {
            egui::CollapsingHeader::new("Blöcke der Zeichnung").id_salt("d2_symown").default_open(true).show(ui, |ui| {
                for n in own {
                    let on = self.d2.placing.as_deref() == Some(n.as_str());
                    if ui.selectable_label(on, &n).clicked() {
                        pick = Some(n.clone());
                    }
                }
            });
        }
        if let Some(n) = pick {
            if self.d2.s.running.is_some() {
                self.d2.s.cancel();
            }
            match symbols::ensure_block(&mut self.d2.s, &n) {
                Ok(()) => self.d2.placing = Some(n),
                Err(e) => self.say(e, MsgKind::Error),
            }
        }
    }

    // ------------------------------------------------------------------ constraint glyphs

    /// Constraint symbols next to the objects they bind (green: satisfied, red: not).
    pub(super) fn d2_constraint_glyphs(&self, painter: &egui::Painter, xf: &dyn Fn(crate::draft::Vec2) -> egui::Pos2) {
        if !self.d2.show_constraints {
            return;
        }
        let Ok(d) = self.d2.s.doc() else { return };
        if d.constraints.is_empty() {
            return;
        }
        for g in draft::constraints::glyphs(d) {
            let text = if g.dimensional {
                let v = g.value.map(|v| draft::de::num(v, 2)).unwrap_or_default();
                if g.expr.is_empty() || g.expr == v.replace(',', ".") { format!("{} = {}", g.name, v) } else { format!("{} = {} ({})", g.name, g.expr, v) }
            } else {
                glyph_text(g.kind).to_string()
            };
            let ok = g.satisfied;
            for (i, a) in g.anchors.iter().enumerate() {
                let c = xf(*a) + vec2(10.0, -10.0) + vec2(0.0, i as f32 * 0.0);
                let font = FontId::proportional(if g.dimensional { 12.0 } else { 11.0 });
                let w = painter.layout_no_wrap(text.clone(), font.clone(), Color32::WHITE).size().x + 8.0;
                let r = Rect::from_center_size(c, vec2(w.max(16.0), 16.0));
                let (fill, ink) = if ok {
                    if g.dimensional { (Color32::from_rgb(232, 240, 252), Color32::from_rgb(30, 80, 170)) } else { (Color32::from_rgb(230, 245, 232), Color32::from_rgb(20, 120, 50)) }
                } else {
                    (Color32::from_rgb(253, 232, 230), Color32::from_rgb(190, 40, 30))
                };
                painter.rect_filled(r, 3.0, fill);
                painter.rect_stroke(r, 3.0, Stroke::new(1.0_f32, ink), egui::StrokeKind::Inside);
                painter.text(r.center(), Align2::CENTER_CENTER, &text, font, ink);
                if !g.dimensional {
                    // one glyph per object is enough for a symbol
                    let _ = kind_label(g.kind);
                }
            }
        }
    }

    // ------------------------------------------------------------------ 2D → 3D

    /// Write the model-space geometry to a temporary DXF: the selection, or everything.
    fn d2_temp_dxf(&mut self, only_selection: bool) -> Result<std::path::PathBuf, String> {
        let dir = std::env::temp_dir().join("solidwork-2d");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let name = draft::title(&self.d2.s);
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let path = dir.join(format!("{}.dxf", if safe.is_empty() { "konstruktion".into() } else { safe }));
        let sel = self.d2.s.selection();
        let handles: Vec<String> = if only_selection && !sel.is_empty() {
            sel.iter().map(|h| h.hex()).collect()
        } else {
            self.d2.s.doc().map(|d| d.model.iter().map(|e| e.handle.hex()).collect()).unwrap_or_default()
        };
        if handles.is_empty() {
            return Err("Die Konstruktion ist leer.".into());
        }
        let _ = std::fs::remove_file(&path);
        self.d2.s.execute("wblock", &json!({ "path": path.to_string_lossy(), "handles": handles, "base": [0.0, 0.0] })).map_err(|e| e.to_string())?;
        Ok(path)
    }

    /// The drawing (or the selection) as a sketch on VORNE of a new part, open for editing.
    pub fn d2_to_sketch(&mut self) {
        let path = match self.d2_temp_dxf(true) {
            Ok(p) => p,
            Err(e) => return self.say(e, MsgKind::Error),
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => return self.say(e.to_string(), MsgKind::Error),
        };
        let curves = match crate::sketch::import2d::parse_dxf(&text) {
            Ok(c) => c,
            Err(e) => return self.say(format!("Übernahme fehlgeschlagen: {e}"), MsgKind::Error),
        };
        let name = draft::title(&self.d2.s);
        self.tab = Tab::Model;
        self.new_part_named(&name.to_lowercase());
        let mut kind = FeatureKind::new_sketch();
        kind.set_sketch_plane(PlaneRef::Datum(FRONT_ID));
        self.start_feature(kind);
        self.sketch_dlg = None;
        self.begin_sketch(Slot::Main);
        match self.sketch.as_mut().map(|s| s.import_curves(curves)) {
            Some(Ok(n)) => self.say(format!("{n} Element(e) aus 2D-Konstruktion „{name}“ in die Skizze übernommen."), MsgKind::Success),
            Some(Err(e)) => self.say(format!("Übernahme fehlgeschlagen: {e}"), MsgKind::Error),
            None => self.say("Die Skizze konnte nicht geöffnet werden.", MsgKind::Error),
        }
    }

    /// A 3D part built from the drawing's views (front, top, side), as when a DXF is opened.
    pub fn d2_to_part(&mut self) {
        match self.d2_temp_dxf(false) {
            Ok(p) => {
                self.tab = Tab::Model;
                self.open_drawing2d(&p);
            }
            Err(e) => self.say(e, MsgKind::Error),
        }
    }
}

fn geom_icon(id: &str) -> Icon {
    match id {
        "gchorizontal" => Icon::ConH,
        "gcvertical" => Icon::ConV,
        "gcparallel" => Icon::ConPar,
        "gcperpendicular" => Icon::ConPerp,
        "gctangent" => Icon::ConTan,
        "gccoincident" => Icon::ConCoinc,
        "gcconcentric" => Icon::SkCircleConc,
        "gcequal" => Icon::ConEqual,
        "gcsymmetric" => Icon::ConSym,
        _ => Icon::SkLock,
    }
}

fn dim_icon(id: &str) -> Icon {
    match id {
        "dcradius" => Icon::MeasDiameter,
        "dcdiameter" => Icon::MeasDiameter,
        "dcangular" => Icon::MeasAngle,
        _ => Icon::SkDimension,
    }
}

/// Today as DD.MM.YYYY (the title block's date), from the system clock.
fn chrono_like_today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    // civil-from-days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}.{m:02}.{y}")
}
