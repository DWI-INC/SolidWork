//! Blech: the sheet metal application. Its ribbon tab (Wände, Biegungen, Umformen, Abwicklung),
//! the dashboards of the sheet metal features, the Abwicklungsvorschau window, the DXF export of
//! the flat pattern and the demo scenes. The geometry lives in `model::sheet`.

use super::dlgkit::{btn, cwin, lbl, pad};
use super::featuretab::{collector, dim_field, group as dgroup, labeled};
use super::icons::Icon;
use super::ribbon::{drop_menu, group, large, menu_item, rich_tip, split, stack};
use super::*;
use crate::kernel::triangulate::triangulate;
use crate::model::expr::Vars;
use crate::model::sheet::{self, FormShape, LengthRef, PunchShape, ReliefKind, SheetBody, SheetDef, SheetOp};
use eframe::egui::{self, pos2, vec2, Color32, RichText, Sense, Stroke};

/// State of the Blech application.
#[derive(Default)]
pub struct BlechUi {
    /// the Blech tab is shown (Neu ▸ Teil ▸ Blech or Anwendungen ▸ Blech)
    pub on: bool,
    /// Abwicklungsvorschau window
    pub flat_window: bool,
}

fn de(v: f64) -> String {
    fmt_num(v, 2).replace('.', ",")
}

impl App {
    /// The part is a sheet metal part (or the Blech application was opened for it).
    pub fn is_sheet_part(&self) -> bool {
        !self.in_asm() && self.drw.is_none() && (self.blech.on || self.data.features.iter().any(|f| matches!(f.kind, FeatureKind::Sheet(_))))
    }

    /// Opens the Blech application on the current part.
    pub fn blech_open(&mut self) {
        if self.in_asm() {
            self.say("Blech arbeitet in Teilen: eine Komponente öffnen.", MsgKind::Warning);
            return;
        }
        self.blech.on = true;
        self.tab = Tab::Sheet;
        if self.result.sheet.is_none() {
            self.say("Blech: mit „Primärwand“ die erste Wand anlegen.", MsgKind::Prompt);
        }
    }

    fn blech_start(&mut self, def: SheetDef) {
        if self.in_asm() {
            self.say("Blech arbeitet in Teilen: eine Komponente öffnen.", MsgKind::Warning);
            return;
        }
        if self.busy() {
            self.say("Zuerst das aktive KE abschließen.", MsgKind::Warning);
            return;
        }
        let has = self.result.sheet.is_some();
        match (&def.op, has) {
            (SheetOp::Wall(_), true) => {
                self.say("Das Teil hat bereits eine Primärwand.", MsgKind::Warning);
                return;
            }
            (SheetOp::Wall(_), false) => {}
            (_, false) => {
                self.say("Zuerst eine Primärwand erzeugen.", MsgKind::Warning);
                return;
            }
            _ => {}
        }
        self.blech.on = true;
        self.start_feature(FeatureKind::Sheet(def));
    }

    /// Primärwand: on the picked plane (default OBEN), or from a picked sketch.
    pub fn blech_wall(&mut self) {
        let plane = self.plane_ref(&self.selection.clone()).unwrap_or(PlaneRef::Datum(TOP_ID));
        let mut def = SheetDef::wall(Some(plane));
        let sketch = self.tree_selection.iter().copied().find(|id| matches!(self.data.feature(*id).map(|f| &f.kind), Some(FeatureKind::Sketch(s)) if s.sketch.profile_regions().is_ok()));
        if let (Some(id), SheetOp::Wall(w)) = (sketch, &mut def.op) {
            w.sketch_ref = Some(id);
        }
        self.blech_start(def);
    }

    /// Flansch on the picked edge (else the first free edge).
    pub fn blech_flange(&mut self) {
        let Some(body) = self.result.sheet.clone() else {
            self.blech_start(SheetDef::flange(0, 0));
            return;
        };
        let picked = self.selection.iter().find_map(|p| if let Pick::Edge(e) = p { self.displayed().topo.chains.get(*e).map(|c| c.mid()) } else { None });
        let e = picked.and_then(|p| body.nearest_edge(p, true)).or_else(|| body.edges().into_iter().find(|e| e.free));
        let Some(e) = e else {
            self.say("Keine freie Kante für einen Flansch.", MsgKind::Warning);
            return;
        };
        let mut def = SheetDef::flange(e.wall, e.edge);
        if let SheetOp::Flange(f) = &mut def.op {
            f.relief_width = Dim::v(body.t);
            f.relief_depth = Dim::v(body.t + body.r);
        }
        self.selection.clear();
        self.blech_start(def);
    }

