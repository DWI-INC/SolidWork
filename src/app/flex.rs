//! Flexible Modellierung tab: shape-surface selection (Insel, Materialschnitt), Geometrieregel,
//! the transform tools (each a regenerable feature with a live preview), recognition of
//! patterns, symmetry, rounds and chamfers, and editing the feature behind a face.

use super::dlgkit::{btn, cwin, lbl, pad, radio};
use super::icons::Icon;
use super::ribbon::{drop_menu, group, large, menu_item, split, stack, tiny};
use super::*;
use crate::model::features::{FlexDef, FlexDir, FlexOp};
use crate::model::flex::{self, Rule};
use eframe::egui::{self, pos2};

/// Geometrieregel dialog: seed face and chosen rule.
#[derive(Default)]
pub struct FlexUi {
    pub rule: Option<(usize, usize)>,
}

impl App {
    /// Faces among the current selection (any face, planar or curved).
    fn sel_faces(&self) -> Vec<usize> {
        let n = self.displayed().topo.faces.len();
        let mut v: Vec<usize> = self.selection.iter().filter_map(|p| if let Pick::Face(f) = p { Some(*f) } else { None }).filter(|f| *f < n).collect();
        v.dedup();
        v
    }

    fn select_faces(&mut self, faces: &[usize]) {
        self.selection = faces.iter().map(|&f| Pick::Face(f)).collect();
        self.tree_selection.clear();
    }

    fn flex_ready(&mut self) -> bool {
        if self.in_asm() {
            self.say("Flexible Modellierung arbeitet in Teilen: eine Komponente öffnen.", MsgKind::Warning);
            return false;
        }
        if self.busy() {
            self.say("Zuerst das aktive KE abschließen.", MsgKind::Warning);
            return false;
        }
        if self.result.topo.faces.is_empty() {
            self.say("Das Teil hat noch keinen Volumenkörper.", MsgKind::Warning);
            return false;
        }
        true
    }

    /// Insel / Inseln (`cut` false) and Materialschnitt / -schnitte (`cut` true).
    pub fn flex_shape(&mut self, cut: bool, all: bool) {
        if !self.flex_ready() {
            return;
        }
        let seeds = self.sel_faces();
        let what = match (cut, all) {
            (false, false) => "Insel",
            (false, true) => "Inseln",
            (true, false) => "Materialschnitt",
            (true, true) => "Materialschnitte",
        };
        if seeds.is_empty() {
            self.say(format!("{}: zuerst eine Fläche der {} anklicken.", what, if cut { "Vertiefung oder Bohrung" } else { "Ausprägung" }), MsgKind::Prompt);
            return;
        }
        let t = self.result.topo.clone();
        let set = flex::shape_faces(&t, &seeds, cut, all);
        self.select_faces(&set);
        self.say(format!("{}: {} Flächen gewählt.", what, set.len()), MsgKind::Success);
    }

    pub fn open_rule_dialog(&mut self) {
        if !self.flex_ready() {
            return;
        }
        match self.sel_faces().first() {
            Some(&f) => {
                let curved = !self.result.topo.faces[f].planar;
                self.creo.flexui.rule = Some((f, if curved { 2 } else { 0 }));
            }
            None => self.say("Geometrieregel: zuerst eine Fläche als Vorlage anklicken.", MsgKind::Prompt),
        }
    }

    pub fn rule_dialog(&mut self, ctx: &egui::Context) {
        let Some((seed, mut k)) = self.creo.flexui.rule else { return };
        let t = self.result.topo.clone();
        if seed >= t.faces.len() {
            self.creo.flexui.rule = None;
            return;
        }
        let planar = t.faces[seed].planar;
        let axis = t.surface_axis(seed).is_some();
        let (mut apply, mut close) = (false, false);
        let open = cwin(ctx, "flex_rule", "Geometrieregel", false, pos2(520.0, 180.0), 330.0, |ui| {
            pad(ui, 12.0, |ui| {
                lbl(ui, if planar { "Vorlage: ebene Fläche" } else if axis { "Vorlage: Zylinder- / Kegelfläche" } else { "Vorlage: Freiformfläche" });
                for (i, r) in Rule::ALL.iter().enumerate() {
                    let en = if r.planar() { planar } else { axis };
                    if radio(ui, k == i, r.name(), en) && en {
                        k = i;
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if btn(ui, "Auswählen", 100.0, 1) {
                        apply = true;
                    }
                    if btn(ui, "Schließen", 90.0, 0) {
                        close = true;
                    }
                });
            });
        });
        let rule = Rule::ALL[k];
        if apply && (if rule.planar() { planar } else { axis }) {
            let set = flex::rule_faces(&t, seed, rule);
            self.select_faces(&set);
            self.say(format!("Geometrieregel {}: {} Flächen gewählt.", rule.name(), set.len()), MsgKind::Success);
        }
        self.creo.flexui.rule = if open && !close && !apply { Some((seed, k)) } else { None };
    }