    fn blech_center(&self, wall: usize) -> V2 {
        self.result.sheet.as_ref().and_then(|b| b.regions.get(wall)).map(|r| r.outline.iter().copied().sum::<V2>() / r.outline.len().max(1) as f64).unwrap_or(V2::ZERO)
    }

    pub fn blech_bend(&mut self) {
        let c = self.blech_center(0);
        let mut def = SheetDef::bend(0);
        if let SheetOp::Bend(b) = &mut def.op {
            b.x = Dim::v((c.x * 100.0).round() / 100.0);
            b.y = Dim::v((c.y * 100.0).round() / 100.0);
        }
        self.blech_start(def);
    }

    pub fn blech_punch(&mut self, shape: PunchShape) {
        let c = self.blech_center(0);
        let mut def = SheetDef::punch(shape);
        if let SheetOp::Punch(p) = &mut def.op {
            p.x = Dim::v((c.x * 100.0).round() / 100.0);
            p.y = Dim::v((c.y * 100.0).round() / 100.0);
        }
        self.blech_start(def);
    }

    pub fn blech_form(&mut self, shape: FormShape) {
        let c = self.blech_center(0);
        let mut def = SheetDef::form(shape);
        if let SheetOp::Form(p) = &mut def.op {
            p.x = Dim::v((c.x * 100.0).round() / 100.0);
            p.y = Dim::v((c.y * 100.0).round() / 100.0);
        }
        self.blech_start(def);
    }

    /// Writes the flat pattern as DXF (asks where).
    pub fn blech_export_dxf(&mut self) {
        let Some(b) = &self.result.sheet else {
            self.say("Das Teil ist kein Blechteil.", MsgKind::Warning);
            return;
        };
        let bytes = sheet::flat_dxf(b).into_bytes();
        self.apps_save_file("abwicklung.dxf", bytes);
    }

    /// The Blech ribbon.
    pub fn blech_ribbon(&mut self, ui: &mut egui::Ui) {
        let free = !self.busy() && !self.in_asm();
        let has = self.result.sheet.is_some();
        let n_bends = self.result.sheet.as_ref().map(|b| b.bends.len()).unwrap_or(0);
        group(ui, "Wände", |ui| {
            if rich_tip(
                large(ui, Icon::SmWall, "Primärwand", free && !has, false),
                Icon::SmWall,
                "Primärwand",
                "Erste ebene Wand des Blechteils: Rechteck auf einer Ebene oder die geschlossene Kontur einer gewählten Skizze. Legt Blechdicke, Biegeradius und K-Faktor fest.",
            )
            .clicked()
            {
                self.blech_wall();
            }
            if rich_tip(
                large(ui, Icon::SmFlange, "Flansch", free && has, false),
                Icon::SmFlange,
                "Flansch",
                "Wand an einer Kante anbiegen: Länge, Winkel, Biegeradius, Einzüge und Freistich. Vorher eine Kante wählen oder sie im Dashboard bestimmen.",
            )
            .clicked()
            {
                self.blech_flange();
            }
        });
        group(ui, "Biegungen", |ui| {
            if rich_tip(large(ui, Icon::SmBend, "Biegung", free && has, false), Icon::SmBend, "Biegung", "Eine ebene Wand entlang einer Linie biegen.").clicked() {
                self.blech_bend();
            }
            let (main, arrow) = split(ui, Icon::SmUnbend, "Abwickeln", free && n_bends > 0, false);
            if rich_tip(main, Icon::SmUnbend, "Abwickeln", "Biegungen in die Ebene abwickeln (alle oder gewählte).").clicked() {
                self.blech_start(SheetDef { op: SheetOp::Unbend(vec![]) });
            }
            let mut pick: Option<SheetOp> = None;
            drop_menu(ui, "blech_unbend", &arrow, |ui| {
                if menu_item(ui, Icon::SmUnbend, "Alle Biegungen abwickeln", true) {
                    pick = Some(SheetOp::Unbend(vec![]));
                }
                for i in 1..=n_bends {
                    if menu_item(ui, Icon::SmUnbend, &format!("Biegung {} abwickeln", i), true) {
                        pick = Some(SheetOp::Unbend(vec![i]));
                    }
                }
            });
            if rich_tip(large(ui, Icon::SmRebend, "Zurück-\nbiegen", free && n_bends > 0, false), Icon::SmRebend, "Zurückbiegen", "Abgewickelte Biegungen wieder biegen.").clicked() {
                self.blech_start(SheetDef { op: SheetOp::Rebend(vec![]) });
            }
            if let Some(op) = pick {
                self.blech_start(SheetDef { op });
            }
        });
        group(ui, "Umformen", |ui| {
            let (main, arrow) = split(ui, Icon::SmPunch, "Stanzen", free && has, false);
            if rich_tip(main, Icon::SmPunch, "Stanzen", "Ausschnitt durch das Blech: Rechteck, Rund oder Langloch, in Abwicklungskoordinaten platziert.").clicked() {
                self.blech_punch(PunchShape::Round);
            }
            let mut shape = None;
            drop_menu(ui, "blech_punch", &arrow, |ui| {
                for s in PunchShape::ALL {
                    if menu_item(ui, Icon::SmPunch, s.name(), true) {
                        shape = Some(s);
                    }
                }
            });
            if let Some(s) = shape {
                self.blech_punch(s);
            }
            let (main, arrow) = split(ui, Icon::SmForm, "Prägen", free && has, false);
            if rich_tip(main, Icon::SmForm, "Prägen", "Umformung in eine ebene Wand drücken: runder Napf oder Sicke.").clicked() {
                self.blech_form(FormShape::Dimple);
            }
            let mut form = None;
            drop_menu(ui, "blech_form", &arrow, |ui| {
                for s in FormShape::ALL {
                    if menu_item(ui, Icon::SmForm, s.name(), true) {
                        form = Some(s);
                    }
                }
            });
            if let Some(s) = form {
                self.blech_form(s);
            }
        });
        group(ui, "Abwicklung", |ui| {
            if rich_tip(large(ui, Icon::SmFlat, "Abwicklung", free && has, false), Icon::SmFlat, "Abwicklung", "KE, das das ganze Teil eben zeigt (immer am Ende des Modellbaums).").clicked() {
                self.blech_start(SheetDef { op: SheetOp::FlatPattern });
            }
            if rich_tip(
                large(ui, Icon::SmFlat, "Abwicklungs-\nvorschau", has, self.blech.flat_window),
                Icon::SmFlat,
                "Abwicklungsvorschau",
                "Die Abwicklung mit Biegelinien und Biegetabelle in einem eigenen Fenster zeigen, ohne das Modell zu ändern.",
            )
            .clicked()
            {
                self.blech.flat_window = !self.blech.flat_window;
            }
            if rich_tip(large(ui, Icon::SmDxf, "DXF\nexportieren", has, false), Icon::SmDxf, "DXF exportieren", "Abwicklung als DXF: Kontur, Biegelinien (eigener Layer), Biegeangaben und Umformungen.").clicked() {
                self.blech_export_dxf();
            }
        });
        if let Some(b) = &self.result.sheet {
            let size = b.flat_size();
            group(ui, "Blech", |ui| {
                stack(ui, |ui| {
                    for t in [
                        format!("Dicke {} mm", de(b.t)),
                        format!("Biegeradius {} mm · K {}", de(b.r), de(b.k)),
                        format!("Abwicklung {} × {} mm", de(size.x), de(size.y)),
                    ] {
                        ui.label(RichText::new(t).size(11.5));
                    }
                });
            });
        }
    }