    /// Starts a flexible-modelling feature on the selected faces (more can be picked on its tab).
    pub fn flex_start(&mut self, op: FlexOp) {
        if !self.flex_ready() {
            return;
        }
        let t = self.displayed().topo.clone();
        let faces = self.sel_faces();
        let mut d = FlexDef::new(op);
        d.faces = faces.iter().filter(|&&f| flex::significant(&t, f)).map(|&f| flex::face_ref(&t, f)).collect();
        d.target = self.selection.iter().find_map(|p| if let Pick::Plane(id) = p { Some(PlaneRef::Datum(*id)) } else { None });
        match op {
            FlexOp::Modify => {
                if let Some(&f) = faces.first() {
                    let v = if t.faces[f].planar { Some(t.faces[f].offset) } else { t.surface_axis(f).map(|a| a.2) };
                    if let Some(v) = v {
                        d.distance = Dim::v((v * 1000.0).round() / 1000.0);
                    }
                }
            }
            FlexOp::Pattern => {
                d.dir = FlexDir::X;
                d.distance = Dim::v(20.0);
            }
            FlexOp::Move => d.distance = Dim::v(10.0),
            _ => {}
        }
        // the faces are taken here, not as a sketch plane or hole placement
        self.selection.clear();
        self.start_feature(FeatureKind::Flex(d));
        if let Some(ed) = &mut self.editor {
            ed.pick = match &ed.feature.kind {
                FeatureKind::Flex(d) if d.faces.is_empty() => Some(PickTarget::Faces),
                FeatureKind::Flex(d) if matches!(d.op, FlexOp::Replace | FlexOp::Mirror) && d.target.is_none() => Some(PickTarget::Plane),
                _ => None,
            };
        }
        self.prompt_pick();
    }

    /// Text and value label for Analytisch ändern.
    pub fn flex_modify_info(&self, refs: &[crate::kernel::topology::FaceRef]) -> (String, &'static str) {
        let Some(t) = self.context.as_ref().map(|c| c.topo.clone()) else { return ("".into(), "Wert") };
        let Ok(set) = flex::find_faces(&t, refs) else { return ("Eine ebene oder zylindrische Fläche wählen.".into(), "Wert") };
        let f = set[0];
        if t.faces[f].planar {
            (format!("Ebene, Abstand vom Ursprung {} mm", fmt_num(t.faces[f].offset, 3)), "Neuer Abstand")
        } else if let Some((_, _, r)) = t.surface_axis(f) {
            (format!("Zylinder, Radius {} mm", fmt_num(r, 3)), "Neuer Radius")
        } else {
            ("Freiformfläche – nicht analytisch".into(), "Wert")
        }
    }

    /// Muster: finds the copies of the selected faces; without any, a new pattern is made.
    pub fn flex_find_pattern(&mut self) {
        if !self.flex_ready() {
            return;
        }
        let set = self.sel_faces();
        if set.is_empty() {
            self.say("Muster: zuerst die Flächen eines Elements wählen (z. B. mit Insel).", MsgKind::Prompt);
            return;
        }
        let t = self.result.topo.clone();
        let (moves, faces) = flex::find_pattern(&t, &set);
        if moves.is_empty() {
            self.say("Kein Muster dieser Flächen gefunden – ein neues Muster wird erstellt.", MsgKind::Info);
            self.flex_start(FlexOp::Pattern);
            return;
        }
        self.select_faces(&faces);
        let step = moves[0].length();
        self.say(format!("Muster erkannt: {} Elemente, kleinster Abstand {} mm. Alle sind gewählt.", moves.len() + 1, fmt_num(step, 3)), MsgKind::Success);
    }

    /// Symmetrie: the datum or centre plane the selected faces are mirrored about.
    pub fn flex_find_symmetry(&mut self) {
        if !self.flex_ready() {
            return;
        }
        let set = self.sel_faces();
        if set.is_empty() {
            self.say("Symmetrie: zuerst Flächen wählen.", MsgKind::Prompt);
            return;
        }
        let r = &self.result;
        let c = r.topo.bbox.center();
        let mut planes: Vec<(V3, f64, String)> = r.planes.iter().map(|p| (p.frame.z(), p.frame.z().dot(p.frame.origin), p.name.clone())).collect();
        for (n, name) in [(V3::X, "Mittelebene X"), (V3::Y, "Mittelebene Y"), (V3::Z, "Mittelebene Z")] {
            planes.push((n, n.dot(c), name.to_string()));
        }
        let t = r.topo.clone();
        let pl: Vec<(V3, f64)> = planes.iter().map(|p| (p.0, p.1)).collect();
        match flex::find_symmetry(&t, &set, &pl) {
            Some((k, faces)) => {
                let name = planes[k].2.clone();
                self.select_faces(&faces);
                self.say(format!("Symmetrie zu {} erkannt: {} Flächen gewählt.", name, faces.len()), MsgKind::Success);
            }
            None => self.say("Keine Symmetrie zu einer Bezugsebene oder Mittelebene gefunden.", MsgKind::Warning),
        }
    }