    /// Dashboard of a sheet metal feature being created or redefined. Returns whether the
    /// definition changed and, when a collector was clicked, the new pick target.
    pub(crate) fn blech_dashboard(&self, ui: &mut egui::Ui, d: &mut SheetDef, vars: &Vars, pick: Option<PickTarget>) -> (bool, Option<Option<PickTarget>>) {
        let mut ch = false;
        let mut act: Option<Option<PickTarget>> = None;
        let ctx = self.context.as_ref().unwrap_or(&self.result);
        let body: Option<&SheetBody> = ctx.sheet.as_ref();
        let walls = body.map(|b| b.regions.len()).unwrap_or(0);
        let wall_combo = |ui: &mut egui::Ui, id: &str, wall: &mut usize| -> bool {
            let mut c = false;
            egui::ComboBox::from_id_salt(id).width(90.0).selected_text(format!("Wand {}", *wall + 1)).show_ui(ui, |ui| {
                for i in 0..walls {
                    if ui.selectable_label(*wall == i, format!("Wand {}", i + 1)).clicked() && *wall != i {
                        *wall = i;
                        c = true;
                    }
                }
            });
            c
        };
        let field = |ui: &mut egui::Ui, label: &str, v: &mut Dim, w: f32| -> bool { labeled(ui, label, |ui| dim_field(ui, v, vars, w)) };
        match &mut d.op {
            SheetOp::Wall(w) => {
                dgroup(ui, "Platzierung", |ui| {
                    stack(ui, |ui| {
                        let sketches: Vec<(u64, String)> = self.data.features.iter().filter(|f| matches!(f.kind, FeatureKind::Sketch(_))).map(|f| (f.id, f.name.clone())).collect();
                        let cur = match w.sketch_ref {
                            Some(id) => format!("Skizze: {}", self.data.feature(id).map(|f| f.name.clone()).unwrap_or_default()),
                            None => format!("Rechteck auf {}", self.plane_name(&w.plane)),
                        };
                        labeled(ui, "Kontur", |ui| {
                            egui::ComboBox::from_id_salt("blech_wall_src").width(190.0).selected_text(cur).show_ui(ui, |ui| {
                                for p in &ctx.planes {
                                    let on = w.sketch_ref.is_none() && w.plane == Some(PlaneRef::Datum(p.id));
                                    if ui.selectable_label(on, format!("Rechteck auf {}", p.name)).clicked() && !on {
                                        w.sketch_ref = None;
                                        w.plane = Some(PlaneRef::Datum(p.id));
                                        ch = true;
                                    }
                                }
                                for (id, name) in &sketches {
                                    let on = w.sketch_ref == Some(*id);
                                    if ui.selectable_label(on, format!("Skizze: {}", name)).clicked() && !on {
                                        w.sketch_ref = Some(*id);
                                        ch = true;
                                    }
                                }
                            });
                        });
                        if collector(ui, &self.plane_name(&w.plane), pick == Some(PickTarget::SketchPlane), 120.0).on_hover_text("Ebene oder ebene Fläche im Modell wählen").clicked() {
                            act = Some(if pick == Some(PickTarget::SketchPlane) { None } else { Some(PickTarget::SketchPlane) });
                        }
                    });
                });
                if w.sketch_ref.is_none() {
                    dgroup(ui, "Rechteck", |ui| {
                        stack(ui, |ui| {
                            ch |= field(ui, "Breite", &mut w.width, 60.0);
                            ch |= field(ui, "Tiefe", &mut w.depth, 60.0);
                        });
                    });
                }
                dgroup(ui, "Blech", |ui| {
                    stack(ui, |ui| {
                        ch |= field(ui, "Dicke", &mut w.thickness, 50.0);
                        ch |= field(ui, "Biegeradius", &mut w.radius, 50.0);
                    });
                    stack(ui, |ui| {
                        ch |= field(ui, "K-Faktor", &mut w.k_factor, 50.0);
                        ch |= ui.checkbox(&mut w.flip, RichText::new("Dicke umkehren").size(11.5)).changed();
                    });
                });
            }
            SheetOp::Flange(f) => {
                let edges: Vec<sheet::EdgeInfo> = body.map(|b| b.edges()).unwrap_or_default();
                dgroup(ui, "Kante", |ui| {
                    stack(ui, |ui| {
                        let text = format!("Wand {} · Kante {}", f.wall + 1, f.edge + 1);
                        if collector(ui, &text, pick == Some(PickTarget::Edges), 140.0).on_hover_text("Klicken, dann eine Kante der Wand im Modell anklicken").clicked() {
                            act = Some(if pick == Some(PickTarget::Edges) { None } else { Some(PickTarget::Edges) });
                        }
                        egui::ComboBox::from_id_salt("blech_edges").width(140.0).selected_text("Freie Kanten").show_ui(ui, |ui| {
                            for e in edges.iter().filter(|e| e.free) {
                                let on = e.wall == f.wall && e.edge == f.edge;
                                if ui.selectable_label(on, format!("Wand {} · Kante {} ({} mm)", e.wall + 1, e.edge + 1, de((e.b - e.a).length()))).clicked() && !on {
                                    f.wall = e.wall;
                                    f.edge = e.edge;
                                    ch = true;
                                }
                            }
                        });
                    });
                });
                dgroup(ui, "Form", |ui| {
                    stack(ui, |ui| {
                        ch |= field(ui, "Länge", &mut f.length, 55.0);
                        ch |= field(ui, "Winkel", &mut f.angle, 55.0);
                    });
                    stack(ui, |ui| {
                        labeled(ui, "Maß", |ui| {
                            egui::ComboBox::from_id_salt("blech_lref").width(100.0).selected_text(f.length_ref.name()).show_ui(ui, |ui| {
                                for k in LengthRef::ALL {
                                    if ui.selectable_label(f.length_ref == k, k.name()).clicked() && f.length_ref != k {
                                        f.length_ref = k;
                                        ch = true;
                                    }
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ch |= ui.checkbox(&mut f.own_radius, RichText::new("Radius").size(11.5)).changed();
                            ui.add_enabled_ui(f.own_radius, |ui| ch |= dim_field(ui, &mut f.radius, vars, 45.0));
                        });
                    });
                });
                dgroup(ui, "Einzug", |ui| {
                    stack(ui, |ui| {
                        ch |= field(ui, "Anfang", &mut f.inset1, 50.0);
                        ch |= field(ui, "Ende", &mut f.inset2, 50.0);
                    });
                });
                dgroup(ui, "Freistich", |ui| {
                    stack(ui, |ui| {
                        egui::ComboBox::from_id_salt("blech_relief").width(100.0).selected_text(f.relief.name()).show_ui(ui, |ui| {
                            for k in ReliefKind::ALL {
                                if ui.selectable_label(f.relief == k, k.name()).clicked() && f.relief != k {
                                    f.relief = k;
                                    ch = true;
                                }
                            }
                        });
                        ui.add_enabled_ui(f.relief != ReliefKind::None, |ui| ch |= field(ui, "Breite", &mut f.relief_width, 40.0));
                    });
                    stack(ui, |ui| {
                        ui.add_enabled_ui(f.relief != ReliefKind::None, |ui| ch |= field(ui, "Tiefe", &mut f.relief_depth, 40.0));
                    });
                });
                if let (Some(b), Ok(len), Ok(ang)) = (body, f.length.eval(vars), f.angle.eval(vars)) {
                    let r = if f.own_radius { f.radius.value(vars, b.r) } else { b.r };
                    let ba = sheet::bend_allowance(ang, r, b.k, b.t);
                    let leg = sheet::flange_flat_length(len, ang, r, b.t, f.length_ref);
                    dgroup(ui, "Abwicklung", |ui| {
                        stack(ui, |ui| {
                            ui.label(RichText::new(format!("Biegezugabe {} mm", de(ba))).size(11.5));
                            ui.label(RichText::new(format!("Gerader Schenkel {} mm", de(leg))).size(11.5));
                        });
                    });
                }
            }
            SheetOp::Bend(bd) => {
                dgroup(ui, "Biegelinie", |ui| {
                    stack(ui, |ui| {
                        labeled(ui, "Wand", |ui| ch |= wall_combo(ui, "blech_bend_wall", &mut bd.wall));
                        ch |= field(ui, "Richtung °", &mut bd.direction, 50.0);
                    });
                    stack(ui, |ui| {
                        ch |= field(ui, "X", &mut bd.x, 55.0);
                        ch |= field(ui, "Y", &mut bd.y, 55.0);
                    });
                });
                dgroup(ui, "Biegung", |ui| {
                    stack(ui, |ui| {
                        ch |= field(ui, "Winkel", &mut bd.angle, 55.0);
                        ch |= ui.checkbox(&mut bd.flip, RichText::new("Andere Seite biegen").size(11.5)).changed();
                    });
                    stack(ui, |ui| {
                        ui.horizontal(|ui| {
                            ch |= ui.checkbox(&mut bd.own_radius, RichText::new("Radius").size(11.5)).changed();
                            ui.add_enabled_ui(bd.own_radius, |ui| ch |= dim_field(ui, &mut bd.radius, vars, 45.0));
                        });
                    });
                });
            }
            SheetOp::Unbend(list) | SheetOp::Rebend(list) => {
                let n = body.map(|b| b.bends.len()).unwrap_or(0);
                dgroup(ui, "Biegungen", |ui| {
                    let mut all = list.is_empty();
                    stack(ui, |ui| {
                        if ui.checkbox(&mut all, RichText::new("Alle Biegungen").size(11.5)).changed() {
                            *list = if all { vec![] } else { vec![1] };
                            ch = true;
                        }
                    });
                    if !all {
                        for col in (1..=n).collect::<Vec<_>>().chunks(2) {
                            stack(ui, |ui| {
                                for &i in col {
                                    let mut on = list.contains(&i);
                                    let ang = body.map(|b| b.bends[i - 1].angle).unwrap_or(0.0);
                                    if ui.checkbox(&mut on, RichText::new(format!("Biegung {} ({}°)", i, de(ang))).size(11.5)).changed() {
                                        if on {
                                            list.push(i);
                                            list.sort();
                                        } else {
                                            list.retain(|x| *x != i);
                                        }
                                        ch = true;
                                    }
                                }
                            });
                        }
                    }
                });
            }
            SheetOp::Punch(p) => {
                dgroup(ui, "Stanzung", |ui| {
                    stack(ui, |ui| {
                        egui::ComboBox::from_id_salt("blech_punch").width(100.0).selected_text(p.shape.name()).show_ui(ui, |ui| {
                            for k in PunchShape::ALL {
                                if ui.selectable_label(p.shape == k, k.name()).clicked() && p.shape != k {
                                    p.shape = k;
                                    ch = true;
                                }
                            }
                        });
                        ch |= field(ui, "Drehung", &mut p.rotation, 45.0);
                    });
                    stack(ui, |ui| {
                        ch |= field(ui, if p.shape == PunchShape::Round { "Durchmesser" } else if p.shape == PunchShape::Slot { "Länge" } else { "Breite" }, &mut p.width, 50.0);
                        if p.shape != PunchShape::Round {
                            ch |= field(ui, if p.shape == PunchShape::Slot { "Breite" } else { "Höhe" }, &mut p.height, 50.0);
                        }
                    });
                });
                dgroup(ui, "Lage (Abwicklung)", |ui| {
                    stack(ui, |ui| {
                        ch |= field(ui, "X", &mut p.x, 55.0);
                        ch |= field(ui, "Y", &mut p.y, 55.0);
                    });
                });
            }
            SheetOp::Form(fm) => {
                dgroup(ui, "Prägung", |ui| {
                    stack(ui, |ui| {
                        egui::ComboBox::from_id_salt("blech_form").width(100.0).selected_text(fm.shape.name()).show_ui(ui, |ui| {
                            for k in FormShape::ALL {
                                if ui.selectable_label(fm.shape == k, k.name()).clicked() && fm.shape != k {
                                    fm.shape = k;
                                    ch = true;
                                }
                            }
                        });
                        ch |= ui.checkbox(&mut fm.down, RichText::new("Nach unten").size(11.5)).changed();
                    });
                    stack(ui, |ui| {
                        ch |= field(ui, if fm.shape == FormShape::Dimple { "Durchmesser" } else { "Breite" }, &mut fm.width, 50.0);
                        ch |= field(ui, "Höhe", &mut fm.height, 50.0);
                    });
                    if fm.shape == FormShape::Bead {
                        stack(ui, |ui| {
                            ch |= field(ui, "Länge", &mut fm.length, 50.0);
                            ch |= field(ui, "Drehung", &mut fm.rotation, 50.0);
                        });
                    }
                });
                dgroup(ui, "Lage (Abwicklung)", |ui| {
                    stack(ui, |ui| {
                        ch |= field(ui, "X", &mut fm.x, 55.0);
                        ch |= field(ui, "Y", &mut fm.y, 55.0);
                    });
                });
            }
            SheetOp::FlatPattern => {
                dgroup(ui, "Abwicklung", |ui| {
                    stack(ui, |ui| {
                        if let Some(b) = body {
                            let s = b.flat_size();
                            ui.label(RichText::new(format!("Zuschnitt {} × {} mm", de(s.x), de(s.y))).size(11.5));
                            ui.label(RichText::new(format!("{} Biegung(en) werden eben gezeigt", b.bends.len())).size(11.5));
                        }
                    });
                });
            }
        }
        (ch, act)
    }

    /// Flansch: an edge clicked in the graphics window becomes the flange's edge.
    pub(crate) fn blech_route_pick(&mut self, item: Pick, target: PickTarget) -> bool {
        let is_flange = matches!(self.editor.as_ref().map(|e| &e.feature.kind), Some(FeatureKind::Sheet(SheetDef { op: SheetOp::Flange(_) })));
        if !is_flange || target != PickTarget::Edges {
            return false;
        }
        let p = match item {
            Pick::Edge(e) => self.displayed().topo.chains.get(e).map(|c| c.mid()),
            _ => None,
        };
        let body = self.context.as_ref().and_then(|c| c.sheet.clone());
        match (p, body) {
            (Some(p), Some(b)) => match b.nearest_edge(p, true) {
                Some(e) => {
                    self.update_editor(|f| {
                        if let FeatureKind::Sheet(SheetDef { op: SheetOp::Flange(fd) }) = &mut f.kind {
                            fd.wall = e.wall;
                            fd.edge = e.edge;
                        }
                    });
                    self.set_pick_target(None);
                    self.say(format!("Flansch an Wand {}, Kante {}.", e.wall + 1, e.edge + 1), MsgKind::Info);
                }
                None => self.say("Keine freie Kante gefunden.", MsgKind::Warning),
            },
            _ => self.say("Eine Kante einer Wand wählen.", MsgKind::Prompt),
        }
        true
    }

    /// Windows of the Blech application.
    pub fn blech_windows(&mut self, ctx: &egui::Context) {
        if !self.blech.flat_window {
            return;
        }
        let Some(body) = self.result.sheet.clone() else {
            self.blech.flat_window = false;
            return;
        };
        let fp = body.flat_pattern();
        let (mut export, mut close) = (false, false);
        let open = cwin(ctx, "blech_flat", "Abwicklungsvorschau", false, pos2(330.0, 150.0), 600.0, |ui| {
            pad(ui, 10.0, |ui| {
                let size = fp.max - fp.min;
                lbl(ui, &format!("Zuschnitt {} × {} mm · Dicke {} mm · Fläche {} mm²", de(size.x), de(size.y), de(body.t), de(fp.area())));
                ui.add_space(4.0);
                let (rect, _) = ui.allocate_exact_size(vec2(580.0, 330.0), Sense::hover());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 2.0, Color32::from_rgb(250, 251, 252));
                p.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, Color32::from_rgb(190, 196, 204)), egui::StrokeKind::Inside);
                let inner = rect.shrink(24.0);
                let sc = (inner.width() as f64 / size.x.max(1e-6)).min(inner.height() as f64 / size.y.max(1e-6));
                let mid = (fp.min + fp.max) * 0.5;
                let map = |q: V2| pos2(inner.center().x + ((q.x - mid.x) * sc) as f32, inner.center().y - ((q.y - mid.y) * sc) as f32);
                let fill = Color32::from_rgb(214, 228, 242);
                let line = Color32::from_rgb(40, 60, 90);
                for sh in &fp.outline {
                    let outer: Vec<V2> = sh[0].iter().map(|q| V2::new(q[0], q[1])).collect();
                    let holes: Vec<Vec<V2>> = sh[1..].iter().map(|c| c.iter().map(|q| V2::new(q[0], q[1])).collect()).collect();
                    let all: Vec<V2> = outer.iter().cloned().chain(holes.iter().flatten().cloned()).collect();
                    let mut mesh = egui::Mesh::default();
                    for q in &all {
                        mesh.colored_vertex(map(*q), fill);
                    }
                    for t in triangulate(&outer, &holes) {
                        mesh.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
                    }
                    p.add(mesh);
                    for c in sh {
                        let pts: Vec<egui::Pos2> = c.iter().map(|q| map(V2::new(q[0], q[1]))).collect();
                        p.add(egui::Shape::closed_line(pts, Stroke::new(1.4_f32, line)));
                    }
                }
                for f in &fp.forms {
                    let pts: Vec<egui::Pos2> = f.iter().map(|q| map(*q)).collect();
                    p.add(egui::Shape::closed_line(pts, Stroke::new(1.0_f32, Color32::from_rgb(40, 110, 200))));
                }
                for bl in &fp.bends {
                    p.extend(egui::Shape::dashed_line(&[map(bl.a), map(bl.b)], Stroke::new(1.2_f32, Color32::from_rgb(210, 40, 30)), 7.0, 4.0));
                    let m = map((bl.a + bl.b) * 0.5);
                    p.text(m + vec2(4.0, -4.0), egui::Align2::LEFT_BOTTOM, format!("B{}", bl.index), egui::FontId::proportional(11.0), Color32::from_rgb(170, 30, 20));
                }
                ui.add_space(6.0);
                egui::Grid::new("blech_bend_table").num_columns(5).striped(true).spacing([18.0, 3.0]).show(ui, |ui| {
                    for h in ["Biegung", "Richtung", "Winkel", "Radius", "Biegezugabe"] {
                        ui.label(RichText::new(h).strong());
                    }
                    ui.end_row();
                    for (i, b) in body.bends.iter().enumerate() {
                        ui.label(format!("B{}", i + 1));
                        ui.label(if b.angle >= 0.0 { "auf" } else { "ab" });
                        ui.label(format!("{}°", de(b.angle.abs())));
                        ui.label(format!("{} mm", de(b.radius)));
                        ui.label(format!("{} mm", de(b.ba)));
                        ui.end_row();
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if btn(ui, "DXF exportieren…", 140.0, 1) {
                        export = true;
                    }
                    if btn(ui, "Schließen", 90.0, 0) {
                        close = true;
                    }
                });
            });
        });
        self.blech.flat_window = open && !close;
        if export {
            self.blech_export_dxf();
        }
    }

    /// FREO_DEMO=blech:<scene>: part, flat, window, flange (dashboard), bend (dashboard)
    pub fn blech_demo(&mut self, which: &str) {
        self.data = demo_part(which == "flat");
        self.blech.on = true;
        self.regenerate(false);
        self.fit_pending = true;
        self.tab = Tab::Sheet;
        match which {
            "window" => self.blech.flat_window = true,
            "flange" => {
                self.blech_flange();
                self.update_editor(|f| {
                    if let FeatureKind::Sheet(SheetDef { op: SheetOp::Flange(fd) }) = &mut f.kind {
                        fd.wall = 3;
                        fd.edge = 1;
                        fd.length = Dim::v(12.0);
                        fd.angle = Dim::v(-90.0);
                        fd.inset1 = Dim::v(10.0);
                        fd.inset2 = Dim::v(10.0);
                    }
                });
                self.tab = Tab::Context;
            }
            "punch" => {
                self.blech_punch(PunchShape::Slot);
                self.tab = Tab::Context;
            }
            _ => {}
        }
    }
}

fn feat(id: u64, name: &str, kind: FeatureKind) -> Feature {
    Feature { id, name: name.into(), suppressed: false, hidden: false, kind }
}

/// Demo sheet metal part: a tray with four flanges, a lip, a return bend, punches and forms
/// (with `flat`: followed by its Abwicklung).
pub fn demo_part(flat: bool) -> ModelData {
    let mut m = ModelData::new_part("BLECH_WANNE");
    let mut id = 100;
    let mut push = |m: &mut ModelData, name: &str, op: SheetOp| {
        m.features.push(feat(id, name, FeatureKind::Sheet(SheetDef { op })));
        id += 1;
    };
    let mut wall = SheetDef::wall(Some(PlaneRef::Datum(TOP_ID)));
    if let SheetOp::Wall(w) = &mut wall.op {
        w.width = Dim::v(120.0);
        w.depth = Dim::v(80.0);
        w.thickness = Dim::v(1.5);
        w.radius = Dim::v(2.0);
        w.k_factor = Dim::v(0.44);
    }
    push(&mut m, "Wand 1", wall.op);
    // front and back over the whole edge, the sides between them with reliefs
    for (k, edge, inset) in [(1, 0usize, 0.0), (2, 2, 0.0), (3, 1, 4.5), (4, 3, 4.5)] {
        let mut f = SheetDef::flange(0, edge);
        if let SheetOp::Flange(fd) = &mut f.op {
            fd.length = Dim::v(30.0);
            fd.inset1 = Dim::v(inset);
            fd.inset2 = Dim::v(inset);
            fd.relief = ReliefKind::Round;
            fd.relief_width = Dim::v(2.0);
            fd.relief_depth = Dim::v(4.0);
        }
        push(&mut m, &format!("Flansch {}", k), f.op);
    }
    // lip on the front flange's free edge
    let mut lip = SheetDef::flange(1, 1);
    if let SheetOp::Flange(fd) = &mut lip.op {
        fd.length = Dim::v(10.0);
        fd.angle = Dim::v(90.0);
    }
    push(&mut m, "Flansch 5", lip.op);
    // return bend across the back flange
    let mut bend = SheetDef::bend(2);
    if let SheetOp::Bend(b) = &mut bend.op {
        b.x = Dim::v(60.0);
        b.y = Dim::v(80.0 + sheet::bend_allowance(90.0, 2.0, 0.44, 1.5) + 16.0);
        b.direction = Dim::v(180.0);
        b.angle = Dim::v(90.0);
    }
    push(&mut m, "Biegung 1", bend.op);
    let mut hole = SheetDef::punch(PunchShape::Round);
    if let SheetOp::Punch(p) = &mut hole.op {
        p.x = Dim::v(25.0);
        p.y = Dim::v(55.0);
        p.width = Dim::v(14.0);
    }
    push(&mut m, "Stanzung 1", hole.op);
    let mut slot = SheetDef::punch(PunchShape::Slot);
    if let SheetOp::Punch(p) = &mut slot.op {
        p.x = Dim::v(85.0);
        p.y = Dim::v(58.0);
        p.width = Dim::v(34.0);
        p.height = Dim::v(8.0);
    }
    push(&mut m, "Stanzung 2", slot.op);
    let mut win = SheetDef::punch(PunchShape::Rect);
    if let SheetOp::Punch(p) = &mut win.op {
        p.x = Dim::v(60.0);
        p.y = Dim::v(-4.0 - sheet::bend_allowance(90.0, 2.0, 0.44, 1.5) - 12.0);
        p.width = Dim::v(40.0);
        p.height = Dim::v(8.0);
    }
    push(&mut m, "Stanzung 3", win.op);
    let mut dimple = SheetDef::form(FormShape::Dimple);
    if let SheetOp::Form(f) = &mut dimple.op {
        f.x = Dim::v(30.0);
        f.y = Dim::v(22.0);
        f.width = Dim::v(20.0);
        f.height = Dim::v(3.0);
    }
    push(&mut m, "Prägung 1", dimple.op);
    let mut bead = SheetDef::form(FormShape::Bead);
    if let SheetOp::Form(f) = &mut bead.op {
        f.x = Dim::v(82.0);
        f.y = Dim::v(24.0);
        f.width = Dim::v(9.0);
        f.length = Dim::v(40.0);
        f.height = Dim::v(2.0);
    }
    push(&mut m, "Prägung 2", bead.op);
    if flat {
        push(&mut m, "Abwicklung 1", SheetOp::FlatPattern);
    }
    m.next_id = id + 10;
    m
}