    /// Rundungen / Fasen erkennen: every face made by a round (chamfer) feature, and for imported
    /// geometry curved faces joined tangentially on two sides (rounds).
    pub fn flex_find_blends(&mut self, chamfers: bool) {
        if !self.flex_ready() {
            return;
        }
        let r = &self.result;
        let t = r.topo.clone();
        let adj = flex::adjacency(&t);
        let mut faces = vec![];
        for f in 0..t.faces.len() {
            let owner = r.tag_owner.get(&t.face_tag(f)).and_then(|id| self.data.feature(*id)).map(|x| &x.kind);
            let hit = match owner {
                Some(FeatureKind::Round(_)) => !chamfers,
                Some(FeatureKind::Chamfer(_)) => chamfers,
                _ if !chamfers && !t.faces[f].planar => adj.nbrs[f].iter().filter(|&&g| adj.join(f, g) == Some(flex::Join::Tangent)).count() >= 2,
                _ => false,
            };
            if hit {
                faces.push(f);
            }
        }
        let what = if chamfers { "Fasen" } else { "Rundungen" };
        if faces.is_empty() {
            self.say(format!("Keine {} gefunden.", what), MsgKind::Info);
            return;
        }
        self.select_faces(&faces);
        self.say(format!("{} erkannt: {} Flächen gewählt.", what, faces.len()), MsgKind::Success);
    }

    /// The feature behind the selected face (or the selected tree feature).
    fn flex_owner(&self) -> Option<u64> {
        // a face clicked in the model wins over what is still selected in the tree
        self.selection.iter().find_map(|p| self.owner(*p)).filter(|id| self.data.feature(*id).is_some()).or_else(|| self.tree_selection.first().copied())
    }

    pub fn flex_edit(&mut self, dims: bool) {
        if !self.flex_ready() {
            return;
        }
        match self.flex_owner() {
            Some(id) if dims => self.start_edit_dims(id),
            Some(id) => self.edit_feature(id),
            None => self.say("Eine Fläche oder ein KE wählen, dessen Definition bearbeitet werden soll.", MsgKind::Prompt),
        }
    }

    /// Rundung bearbeiten: the round feature of the selected face; an imported round's radius.
    pub fn flex_edit_round(&mut self) {
        if !self.flex_ready() {
            return;
        }
        let owner = self.flex_owner();
        match owner.and_then(|id| self.data.feature(id)).map(|f| (f.id, matches!(f.kind, FeatureKind::Round(_) | FeatureKind::Chamfer(_)))) {
            Some((id, true)) => self.edit_feature(id),
            _ => match self.sel_faces().first() {
                Some(&f) if !self.result.topo.faces[f].planar => self.flex_start(FlexOp::Modify),
                _ => self.say("Eine Rundungsfläche wählen.", MsgKind::Prompt),
            },
        }
    }

    /// Neu befestigen: a quilt chosen in the tree is joined to the solid.
    pub fn flex_attach(&mut self) {
        if !self.flex_ready() {
            return;
        }
        use crate::model::features::SurfOp;
        let quilts: Vec<u64> = self.data.features.iter().filter(|f| matches!(&f.kind, FeatureKind::Surface(s) if s.op.makes_quilt())).map(|f| f.id).collect();
        if quilts.is_empty() {
            self.say("Neu befestigen: das Teil hat keine Sammelfläche, die befestigt werden kann.", MsgKind::Warning);
            return;
        }
        if !self.tree_selection.iter().any(|id| quilts.contains(id)) {
            // the newest quilt when none is chosen
            self.tree_selection = vec![*quilts.last().unwrap()];
        }
        self.start_feature(FeatureKind::new_surface(SurfOp::Solidify));
    }

    pub fn flex_ribbon(&mut self, ui: &mut egui::Ui) {
        let free = !self.busy() && !self.in_asm();
        group(ui, "Formflächenauswahl", |ui| {
            for (label, cut, all, tip) in [
                ("Insel", false, false, "Die Ausprägung der gewählten Fläche wählen (Fläche, Wände, Rundungen)"),
                ("Inseln", false, true, "Die Ausprägung mit allem, was darauf sitzt"),
                ("Materialschnitt", true, false, "Die Vertiefung oder Bohrung der gewählten Fläche wählen"),
                ("Materialschnitte", true, true, "Den Materialschnitt mit allem, was darin liegt"),
            ] {
                if large(ui, Icon::Islands, label, free, false).on_hover_text(tip).clicked() {
                    self.flex_shape(cut, all);
                }
            }
        });
        group(ui, "Suchen", |ui| {
            stack(ui, |ui| {
                if tiny(ui, Icon::Search, "Geometrieregel: Flächen wie die gewählte wählen (koplanar, parallel, Radius, koaxial)", free, self.creo.flexui.rule.is_some(), false).clicked() {
                    self.open_rule_dialog();
                }
                if tiny(ui, Icon::Search, "Suchen: Such-Tool", true, self.creo.search.is_some(), false).clicked() {
                    self.creo.search = if self.creo.search.is_some() { None } else { Some("*".into()) };
                }
            });
        });
        group(ui, "Transformieren", |ui| {
            let (top, bot) = split(ui, Icon::FlexMove, "Verschieben", free, false);
            if top.on_hover_text("Flächen verschieben – die Nachbarflächen folgen").clicked() {
                self.flex_start(FlexOp::Move);
            }
            drop_menu(ui, "flex_move", &bot, |ui| {
                if menu_item(ui, Icon::FlexMove, "Verschieben", true) {
                    self.flex_start(FlexOp::Move);
                }
                if menu_item(ui, Icon::PrRotate, "Drehen", true) {
                    self.flex_start(FlexOp::Move);
                    self.update_editor(|f| {
                        if let FeatureKind::Flex(d) = &mut f.kind {
                            d.distance = Dim::v(0.0);
                            d.rot_axis = Some(FlexDir::Normal);
                            d.angle = Dim::v(15.0);
                        }
                    });
                }
            });
            if large(ui, Icon::FlexOffset, "Versatz", free, false).on_hover_text("Flächen um einen Abstand versetzen").clicked() {
                self.flex_start(FlexOp::Offset);
            }
            if large(ui, Icon::FlexModify, "Analytische\nGeometrie ändern", free, false).on_hover_text("Lage einer Ebene oder Radius eines Zylinders ändern").clicked() {
                self.flex_start(FlexOp::Modify);
            }
            stack(ui, |ui| {
                if tiny(ui, Icon::FlexSymmetry, "Spiegeln: gewählte Insel / Materialschnitt gespiegelt kopieren", free, false, false).clicked() {
                    self.flex_start(FlexOp::Mirror);
                }
                if tiny(ui, Icon::MoRemove, "Entfernen: Flächen entfernen, die Nachbarn schließen die Lücke", free, false, false).clicked() {
                    self.flex_start(FlexOp::Remove);
                }
                if tiny(ui, Icon::FlexRounds, "Rundung bearbeiten: Radius der gewählten Rundung ändern", free, false, false).clicked() {
                    self.flex_edit_round();
                }
            });
            stack(ui, |ui| {
                if tiny(ui, Icon::Solidify, "Neu befestigen: eine Sammelfläche mit dem Körper verbinden", free, false, false).clicked() {
                    self.flex_attach();
                }
                if tiny(ui, Icon::FlexOffset, "Formfläche ersetzen: ebene Flächen auf eine Bezugsebene / Fläche legen", free, false, false).clicked() {
                    self.flex_start(FlexOp::Replace);
                }
            });
        });
        group(ui, "Erkennung", |ui| {
            if large(ui, Icon::Pattern, "Muster", free, false).on_hover_text("Kopien der gewählten Flächen erkennen (sonst ein Muster erstellen)").clicked() {
                self.flex_find_pattern();
            }
            if large(ui, Icon::FlexSymmetry, "Symmetrie", free, false).on_hover_text("Das Spiegelbild der gewählten Flächen erkennen").clicked() {
                self.flex_find_symmetry();
            }
            let (top, bot) = split(ui, Icon::FlexRounds, "Rundungen/\nFasen", free, false);
            if top.on_hover_text("Alle Rundungen erkennen und wählen").clicked() {
                self.flex_find_blends(false);
            }
            drop_menu(ui, "flex_blends", &bot, |ui| {
                if menu_item(ui, Icon::FlexRounds, "Rundungen erkennen", true) {
                    self.flex_find_blends(false);
                }
                if menu_item(ui, Icon::Chamfer, "Fasen erkennen", true) {
                    self.flex_find_blends(true);
                }
            });
        });
        group(ui, "KEs editieren", |ui| {
            stack(ui, |ui| {
                if tiny(ui, Icon::EditDef, "Editieren: Definition des KE der gewählten Fläche", free, false, false).clicked() {
                    self.flex_edit(false);
                }
                if tiny(ui, Icon::EditDims, "Bemaßungen des KE der gewählten Fläche ändern", free, false, false).clicked() {
                    self.flex_edit(true);
                }
            });
        });
    }
}
