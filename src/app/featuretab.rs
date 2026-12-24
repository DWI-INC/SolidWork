//! Contextual feature tabs (Creo dashboards), their slide-down panels, and the dialog boxes
//! used for datum features and sketch setup.

use super::icons::{self, Icon};
use super::ribbon::{icon_button, large, menu_entry, menu_spacing, small, stack, theme::*, RIB_H};
use super::*;
use crate::model::expr::Vars;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Response, RichText, Sense, Stroke, StrokeKind};

enum Act {
    None,
    Pick(PickTarget),
    /// end the current reference selection
    PickOff,
    Sketch(Slot),
    SketchDialog,
    Ok,
    Cancel,
}

/// Numeric/expression field with Creo's white box; red text when the expression is invalid.
pub(crate) fn dim_field(ui: &mut egui::Ui, d: &mut Dim, vars: &Vars, width: f32) -> bool {
    let ok = d.eval(vars).is_ok();
    let mut te = egui::TextEdit::singleline(&mut d.0).desired_width(width).font(FontId::proportional(12.5));
    if !ok {
        te = te.text_color(Color32::from_rgb(200, 30, 30));
    }
    let response = ui.add(te).on_hover_text("Wert, Rechnung (z. B. 10-7) oder Beziehung (z. B. W/2 + 5). Mit Enter bestätigen.");
    if ui.is_enabled() && featkeys::take_value_focus(ui.ctx()) {
        featkeys::focus_value(ui.ctx(), &response, d.0.chars().count());
    }
    let calculated = response.lost_focus() && d.calculate();
    response.changed() || calculated
}

/// Creo's dimension box in a dashboard: the value with three decimals and a ▾ list of the values
/// used recently for this dimension.
fn dim_combo(ui: &mut egui::Ui, d: &mut Dim, vars: &Vars, width: f32, key: &str) -> bool {
    let ok = d.eval(vars).is_ok();
    let id = ui.make_persistent_id(("dim_combo", key));
    let recent_id = egui::Id::new(("dim_recent", key));
    let focused = ui.memory(|m| m.has_focus(id));
    let mut text = match d.0.trim().parse::<f64>() {
        Ok(v) if !focused => format!("{:.3}", v),
        _ => d.0.clone(),
    };
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut te = egui::TextEdit::singleline(&mut text).id(id).desired_width(width - 22.0).font(FontId::proportional(13.0));
        if !ok {
            te = te.text_color(Color32::from_rgb(200, 30, 30));
        }
        let r = ui.add(te).on_hover_text("Wert, Rechnung (z. B. 10-7) oder Beziehung (z. B. W/2 + 5). Mit Enter bestätigen.");
        if ui.is_enabled() && featkeys::take_value_focus(ui.ctx()) {
            featkeys::focus_value(ui.ctx(), &r, d.0.chars().count());
        }
        if r.changed() {
            d.0 = text.clone();
            changed = true;
        }
        if r.lost_focus() {
            changed |= d.calculate();
            remember_value(ui.ctx(), recent_id, &d.0);
        }
        let (rect, arrow) = ui.allocate_exact_size(vec2(22.0, r.rect.height().max(22.0)), Sense::click());
        ui.painter().rect_filled(rect, 2.0, if arrow.hovered() { HOVER_BG } else { Color32::WHITE });
        let c = rect.center();
        ui.painter().add(egui::Shape::convex_polygon(vec![c + vec2(-5.0, -2.5), c + vec2(5.0, -2.5), c + vec2(0.0, 3.5)], Color32::from_rgb(60, 66, 74), Stroke::NONE));
        let popup = id.with("popup");
        if arrow.clicked() {
            remember_value(ui.ctx(), recent_id, &d.0);
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        egui::popup_below_widget(ui, popup, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(width - 10.0);
            let list: Vec<String> = ui.ctx().data(|m| m.get_temp::<Vec<String>>(recent_id)).unwrap_or_default();
            for v in list {
                let shown = v.trim().parse::<f64>().map(|x| format!("{:.3}", x)).unwrap_or_else(|_| v.clone());
                if ui.selectable_label(v == d.0, shown).clicked() {
                    d.0 = v.clone();
                    changed = true;
                }
            }
        });
    });
    changed
}

fn remember_value(ctx: &egui::Context, id: egui::Id, v: &str) {
    if v.trim().is_empty() {
        return;
    }
    ctx.data_mut(|m| {
        let list = m.get_temp_mut_or_default::<Vec<String>>(id);
        list.retain(|x| x != v);
        list.insert(0, v.to_string());
        list.truncate(8);
    });
}

/// The tool's own icon at the left end of a Creo dashboard.
fn tool_icon(ui: &mut egui::Ui, icon: Icon) {
    let (rect, _) = ui.allocate_exact_size(vec2(64.0, RIB_H + 20.0), Sense::hover());
    icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.center().x, rect.top() + 56.0), vec2(44.0, 44.0)), icon, true);
    ui.painter().line_segment([pos2(rect.right() - 2.0, rect.top() + 6.0), pos2(rect.right() - 2.0, rect.bottom() - 4.0)], Stroke::new(1.0_f32, SEP));
}

/// Reference collector: white box, light green when active (waiting for a selection), as in Creo.
pub(crate) fn collector(ui: &mut egui::Ui, text: &str, active: bool, width: f32) -> Response {
    collector_req(ui, text, active, false, width)
}

/// Collector that also marks a missing required reference with Creo's red dot.
pub(crate) fn collector_req(ui: &mut egui::Ui, text: &str, active: bool, missing: bool, width: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    let (bg, border) = if active { (super::themes::tint(Color32::from_rgb(230, 248, 212)), super::themes::tint(Color32::from_rgb(150, 205, 120))) } else { (Color32::WHITE, BORDER) };
    ui.painter().rect_filled(rect, 2.0, bg);
    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0_f32, if resp.hovered() { SEL_BORDER } else { border }), StrokeKind::Inside);
    let mut x = rect.left() + 6.0;
    if missing {
        ui.painter().circle_filled(pos2(x + 5.0, rect.center().y), 5.0, Color32::from_rgb(222, 34, 34));
        x += 15.0;
    }
    let col = if missing {
        TEXT
    } else if text.ends_with("wählen") || text.ends_with("(optional)") || text.starts_with("•") {
        Color32::from_rgb(120, 126, 134)
    } else {
        TEXT
    };
    let shown = if text.chars().count() > 34 { format!("{}…", text.chars().take(33).collect::<String>()) } else { text.to_string() };
    ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, shown, FontId::proportional(13.0), col);
    resp.on_hover_text("Klicken, dann im Grafikfenster oder im Modellbaum wählen")
}

/// Dashboard group as in Creo 10: bold title on top, controls below, separator on the right.
pub(crate) fn group<R>(ui: &mut egui::Ui, title: &str, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let out = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
        let font = FontId::proportional(13.0);
        let tw = ui.fonts(|fo| fo.layout_no_wrap(title.to_string(), font.clone(), TEXT).size().x);
        let (tr, _) = ui.allocate_exact_size(vec2(tw + 12.0, 20.0), Sense::hover());
        let tp = pos2(tr.left() + 6.0, tr.center().y + 1.0);
        ui.painter().text(tp, Align2::LEFT_CENTER, title, font.clone(), TEXT);
        ui.painter().text(tp + vec2(0.45, 0.0), Align2::LEFT_CENTER, title, font, TEXT);
        ui.horizontal(|ui| {
            ui.set_min_height(RIB_H);
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space(3.0);
            let r = f(ui);
            ui.add_space(3.0);
            r
        })
        .inner
    });
    let (sep, _) = ui.allocate_exact_size(vec2(5.0, RIB_H + 20.0), Sense::hover());
    ui.painter().line_segment([pos2(sep.center().x, sep.top() + 6.0), pos2(sep.center().x, sep.bottom() - 4.0)], Stroke::new(1.0_f32, SEP));
    out.inner
}

/// Section heading with a rule to the right ("Skizzierebene ————").
fn section_rule(ui: &mut egui::Ui, title: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(13.0).color(TEXT));
        let r = ui.available_rect_before_wrap();
        ui.painter().line_segment([pos2(r.left() + 4.0, r.center().y + 1.0), pos2(r.right() - 4.0, r.center().y + 1.0)], Stroke::new(1.0_f32, SEP));
    });
}

/// Default sketch orientation reference of a sketch frame: the standard datum plane facing right
/// (else up), as Creo proposes it in the Skizze dialog.
fn default_orientation(r: &crate::model::regen::RegenResult, frame: &Frame) -> Option<(String, &'static str)> {
    for (dir, label) in [(frame.x, "Rechts"), (frame.y, "Oben")] {
        if let Some(p) = r.planes.iter().filter(|p| [RIGHT_ID, TOP_ID, FRONT_ID].contains(&p.id)).find(|p| p.frame.z().dot(dir).abs() > 0.999) {
            return Some((p.name.clone(), label));
        }
    }
    None
}

pub(crate) fn labeled<R>(ui: &mut egui::Ui, label: &str, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(11.5).color(LABEL));
        f(ui)
    })
    .inner
}

/// Icon button with a ▾ that opens a menu of (icon, label, value) options.
pub(crate) fn option_menu<T: Copy + PartialEq>(ui: &mut egui::Ui, key: &str, value: &mut T, opts: &[(T, Icon, &str)]) -> bool {
    let cur = opts.iter().find(|o| o.0 == *value).copied().unwrap_or(opts[0]);
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 26.0), Sense::click());
    super::ribbon::button_bg(ui, rect, &resp, true, false);
    icons::paint(ui.painter(), Rect::from_center_size(rect.left_center() + vec2(13.0, 0.0), vec2(20.0, 20.0)), cur.1, true);
    ui.painter().text(rect.right_center() - vec2(8.0, 0.0), Align2::CENTER_CENTER, "▾", FontId::proportional(11.0), TEXT);
    let resp = resp.on_hover_text(cur.2);
    let id = ui.id().with(key);
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let mut changed = false;
    egui::popup_below_widget(ui, id, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        menu_spacing(ui);
        for (v, ic, n) in opts {
            if menu_entry(ui, *ic, n, true, *v == *value).clicked() {
                *value = *v;
                changed = true;
            }
        }
    });
    changed
}

fn toggle_small(ui: &mut egui::Ui, icon: Icon, label: &str, value: &mut bool) -> bool {
    let mut r = small(ui, icon, label, true, *value);
    if let Some(a) = featkeys::act_of_icon(icon) {
        r = r.on_hover_text(navinput::tip(ui.ctx(), label, a));
    }
    if r.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

/// Creo's name of a referenced edge: "Kante:F12(FASE_1)", after the feature whose surfaces
/// form it.
fn edge_name(r: &crate::model::regen::RegenResult, data: &ModelData, e: &EdgeRef) -> String {
    let t = &r.topo;
    let owner = t.match_chain(e).and_then(|ci| {
        let c = &t.chains[ci];
        let find = |p: V3| t.positions.iter().position(|q| (*q - p).length() < 1e-9);
        let (a, b) = (find(c.points[0])?, find(c.points[1])?);
        let pi = t.polys.iter().position(|poly| (0..poly.len()).any(|k| {
            let (x, y) = (poly[k], poly[(k + 1) % poly.len()]);
            (x == a && y == b) || (x == b && y == a)
        }))?;
        r.tag_owner.get(&t.tags[pi]).copied()
    });
    match owner.and_then(|id| data.feature(id)) {
        Some(f) => format!("Kante:F{}({})", f.id, f.name.to_uppercase().replace(' ', "_")),
        None => format!("Kante ({}, {}, {})", fmt_num(e.m.x, 1), fmt_num(e.m.y, 1), fmt_num(e.m.z, 1)),
    }
}

/// Creo's reference collector of a set (light green while picking) with its "Details..."
/// button, which opens the list of references.
fn edge_references(ui: &mut egui::Ui, edges: &mut Vec<EdgeRef>, names: &[String], active: bool, key: &str) -> bool {
    let mut remove = None;
    let mut clicked = false;
    egui::Frame::NONE.fill(if active { super::themes::tint(Color32::from_rgb(235, 252, 219)) } else { Color32::WHITE }).stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(6.0).show(ui, |ui| {
        ui.set_min_size(vec2(290.0, 80.0));
        if edges.is_empty() {
            clicked |= ui.add(egui::Label::new("Keine Elemente").sense(Sense::click())).clicked();
        }
        for (i, _) in edges.iter().enumerate() {
            let name = names.get(i).cloned().unwrap_or_default();
            let r = ui.add(egui::Label::new(name).sense(Sense::click()));
            clicked |= r.clicked();
            r.context_menu(|ui| {
                if ui.button("Entfernen").clicked() {
                    remove = Some(i);
                    ui.close_menu();
                }
            });
        }
        clicked |= ui.allocate_response(vec2(290.0, (80.0 - ui.min_rect().height()).max(16.0)), Sense::click()).clicked();
    });
    let id = egui::Id::new(("ref_details", key));
    ui.horizontal(|ui| {
        ui.add_space(ui.available_width() - 104.0);
        if ui.add(egui::Button::new("Details...").min_size(vec2(100.0, 28.0))).clicked() {
            ui.ctx().data_mut(|m| m.insert_temp(id, true));
        }
    });
    if ui.ctx().data(|m| m.get_temp::<bool>(id)).unwrap_or(false) {
        let mut open = true;
        let mut ok = false;
        open &= dlgkit::Dlg::new(id.with("win"), "Ketten").width(340.0).show(&ui.ctx().clone(), |ui| {
            ui.label(RichText::new("Referenzen").strong());
            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(320.0);
                ui.set_min_height(120.0);
                for (i, e) in edges.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}   {}", i + 1, names.get(i).cloned().unwrap_or_default()));
                        ui.label(RichText::new(format!("({}, {}, {})", fmt_num(e.m.x, 1), fmt_num(e.m.y, 1), fmt_num(e.m.z, 1))).size(11.0).color(LABEL));
                    });
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Hinzufügen").clicked() {
                    clicked = true;
                }
                if ui.add_enabled(!edges.is_empty(), egui::Button::new("Entfernen")).on_hover_text("Die letzte Referenz entfernen").clicked() {
                    remove = Some(edges.len() - 1);
                }
                if ui.add_enabled(!edges.is_empty(), egui::Button::new("Alle entfernen")).clicked() {
                    remove = Some(usize::MAX);
                }
            });
            ok = dlgkit::footer(ui, &[], &[("OK", true)]).is_some();
        });
        if !open || ok {
            ui.ctx().data_mut(|m| m.insert_temp(id, false));
        }
    }
    match remove {
        Some(usize::MAX) => edges.clear(),
        Some(i) => {
            edges.remove(i);
        }
        None => {}
    }
    clicked
}

/// Creo's "Bemaßungsschema" list of a chamfer.
fn chamfer_scheme_combo(ui: &mut egui::Ui, id: &str, set: &mut ChamferSet, width: f32) -> bool {
    let mut changed = false;
    dlgkit::list(id).width(width).selected_text(set.kind.label()).show_ui(ui, |ui| {
        for k in ChamferKind::ALL {
            changed |= ui.selectable_value(&mut set.kind, k, k.label()).changed();
        }
    });
    changed
}

/// Creo's cross-section list of a round ("Kreisförmig", "Konisch", ...); SolidWork's curvature-
/// continuous corner shapes follow under a rule.
fn round_section_combo(ui: &mut egui::Ui, id: &str, set: &mut RoundSet, width: f32) -> bool {
    use crate::kernel::corner::CornerShape;
    let text = if set.section == RoundSection::Circular && set.shape != CornerShape::Circular { set.shape.label() } else { set.section.label() };
    let before = (set.section, set.shape);
    dlgkit::list(id).width(width).selected_text(text).show_ui(ui, |ui| {
        for sec in RoundSection::ALL {
            if ui.selectable_label(set.section == sec && (sec != RoundSection::Circular || set.shape == CornerShape::Circular), sec.label()).clicked() {
                set.section = sec;
                set.shape = CornerShape::Circular;
            }
        }
        ui.separator();
        for sh in CornerShape::SMOOTH {
            if ui.selectable_label(set.section == RoundSection::Circular && set.shape == sh, sh.label()).on_hover_text(sh.tip()).clicked() {
                set.section = RoundSection::Circular;
                set.shape = sh;
            }
        }
    });
    (set.section, set.shape) != before
}

impl App {
    fn ed_vars(&self) -> Vars {
        self.preview.as_ref().map(|p| p.vars.clone()).unwrap_or_else(|| self.result.vars.clone())
    }

    pub(super) fn uses_dialog(k: &FeatureKind) -> bool {
        matches!(
            k,
            FeatureKind::DatumPlane(_) | FeatureKind::DatumAxis(_) | FeatureKind::DatumPoint(_) | FeatureKind::Sketch(_) | FeatureKind::DatumCsys(_) | FeatureKind::Curve(_)
        )
    }

    pub fn panels_for(k: &FeatureKind) -> &'static [&'static str] {
        match k {
            FeatureKind::Extrude(_) | FeatureKind::Revolve(_) => &["Platzierung", "Optionen", "Körperoptionen", "Eigenschaften"],
            FeatureKind::Sweep(_) => &["Referenzen", "Eigenschaften"],
            FeatureKind::Blend(_) => &["Schnitte", "Optionen", "Eigenschaften"],
            FeatureKind::Hole(_) => &["Platzierung", "Form", "Notiz", "Körperoptionen", "Eigenschaften"],
            FeatureKind::Chamfer(d) if d.corner => &["Sätze", "Eigenschaften"],
            FeatureKind::Round(_) | FeatureKind::Chamfer(_) => &["Sätze", "Übergänge", "Stücke", "Optionen", "Eigenschaften"],
            FeatureKind::Shell(_) | FeatureKind::Draft(_) | FeatureKind::Mirror(_) => &["Referenzen", "Eigenschaften"],
            FeatureKind::Pattern(_) => &["Referenzen", "Optionen", "Eigenschaften"],
            FeatureKind::Rib(_) | FeatureKind::Thread(_) => &["Referenzen", "Eigenschaften"],
            FeatureKind::Helix(_) => &["Referenzen", "Optionen", "Eigenschaften"],
            _ => &[],
        }
    }

    /// A required reference of this panel is still missing (Creo shows the panel tab in red).
    fn panel_incomplete(k: &FeatureKind, panel: &str) -> bool {
        match (panel, k) {
            ("Platzierung", FeatureKind::Extrude(d)) => d.sketch.is_empty(),
            ("Platzierung", FeatureKind::Revolve(d)) => d.sketch.is_empty(),
            ("Platzierung", FeatureKind::Hole(d)) => {
                d.plane.is_none()
                    || match d.placement {
                        HolePlacement::Linear => false,
                        HolePlacement::Radial | HolePlacement::Diameter | HolePlacement::Coaxial => d.axis_ref.is_none(),
                        HolePlacement::OnPoint => d.point_ref.is_none(),
                    }
            }
            _ => false,
        }
    }

    /// The contextual ribbon of the feature being created or redefined.
    pub fn feature_ribbon(&mut self, ui: &mut egui::Ui) {
        let Some(ed) = self.editor.clone() else { return };
        if Self::uses_dialog(&ed.feature.kind) {
            ui.label(RichText::new("  Das Dialogfenster ausfüllen, um den Bezug zu definieren.").color(LABEL));
            return;
        }
        let vars = self.ed_vars();
        let mut f = ed.feature.clone();
        let mut changed = false;
        let mut act = Act::None;
        // Flexible Modellierung: grow the chosen faces to their island (false) / cut (true)
        let mut flex_grow: Option<bool> = None;
        let pick = ed.pick;
        let pn = |s: &App, r: &Option<PlaneRef>| s.plane_name(r);
        // what surface and body features can refer to: earlier quilts, curves and bodies
        let before: Vec<&Feature> = self.data.features.iter().take(ed.index.min(self.data.features.len())).filter(|x| x.id != f.id && !x.suppressed).collect();
        let quilts: Vec<(u64, String)> = before.iter().filter(|x| matches!(&x.kind, FeatureKind::Surface(s) if s.op.makes_quilt())).map(|x| (x.id, x.name.clone())).collect();
        let curves: Vec<(u64, String)> = before
            .iter()
            .filter(|x| {
                matches!(&x.kind, FeatureKind::Sketch(_) | FeatureKind::Curve(_))
                    || matches!(&x.kind, FeatureKind::Surface(s) if matches!(s.op, SurfOp::Intersect | SurfOp::Project))
            })
            .map(|x| (x.id, x.name.clone()))
            .collect();
        let bodies: Vec<(u64, String)> = std::iter::once((0, "Körper 1".to_string()))
            .chain(before.iter().filter(|x| matches!(&x.kind, FeatureKind::Body(b) if matches!(b.op, BodyOp::New | BodyOp::Split))).map(|x| (x.id, x.name.clone())))
            .collect();
        let left = ui.available_width();
        ui.allocate_ui_with_layout(vec2(left, super::ribbon::RIB_H + 22.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let paused = ed.paused;
            ui.scope(|ui| {
            if paused {
                // Pause: the tool waits; only the controls on the right stay live
                ui.disable();
            }
            match &mut f.kind {
                FeatureKind::Surface(d) => {
                    let op = d.op;
                    let pick_list = |ui: &mut egui::Ui, id: &str, title: &str, cands: &[(u64, String)], sel: &mut Vec<u64>| -> bool {
                        let mut ch = false;
                        let text = if sel.is_empty() { format!("{} wählen", title) } else { format!("{} gewählt", sel.len()) };
                        dlgkit::list(id).width(170.0).selected_text(text).show_ui(ui, |ui| {
                            if cands.is_empty() {
                                ui.label(RichText::new("Keine vorhanden").color(DIM_TEXT));
                            }
                            for (cid, name) in cands {
                                let mut on = sel.contains(cid);
                                if dlgkit::check(ui, &mut on, name).changed() {
                                    if on {
                                        sel.push(*cid);
                                    } else {
                                        sel.retain(|x| x != cid);
                                    }
                                    ch = true;
                                }
                            }
                        });
                        ch
                    };
                    group(ui, "Referenzen", |ui| {
                        stack(ui, |ui| {
                            if matches!(
                                op,
                                SurfOp::Offset
                                    | SurfOp::Thicken
                                    | SurfOp::Solidify
                                    | SurfOp::Merge
                                    | SurfOp::Trim
                                    | SurfOp::Split
                                    | SurfOp::Extend
                                    | SurfOp::Replace
                                    | SurfOp::Intersect
                            ) {
                                labeled(ui, "Sammelfläche", |ui| {
                                    changed |= pick_list(ui, "sf_in", "Sammelfläche", &quilts, &mut d.inputs);
                                });
                            }
                            if op == SurfOp::Boundary {
                                labeled(ui, "Randkurven", |ui| {
                                    changed |= pick_list(ui, "sf_curves", "2 oder 4 Kurven", &curves, &mut d.inputs);
                                });
                            }
                            if matches!(op, SurfOp::Offset | SurfOp::Copy | SurfOp::Replace | SurfOp::Remove) {
                                labeled(ui, "Flächen", |ui| {
                                    if collector(
                                        ui,
                                        &if d.faces.is_empty() { "Flächen wählen".to_string() } else { format!("{} Fläche(n)", d.faces.len()) },
                                        pick == Some(PickTarget::Faces),
                                        170.0,
                                    )
                                    .clicked()
                                    {
                                        act = Act::Pick(PickTarget::Faces);
                                    }
                                });
                            }
                            if matches!(op, SurfOp::Trim | SurfOp::Split | SurfOp::Intersect | SurfOp::Style | SurfOp::Freestyle) {
                                labeled(ui, "Ebene", |ui| {
                                    if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::Plane), 170.0).clicked() {
                                        act = Act::Pick(PickTarget::Plane);
                                    }
                                });
                            }
                            if op.needs_sketch() {
                                labeled(ui, "Skizzierebene", |ui| {
                                    if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::SketchPlane), 170.0).clicked() {
                                        act = Act::Pick(PickTarget::SketchPlane);
                                    }
                                });
                            }
                        });
                    });
                    if op.needs_sketch() {
                        group(ui, "Skizze", |ui| {
                            let tip = if op == SurfOp::Fill {
                                "Geschlossene Konturen skizzieren — sie werden zur ebenen Fläche"
                            } else {
                                "Kurven skizzieren, die auf das Modell projiziert werden"
                            };
                            if large(ui, Icon::Sketch, if d.sketch.is_empty() { "Definieren" } else { "Skizze\neditieren" }, d.plane.is_some(), false).on_hover_text(tip).clicked()
                            {
                                act = Act::Sketch(Slot::Main);
                            }
                        });
                    }
                    if matches!(op, SurfOp::Offset | SurfOp::Thicken | SurfOp::Extend | SurfOp::Trim | SurfOp::Split | SurfOp::Solidify) {
                        group(ui, "Optionen", |ui| {
                            stack(ui, |ui| {
                                if matches!(op, SurfOp::Offset | SurfOp::Thicken | SurfOp::Extend) {
                                    let l = match op {
                                        SurfOp::Thicken => "Dicke",
                                        SurfOp::Extend => "Länge",
                                        _ => "Abstand",
                                    };
                                    labeled(ui, l, |ui| {
                                        changed |= dim_field(ui, &mut d.distance, &vars, 60.0);
                                    });
                                }
                                ui.horizontal(|ui| {
                                    if op != SurfOp::Extend && op != SurfOp::Solidify && icon_button(ui, Icon::Flip, "Richtung / Seite umkehren", true, d.flip, 18.0).clicked() {
                                        d.flip = !d.flip;
                                        changed = true;
                                    }
                                    if matches!(op, SurfOp::Thicken | SurfOp::Solidify) {
                                        changed |= dlgkit::check(ui, &mut d.remove, "Material entfernen").changed();
                                    }
                                });
                            });
                        });
                    }
                    if op == SurfOp::Style {
                        group(ui, "Steuerpunkte", |ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label("B");
                                    changed |= ui.add(egui::DragValue::new(&mut d.size[0]).range(1.0..=10000.0)).changed();
                                    ui.label("L");
                                    changed |= ui.add(egui::DragValue::new(&mut d.size[1]).range(1.0..=10000.0)).changed();
                                });
                                d.heights.resize(16, 0.0);
                                for r in 0..4 {
                                    ui.horizontal(|ui| {
                                        for c in 0..4 {
                                            changed |=
                                                ui.add(egui::DragValue::new(&mut d.heights[r * 4 + c]).speed(0.5).max_decimals(1)).on_hover_text("Höhe des Steuerpunkts").changed();
                                        }
                                    });
                                }
                            });
                        });
                    }
                    if op == SurfOp::Freestyle {
                        group(ui, "Form", |ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    for (k, l) in ["B", "L", "H"].iter().enumerate() {
                                        ui.label(*l);
                                        changed |= ui.add(egui::DragValue::new(&mut d.size[k]).range(1.0..=10000.0)).changed();
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Glättung");
                                    changed |= ui.add(egui::Slider::new(&mut d.level, 0..=4)).changed();
                                });
                            });
                        });
                    }
                }
                FeatureKind::Body(d) => {
                    let body_box = |ui: &mut egui::Ui, id: &str, v: &mut u64| -> bool {
                        let mut ch = false;
                        let cur = bodies.iter().find(|b| b.0 == *v).map(|b| b.1.clone()).unwrap_or_else(|| "?".into());
                        dlgkit::list(id).width(150.0).selected_text(cur).show_ui(ui, |ui| {
                            for (bid, n) in &bodies {
                                ch |= ui.selectable_value(v, *bid, n).changed();
                            }
                        });
                        ch
                    };
                    match d.op {
                        BodyOp::New => {
                            group(ui, "Körper", |ui| {
                                ui.label(RichText::new("Ein neuer, leerer Körper.\nNeue KEs kommen in ihn hinein.").size(12.0).color(LABEL));
                            });
                        }
                        BodyOp::Split => {
                            group(ui, "Referenzen", |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Körper", |ui| {
                                        changed |= body_box(ui, "bd_t", &mut d.target);
                                    });
                                    labeled(ui, "Ebene", |ui| {
                                        if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::Plane), 150.0).clicked() {
                                            act = Act::Pick(PickTarget::Plane);
                                        }
                                    });
                                    if icon_button(ui, Icon::Flip, "Seite des neuen Körpers umkehren", true, d.flip, 18.0).clicked() {
                                        d.flip = !d.flip;
                                        changed = true;
                                    }
                                });
                            });
                        }
                        _ => {
                            group(ui, "Operation", |ui| {
                                stack(ui, |ui| {
                                    for (o, n) in [(BodyOp::Union, "Vereinigen"), (BodyOp::Subtract, "Subtrahieren"), (BodyOp::Intersect, "Schnittmenge")] {
                                        if ui.selectable_label(d.op == o, n).clicked() {
                                            d.op = o;
                                            changed = true;
                                        }
                                    }
                                });
                            });
                            group(ui, "Körper", |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Ändern", |ui| {
                                        changed |= body_box(ui, "bd_t", &mut d.target);
                                    });
                                    labeled(ui, "Mit", |ui| {
                                        changed |= body_box(ui, "bd_o", &mut d.tool);
                                    });
                                });
                            });
                        }
                    }
                }
                FeatureKind::Extrude(d) => {
                    // Creo's Extrudieren tab: feature icon, Typ, Tiefe, Einstellungen; the section is
                    // defined from the Platzierung panel or by picking a plane / sketch directly
                    let (ir, _) = ui.allocate_exact_size(vec2(62.0, RIB_H + 20.0), Sense::hover());
                    icons::paint(ui.painter(), Rect::from_center_size(pos2(ir.center().x, ir.top() + 52.0), vec2(40.0, 40.0)), Icon::Extrude, true);
                    let (sep, _) = ui.allocate_exact_size(vec2(5.0, RIB_H + 20.0), Sense::hover());
                    ui.painter().line_segment([pos2(sep.center().x, sep.top() + 6.0), pos2(sep.center().x, sep.bottom() - 4.0)], Stroke::new(1.0_f32, SEP));
                    let has = !d.sketch.is_empty();
                    group(ui, "Typ", |ui| {
                        if large(ui, Icon::Body, "Volumen", has, !d.surface).on_hover_text("Ein Volumen-Profil erzeugen").clicked() && d.surface {
                            d.surface = false;
                            changed = true;
                        }
                        if large(ui, Icon::FillSurf, "Fläche", has, d.surface)
                            .on_hover_text("Eine Sammelfläche erzeugen statt Material hinzuzufügen – auch aus offenen Skizzen")
                            .clicked()
                            && !d.surface
                        {
                            d.surface = true;
                            changed = true;
                        }
                    });
                    group(ui, "Tiefe", |ui| {
                        stack(ui, |ui| {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                changed |= option_menu(
                                    ui,
                                    "depth",
                                    &mut d.depth_type,
                                    &[
                                        (DepthType::Blind, Icon::DepthBlind, "Variabel"),
                                        (DepthType::Symmetric, Icon::DepthSymmetric, "Symmetrisch"),
                                        (DepthType::ToNext, Icon::DepthNext, "Bis zur nächsten"),
                                        (DepthType::ThroughAll, Icon::DepthThrough, "Durch alle"),
                                        (DepthType::ToSelected, Icon::DepthSelected, "Bis zur ausgewählten"),
                                        (DepthType::ThroughUntil, Icon::DepthSelected, "Durch bis"),
                                    ],
                                );
                                match d.depth_type {
                                    DepthType::Blind | DepthType::Symmetric => {
                                        changed |= dim_field(ui, &mut d.depth, &vars, 90.0);
                                    }
                                    DepthType::ToSelected
                                        if collector(ui, &self.end_ref_name(&d.to_ref, d.to_point), pick == Some(PickTarget::DepthRef), 90.0).clicked() => {
                                            act = Act::Pick(PickTarget::DepthRef);
                                        }
                                    DepthType::ThroughUntil
                                        if collector(ui, if d.until_face.is_some() { "1 Fläche" } else { "Fläche wählen" }, pick == Some(PickTarget::UntilFace), 90.0).clicked() => {
                                            act = Act::Pick(PickTarget::UntilFace);
                                        }
                                    _ => {}
                                }
                                if icon_button(ui, Icon::Flip, &navinput::tip(ui.ctx(), "Profil in die andere Richtung der Skizze erzeugen", keymap::Act::InFlip), true, d.flip, 18.0).clicked() {
                                    d.flip = !d.flip;
                                    changed = true;
                                }
                            });
                            ui.add_space(6.0);
                            if small(ui, Icon::Shell, "Geschlossene Enden", d.surface, d.capped)
                                .on_hover_text(if d.surface { "Die Fläche an beiden Enden schließen (geschlossene Sammelfläche)" } else { "Nur für Flächen-Profile" })
                                .clicked()
                                && d.surface
                            {
                                d.capped = !d.capped;
                                changed = true;
                            }
                        });
                    });
                    group(ui, "Einstellungen", |ui| {
                        stack(ui, |ui| {
                            changed |= toggle_small(ui, Icon::RemoveMaterial, "Material entfernen", &mut d.remove);
                            changed |= toggle_small(ui, Icon::Thicken, "Skizze aufdicken", &mut d.thin);
                            if d.thin {
                                ui.horizontal(|ui| {
                                    ui.add_space(22.0);
                                    changed |= dim_field(ui, &mut d.thickness, &vars, 56.0);
                                });
                            }
                        });
                    });
                }
                FeatureKind::Revolve(d) => {
                    group(ui, "Winkel", |ui| {
                        stack(ui, |ui| {
                            ui.horizontal(|ui| {
                                // Variabel / Symmetrisch / Bis ausgewählt (an end plane through the
                                // axis or a datum point)
                                let sel_id = egui::Id::new(("rev_to_sel", ed.feature.id));
                                let sel_flag = ui.ctx().data(|m| m.get_temp::<bool>(sel_id)).unwrap_or(false);
                                let has_sel = d.to_ref.is_some() || d.to_point.is_some();
                                let mut mode: u8 = if has_sel || sel_flag { 2 } else if d.symmetric { 1 } else { 0 };
                                if option_menu(ui, "revang", &mut mode, &[(0u8, Icon::DepthBlind, "Variabel"), (1u8, Icon::DepthSymmetric, "Symmetrisch"), (2u8, Icon::DepthSelected, "Bis ausgewählt")]) {
                                    d.symmetric = mode == 1;
                                    if mode != 2 {
                                        d.to_ref = None;
                                        d.to_point = None;
                                    } else {
                                        act = Act::Pick(PickTarget::DepthRef);
                                    }
                                    ui.ctx().data_mut(|m| m.insert_temp(sel_id, mode == 2));
                                    changed = true;
                                }
                                if mode == 2 {
                                    if collector(ui, &self.end_ref_name(&d.to_ref, d.to_point), pick == Some(PickTarget::DepthRef), 90.0)
                                        .on_hover_text("Eine Ebene oder ebene Fläche durch die Drehachse oder einen Bezugspunkt wählen")
                                        .clicked()
                                    {
                                        act = Act::Pick(PickTarget::DepthRef);
                                    }
                                } else {
                                    changed |= dim_field(ui, &mut d.angle, &vars, 62.0);
                                }
                                if let (Some(a2), false) = (&mut d.angle2, d.symmetric) {
                                    ui.label("Seite 2");
                                    changed |= dim_field(ui, a2, &vars, 50.0);
                                }
                                if icon_button(ui, Icon::Flip, &navinput::tip(ui.ctx(), "Winkelrichtung ändern", keymap::Act::InFlip), true, d.flip, 18.0).clicked() {
                                    d.flip = !d.flip;
                                    changed = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Achse:").size(11.0).color(LABEL));
                                let name = if d.axis_edge.is_some() { "Kante".into() } else { d.axis.as_ref().map(|a| self.axis_name(a)).unwrap_or_else(|| "Interne Mittellinie".into()) };
                                if collector(ui, &name, pick == Some(PickTarget::RevolveAxis), 110.0)
                                    .on_hover_text("Eine Achse oder eine gerade/kreisförmige Kante im Modell wählen; ohne Wahl gilt die Mittellinie der Skizze")
                                    .clicked()
                                {
                                    act = Act::Pick(PickTarget::RevolveAxis);
                                }
                                dlgkit::list("revaxis").width(18.0).selected_text("").show_ui(ui, |ui| {
                                    if ui.selectable_label(d.axis.is_none() && d.axis_edge.is_none(), "Interne Mittellinie").clicked() {
                                        d.axis = None;
                                        d.axis_edge = None;
                                        changed = true;
                                    }
                                    let mut opts = vec![AxisRef::WorldX, AxisRef::WorldY, AxisRef::WorldZ];
                                    opts.extend(self.result.axes.iter().filter(|a| a.feature != f.id).map(|a| AxisRef::Axis(a.id)));
                                    for a in opts {
                                        if ui.selectable_label(d.axis == Some(a) && d.axis_edge.is_none(), self.axis_name(&a)).clicked() {
                                            d.axis = Some(a);
                                            d.axis_edge = None;
                                            changed = true;
                                        }
                                    }
                                });
                            });
                        });
                    });
                    group(ui, "Einstellungen", |ui| {
                        stack(ui, |ui| {
                            changed |= toggle_small(ui, Icon::RemoveMaterial, "Material entfernen", &mut d.remove);
                            if !d.surface {
                                changed |= toggle_small(ui, Icon::Thicken, "Dünn", &mut d.thin);
                                if d.thin {
                                    ui.horizontal(|ui| {
                                        ui.add_space(22.0);
                                        changed |= dim_field(ui, &mut d.thickness, &vars, 56.0);
                                        dlgkit::list("revthinside").width(70.0).selected_text(d.thin_side.label()).show_ui(ui, |ui| {
                                            for s in ThinSide::ALL {
                                                if ui.selectable_label(d.thin_side == s, s.label()).clicked() {
                                                    d.thin_side = s;
                                                    changed = true;
                                                }
                                            }
                                        });
                                    });
                                }
                            }
                            changed |= toggle_small(ui, Icon::FillSurf, "Als Fläche", &mut d.surface);
                            if d.surface {
                                changed |= toggle_small(ui, Icon::Shell, "Geschlossene Enden", &mut d.capped);
                            }
                        });
                    });
                    group(ui, "Skizze", |ui| {
                        if large(ui, Icon::Sketch, if d.sketch.is_empty() { "Definieren" } else { "Skizze\neditieren" }, true, false).clicked() {
                            act = Act::Sketch(Slot::Main);
                        }
                    });
                }
                FeatureKind::Sweep(d) => {
                    group(ui, "Leitkurve", |ui| {
                        if large(ui, Icon::Sketch, if d.trajectory.is_empty() { "Leitkurve\nskizzieren" } else { "Leitkurve\neditieren" }, true, false).clicked() {
                            act = Act::Sketch(Slot::Trajectory);
                        }
                    });
                    group(ui, "Schnitt", |ui| {
                        if large(ui, Icon::SkRect, if d.section.is_empty() { "Querschnitt\nskizzieren" } else { "Querschnitt\neditieren" }, !d.trajectory.is_empty(), false)
                            .on_hover_text("Den Zugquerschnitt erzeugen oder editieren")
                            .clicked()
                        {
                            act = Act::Sketch(Slot::Section);
                        }
                        if d.mode == SweepMode::Blend
                            && large(ui, Icon::SkRect, if d.section2.is_empty() { "Querschnitt 2\nskizzieren" } else { "Querschnitt 2\neditieren" }, !d.section.is_empty(), false)
                                .on_hover_text("Den Querschnitt am Ende der Leitkurve skizzieren")
                                .clicked()
                        {
                            act = Act::Sketch(Slot::Blend(1));
                        }
                    });
                    group(ui, "Typ", |ui| {
                        stack(ui, |ui| {
                            for (m, n, tip) in [
                                (SweepMode::Normal, "Zug-KE", "Der Querschnitt folgt der Leitkurve"),
                                (SweepMode::Blend, "Zug-Verbund", "Der Querschnitt geht entlang der Leitkurve in einen zweiten über"),
                                (SweepMode::Volume, "Volumenzug", "Das Werkzeug behält seine Ausrichtung und wird entlang der Leitkurve bewegt"),
                            ] {
                                if ui.selectable_label(d.mode == m, n).on_hover_text(tip).clicked() {
                                    d.mode = m;
                                    changed = true;
                                }
                            }
                        });
                    });
                    group(ui, "Einstellungen", |ui| {
                        stack(ui, |ui| {
                            changed |= toggle_small(ui, Icon::RemoveMaterial, "Material entfernen", &mut d.remove);
                            changed |= toggle_small(ui, Icon::FillSurf, "Als Fläche", &mut d.surface);
                            if d.surface {
                                changed |= toggle_small(ui, Icon::Shell, "Geschlossene Enden", &mut d.capped);
                            }
                        });
                    });
                }
                FeatureKind::Blend(d) => {
                    group(ui, "Schnitte", |ui| {
                        stack(ui, |ui| {
                            for i in 0..d.sections.len().min(3) {
                                if small(ui, Icon::Sketch, &format!("Querschnitt {}", i + 1), true, false).clicked() {
                                    act = Act::Sketch(Slot::Blend(i));
                                }
                            }
                        });
                        if large(ui, Icon::Blend, "Querschnitt\neinfügen", true, false).clicked() {
                            act = Act::Sketch(Slot::Blend(d.sections.len()));
                        }
                    });
                    group(ui, if d.rotational { "Winkel" } else { "Versätze" }, |ui| {
                        stack(ui, |ui| {
                            for i in 0..d.sections.len().saturating_sub(1).min(3) {
                                while d.offsets.len() <= i {
                                    d.offsets.push(Dim::v(if d.rotational { 45.0 } else { 20.0 }));
                                }
                                labeled(ui, &format!("{}→{}", i + 1, i + 2), |ui| {
                                    changed |= dim_field(ui, &mut d.offsets[i], &vars, 56.0);
                                });
                            }
                        });
                    });
                    group(ui, "Einstellungen", |ui| {
                        stack(ui, |ui| {
                            changed |= toggle_small(ui, Icon::RemoveMaterial, "Material entfernen", &mut d.remove);
                            changed |= toggle_small(ui, Icon::Flip, "Richtung umkehren", &mut d.flip);
                            changed |= toggle_small(ui, Icon::FillSurf, "Als Fläche", &mut d.surface);
                            if d.surface {
                                changed |= toggle_small(ui, Icon::Shell, "Geschlossene Enden", &mut d.capped);
                            }
                        });
                    });
                }
                FeatureKind::Hole(d) => {
                    tool_icon(ui, Icon::MoHole);
                    let simple = d.ty != HoleType::Standard;
                    group(ui, "Typ", |ui| {
                        if large(ui, Icon::HoleSimple, "Einfach", true, simple).on_hover_text("Einfache Bohrung mit eigenen Maßen").clicked() && !simple {
                            d.ty = HoleType::Simple;
                            changed = true;
                        }
                        if large(ui, Icon::HoleStandard, "Standard", true, !simple).on_hover_text("Normbohrung (Gewinde- oder Durchgangsloch)").clicked() && simple {
                            d.ty = HoleType::Standard;
                            d.sketched = false;
                            changed = true;
                        }
                    });
                    if simple {
                        // 0 Flach, 1 Bohrloch (drill point, optional sinks), 2 Skizziert
                        let profile = if d.sketched {
                            2
                        } else if d.ty == HoleType::Simple && !d.drill_tip {
                            0
                        } else {
                            1
                        };
                        group(ui, "Profil", |ui| {
                            for (k, icon, label, tip) in [
                                (0, Icon::HoleFlat, "Flach", "Rechteckprofil mit flachem Boden"),
                                (1, Icon::HoleDrillPt, "Bohrloch", "Standardbohrprofil mit Bohrspitze, optional mit Senkung"),
                                (2, Icon::HoleSketched, "Skizziert", "Ein skizziertes Profil um die Mittellinie drehen"),
                            ] {
                                if large(ui, icon, label, true, profile == k).on_hover_text(tip).clicked() && profile != k {
                                    match k {
                                        0 => {
                                            d.sketched = false;
                                            d.drill_tip = false;
                                            d.ty = HoleType::Simple;
                                        }
                                        1 => {
                                            d.sketched = false;
                                            d.drill_tip = true;
                                        }
                                        _ => {
                                            d.sketched = true;
                                            if d.sketch.is_empty() {
                                                act = Act::Sketch(Slot::Main);
                                            }
                                        }
                                    }
                                    changed = true;
                                }
                            }
                            if profile == 1 {
                                stack(ui, |ui| {
                                    let mut cs = d.ty == HoleType::Countersink;
                                    let mut cb = d.ty == HoleType::Counterbore;
                                    if toggle_small(ui, Icon::HoleCsink, "Kegelsenkung", &mut cs) {
                                        d.ty = if cs { HoleType::Countersink } else { HoleType::Simple };
                                        changed = true;
                                    }
                                    if toggle_small(ui, Icon::HoleCbore, "Zylindersenkung", &mut cb) {
                                        d.ty = if cb { HoleType::Counterbore } else { HoleType::Simple };
                                        changed = true;
                                    }
                                });
                            }
                            if profile == 2 {
                                stack(ui, |ui| {
                                    if small(ui, Icon::Sketch, if d.sketch.is_empty() { "Skizze..." } else { "Skizze editieren..." }, true, false).clicked() {
                                        act = Act::Sketch(Slot::Main);
                                    }
                                });
                            }
                        });
                    } else {
                        group(ui, "Gewinde", |ui| {
                            stack(ui, |ui| {
                                ui.horizontal(|ui| {
                                    dlgkit::list("thstd")
                                        .width(56.0)
                                        .selected_text(match d.standard {
                                            ThreadStd::Iso => "ISO",
                                            ThreadStd::Unc => "UNC",
                                        })
                                        .show_ui(ui, |ui| {
                                            for (st, n) in [(ThreadStd::Iso, "ISO"), (ThreadStd::Unc, "UNC")] {
                                                if ui.selectable_value(&mut d.standard, st, n).changed() {
                                                    d.size = crate::model::threads::table(st)[if st == ThreadStd::Iso { 5 } else { 4 }].name.to_string();
                                                    changed = true;
                                                }
                                            }
                                        });
                                    dlgkit::list("thsize").width(70.0).selected_text(d.size.clone()).show_ui(ui, |ui| {
                                        for t in crate::model::threads::table(d.standard) {
                                            if ui.selectable_label(d.size == t.name, t.name).clicked() {
                                                d.size = t.name.to_string();
                                                changed = true;
                                            }
                                        }
                                    });
                                });
                                ui.horizontal(|ui| {
                                    if ui.selectable_label(d.tapped, "Gewinde").clicked() {
                                        d.tapped = true;
                                        changed = true;
                                    }
                                    if ui.selectable_label(!d.tapped, "Durchgangsloch").clicked() {
                                        d.tapped = false;
                                        changed = true;
                                    }
                                });
                                if d.tapped {
                                    labeled(ui, "Gewindetiefe", |ui| {
                                        if !d.through_all {
                                            changed |= dim_field(ui, &mut d.thread_depth, &vars, 44.0);
                                        } else {
                                            ui.label("voll");
                                        }
                                    });
                                } else {
                                    dlgkit::list("thfit").width(80.0).selected_text(format!("Passung {}", d.fit.label())).show_ui(ui, |ui| {
                                        for f2 in [HoleFit::Close, HoleFit::Medium, HoleFit::Free] {
                                            changed |= ui.selectable_value(&mut d.fit, f2, f2.label()).changed();
                                        }
                                    });
                                }
                            });
                        });
                    }
                    if !d.sketched {
                        group(ui, "Größe", |ui| {
                            stack(ui, |ui| {
                                if d.ty == HoleType::Standard {
                                    let dd = crate::model::regen::hole_drill(d, &vars).unwrap_or(0.0);
                                    ui.label(RichText::new(format!("Bohrer ⌀ {}", fmt_num(dd, 3))).size(11.5).color(LABEL));
                                } else {
                                    ui.add_space(14.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Durchmesser:").size(13.0).color(TEXT));
                                        ui.label(RichText::new("⌀").size(14.0).color(LABEL));
                                        changed |= dim_combo(ui, &mut d.diameter, &vars, 110.0, "hole_diameter");
                                    });
                                }
                            });
                        });
                    }
                    group(ui, "Tiefe", |ui| {
                        stack(ui, |ui| {
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                let mut kind = d.depth_kind();
                                if option_menu(
                                    ui,
                                    "holedepth",
                                    &mut kind,
                                    &[
                                        (DepthType::Blind, Icon::DepthBlind, "Variabel"),
                                        (DepthType::Symmetric, Icon::DepthSymmetric, "Symmetrisch"),
                                        (DepthType::ToNext, Icon::DepthNext, "Bis zur nächsten"),
                                        (DepthType::ThroughAll, Icon::DepthThrough, "Durch alle"),
                                        (DepthType::ToSelected, Icon::DepthSelected, "Bis zur ausgewählten"),
                                    ],
                                ) {
                                    d.set_depth_kind(kind);
                                    if kind == DepthType::ToSelected && d.depth_ref.is_none() {
                                        act = Act::Pick(PickTarget::DepthRef);
                                    }
                                    changed = true;
                                }
                                match kind {
                                    DepthType::Blind | DepthType::Symmetric => {
                                        changed |= dim_combo(ui, &mut d.depth, &vars, 120.0, "hole_depth");
                                    }
                                    DepthType::ToSelected
                                        if collector(ui, &if d.depth_ref.is_some() { pn(self, &d.depth_ref) } else { "Fläche wählen".into() }, pick == Some(PickTarget::DepthRef), 120.0).clicked() => {
                                            act = Act::Pick(PickTarget::DepthRef);
                                        }
                                    _ => {}
                                }
                            });
                        });
                    });
                    group(ui, "Optionen", |ui| {
                        stack(ui, |ui| {
                            changed |= toggle_small(ui, Icon::Lightweight, "Geometrielos", &mut d.lightweight);
                        });
                    });
                }
                FeatureKind::Round(d) => {
                    tool_icon(ui, Icon::MoRound);
                    let nsets = d.sets.len();
                    let active = self.round_set.min(nsets - 1);
                    let transitions = ui.ctx().data(|m| m.get_temp::<bool>(egui::Id::new(("dash_mode_trans", ed.feature.id)))).unwrap_or(false);
                    group(ui, "Modus", |ui| {
                        if large(ui, Icon::DashSets, "Sätze", true, !transitions).on_hover_text("Rundungssätze definieren").clicked() {
                            ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(("dash_mode_trans", ed.feature.id)), false));
                            self.dash_panel = Some("Sätze");
                            act = Act::Pick(PickTarget::Edges);
                        }
                        if large(ui, Icon::DashTransitions, "Übergänge", true, transitions).on_hover_text("Übergänge zwischen den Rundungen definieren").clicked() {
                            ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(("dash_mode_trans", ed.feature.id)), true));
                            self.dash_panel = Some("Übergänge");
                            act = Act::PickOff;
                        }
                    });
                    group(ui, "Qualität", |ui| {
                        stack(ui, |ui| {
                            let r = small(ui, Icon::MoRound, "Feine Rundungen", true, d.fine).on_hover_text(
                                "Feinere Rundungsflächen (48 statt 16 Facetten); wo sich zwei gerundete Kanten eines Satzes in einer Ecke treffen, werden die Rundungen auf Gehrung geschnitten statt eckig zu enden",
                            );
                            if r.clicked() {
                                d.fine = !d.fine;
                                changed = true;
                            }
                        });
                    });
                    let set = &mut d.sets[active];
                    group(ui, "Bemaßungsschema", |ui| {
                        stack(ui, |ui| {
                            changed |= round_section_combo(ui, "roundscheme", set, 160.0);
                            ui.add_space(4.0);
                            let label = if set.full {
                                "Radius:"
                            } else if set.curve.is_some() {
                                "Durch Kurve"
                            } else if set.chord {
                                "Sehne:"
                            } else if set.section.two_distances() {
                                "D1:"
                            } else if set.section.has_rho() {
                                "Abstand:"
                            } else {
                                "Radius:"
                            };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(label).size(13.0).color(TEXT));
                                if set.full || set.curve.is_some() {
                                    ui.label(RichText::new("bestimmt durch Geometrie").size(11.5).color(LABEL));
                                } else {
                                    changed |= dim_combo(ui, &mut set.radius, &vars, 110.0, "round_radius");
                                    if set.section.two_distances() {
                                        ui.label(RichText::new("D2:").size(13.0).color(TEXT));
                                        changed |= dim_field(ui, &mut set.d2, &vars, 60.0);
                                    }
                                }
                            });
                        });
                    });
                    group(ui, "Optionen", |ui| {
                        stack(ui, |ui| {
                            changed |= toggle_small(ui, Icon::ExtendSurfaces, "Flächen verlängern", &mut set.extend_surfaces);
                            let can_full = set.edges.len() == 2;
                            if small(ui, Icon::FullRound, "Vollrundung", can_full, set.full).on_hover_text("Die Fläche zwischen zwei Kanten durch eine Rundung ersetzen (genau zwei Kanten im Satz)").clicked() && can_full {
                                set.full = !set.full;
                                if set.full {
                                    set.curve = None;
                                    set.chord = false;
                                }
                                changed = true;
                            }
                        });
                        stack(ui, |ui| {
                            let mut through = set.curve.is_some();
                            if small(ui, Icon::ThroughCurve, "Durch Kurve", true, through || pick == Some(PickTarget::RoundCurve)).on_hover_text("Den Radius durch eine Steuerkurve bestimmen").clicked() {
                                through = !through;
                                if through {
                                    set.full = false;
                                    act = Act::Pick(PickTarget::RoundCurve);
                                } else {
                                    set.curve = None;
                                    if pick == Some(PickTarget::RoundCurve) {
                                        act = Act::PickOff;
                                    }
                                }
                                changed = true;
                            }
                            if small(ui, Icon::ChordRound, "Sehne", !set.full, set.chord).on_hover_text("Den Abstand der Tangentialpunkte statt des Radius bemaßen").clicked() && !set.full {
                                set.chord = !set.chord;
                                changed = true;
                            }
                        });
                    });
                    self.round_set = active;
                }
                FeatureKind::Chamfer(d) => {
                    tool_icon(ui, Icon::MoChamfer);
                    let active = self.round_set.min(d.additional_sets.len());
                    let transitions = ui.ctx().data(|m| m.get_temp::<bool>(egui::Id::new(("dash_mode_trans", ed.feature.id)))).unwrap_or(false);
                    if !d.corner {
                        group(ui, "Modus", |ui| {
                            if large(ui, Icon::DashSets, "Sätze", true, !transitions).on_hover_text("Fasensätze definieren").clicked() {
                                ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(("dash_mode_trans", ed.feature.id)), false));
                                self.dash_panel = Some("Sätze");
                                act = Act::Pick(PickTarget::Edges);
                            }
                            if large(ui, Icon::DashTransitions, "Übergänge", true, transitions).on_hover_text("Übergänge zwischen den Fasen definieren").clicked() {
                                ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(("dash_mode_trans", ed.feature.id)), true));
                                self.dash_panel = Some("Übergänge");
                                act = Act::PickOff;
                            }
                        });
                    }
                    let corner = d.corner;
                    let set = d.set_mut(active);
                    group(ui, "Bemaßungsschema", |ui| {
                        stack(ui, |ui| {
                            if !corner {
                                changed |= chamfer_scheme_combo(ui, "chscheme", set, 160.0);
                                ui.add_space(4.0);
                            }
                            let (n1, n2) = set.kind.dim_names();
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("{}:", n1)).size(13.0).color(TEXT));
                                if set.by_reference {
                                    ui.label(RichText::new("Referenz").size(12.0).color(LABEL));
                                } else {
                                    changed |= dim_combo(ui, &mut set.d1, &vars, 110.0, "chamfer_d");
                                }
                                if let (Some(n2), false) = (n2, corner) {
                                    ui.label(RichText::new(format!("{}:", n2)).size(13.0).color(TEXT));
                                    if set.kind == ChamferKind::AnglexD {
                                        changed |= dim_field(ui, &mut set.angle, &vars, 60.0);
                                    } else {
                                        changed |= dim_field(ui, &mut set.d2, &vars, 60.0);
                                    }
                                }
                            });
                        });
                    });
                    if corner {
                        group(ui, "Ecke", |ui| {
                            if collector(ui, &if set.edges.is_empty() { "Kanten wählen".to_string() } else { format!("{} Kante(n)", set.edges.len()) }, pick == Some(PickTarget::Edges), 150.0).clicked() {
                                act = Act::Pick(PickTarget::Edges);
                            }
                        });
                    }
                    self.round_set = active;
                }
                FeatureKind::Sheet(d) => {
                    let (c, a) = self.blech_dashboard(ui, d, &vars, pick);
                    changed |= c;
                    if let Some(t) = a {
                        act = match t {
                            Some(t) => Act::Pick(t),
                            None => Act::PickOff,
                        };
                    }
                }
                FeatureKind::Flex(d) => {
                    use crate::model::features::{FlexDir, FlexOp};
                    let op = d.op;
                    group(ui, "Referenzen", |ui| {
                        stack(ui, |ui| {
                            labeled(ui, "Flächen", |ui| {
                                let text = if d.faces.is_empty() { "Flächen wählen".to_string() } else { format!("{} Fläche(n)", d.faces.len()) };
                                if collector_req(ui, &text, pick == Some(PickTarget::Faces), d.faces.is_empty(), 150.0)
                                    .on_hover_text("Klicken, dann Flächen im Modell anklicken (erneut klicken entfernt sie)")
                                    .clicked()
                                {
                                    act = if pick == Some(PickTarget::Faces) { Act::PickOff } else { Act::Pick(PickTarget::Faces) };
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.add_space(46.0);
                                let en = !d.faces.is_empty();
                                if ui.add_enabled(en, egui::Button::new(RichText::new("+ Insel").size(11.5))).on_hover_text("Die Flächen zur ganzen Ausprägung ergänzen").clicked() {
                                    flex_grow = Some(false);
                                }
                                if ui.add_enabled(en, egui::Button::new(RichText::new("+ Materialschnitt").size(11.5))).on_hover_text("Die Flächen zum ganzen Materialschnitt ergänzen").clicked() {
                                    flex_grow = Some(true);
                                }
                            });
                            if matches!(op, FlexOp::Replace | FlexOp::Mirror) {
                                labeled(ui, if op == FlexOp::Mirror { "Spiegelebene" } else { "Zielebene" }, |ui| {
                                    if collector_req(ui, &pn(self, &d.target), pick == Some(PickTarget::Plane), d.target.is_none(), 150.0).clicked() {
                                        act = if pick == Some(PickTarget::Plane) { Act::PickOff } else { Act::Pick(PickTarget::Plane) };
                                    }
                                });
                            }
                        });
                    });
                    let dir_combo = |ui: &mut egui::Ui, id: &str, dir: &mut FlexDir| -> bool {
                        let mut ch = false;
                        dlgkit::list(id).width(130.0).selected_text(dir.name()).show_ui(ui, |ui| {
                            for k in FlexDir::ALL {
                                if ui.selectable_label(*dir == k, k.name()).clicked() && *dir != k {
                                    *dir = k;
                                    ch = true;
                                }
                            }
                        });
                        ch
                    };
                    match op {
                        FlexOp::Move => {
                            group(ui, "Verschieben", |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Richtung", |ui| changed |= dir_combo(ui, "flex_dir", &mut d.dir));
                                    labeled(ui, "Abstand", |ui| changed |= dim_field(ui, &mut d.distance, &vars, 70.0));
                                });
                            });
                            group(ui, "Drehen", |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Achse", |ui| {
                                        let cur = d.rot_axis.map(|a| a.name()).unwrap_or("Keine Drehung");
                                        dlgkit::list("flex_rot").width(130.0).selected_text(cur).show_ui(ui, |ui| {
                                            if ui.selectable_label(d.rot_axis.is_none(), "Keine Drehung").clicked() && d.rot_axis.is_some() {
                                                d.rot_axis = None;
                                                changed = true;
                                            }
                                            for k in FlexDir::ALL {
                                                if ui.selectable_label(d.rot_axis == Some(k), k.name()).clicked() && d.rot_axis != Some(k) {
                                                    d.rot_axis = Some(k);
                                                    changed = true;
                                                }
                                            }
                                        });
                                    });
                                    ui.add_enabled_ui(d.rot_axis.is_some(), |ui| {
                                        labeled(ui, "Winkel °", |ui| changed |= dim_field(ui, &mut d.angle, &vars, 70.0));
                                    });
                                });
                            });
                        }
                        FlexOp::Offset => {
                            group(ui, "Versatz", |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Abstand", |ui| changed |= dim_field(ui, &mut d.distance, &vars, 70.0));
                                    ui.label(RichText::new("positiv: nach außen").size(11.0).color(LABEL));
                                });
                            });
                        }
                        FlexOp::Modify => {
                            let what = self.flex_modify_info(&d.faces);
                            group(ui, "Geometrie", |ui| {
                                stack(ui, |ui| {
                                    ui.label(RichText::new(&what.0).size(11.5).color(LABEL));
                                    labeled(ui, what.1, |ui| changed |= dim_field(ui, &mut d.distance, &vars, 70.0));
                                });
                            });
                        }
                        FlexOp::Pattern => {
                            group(ui, "Muster", |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Richtung", |ui| changed |= dir_combo(ui, "flex_pdir", &mut d.dir));
                                    ui.horizontal(|ui| {
                                        labeled(ui, "Anzahl", |ui| changed |= dim_field(ui, &mut d.count, &vars, 40.0));
                                        labeled(ui, "Abstand", |ui| changed |= dim_field(ui, &mut d.distance, &vars, 60.0));
                                    });
                                });
                            });
                        }
                        FlexOp::Remove => {
                            group(ui, "Entfernen", |ui| {
                                ui.label(RichText::new("Die Flächen verschwinden,\ndie Nachbarflächen schließen die Lücke.").size(11.5).color(LABEL));
                            });
                        }
                        FlexOp::Replace | FlexOp::Mirror => {}
                    }
                }
                FeatureKind::Shell(d) => {
                    group(ui, "Einstellungen", |ui| {
                        stack(ui, |ui| {
                            labeled(ui, "Dicke", |ui| {
                                changed |= dim_field(ui, &mut d.thickness, &vars, 64.0);
                            });
                            changed |= dlgkit::check(ui, &mut d.outward, "Nach außen").on_hover_text("Die Wände wachsen nach außen; die ursprünglichen Flächen werden zu den Innenflächen.").changed();
                        });
                    });
                    group(ui, "Entfernte Flächen", |ui| {
                        if collector(
                            ui,
                            &if d.faces.is_empty() { "Flächen wählen (optional)".to_string() } else { format!("{} Fläche(n)", d.faces.len()) },
                            pick == Some(PickTarget::Faces),
                            170.0,
                        )
                        .clicked()
                        {
                            act = Act::Pick(PickTarget::Faces);
                        }
                    });
                    group(ui, "Nicht-Standard-Dicke", |ui| {
                        stack(ui, |ui| {
                            if collector(
                                ui,
                                &if d.other.is_empty() { "Flächen wählen (optional)".to_string() } else { format!("{} Fläche(n)", d.other.len()) },
                                pick == Some(PickTarget::ShellOther),
                                170.0,
                            )
                            .clicked()
                            {
                                act = Act::Pick(PickTarget::ShellOther);
                            }
                            let mut remove = None;
                            for (i, o) in d.other.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(format!("Fläche {}", i + 1));
                                    changed |= dim_field(ui, &mut o.thickness, &vars, 56.0);
                                    if ui.small_button("✕").clicked() {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove {
                                d.other.remove(i);
                                changed = true;
                            }
                        });
                    });
                    group(ui, "Ausgeschlossen", |ui| {
                        stack(ui, |ui| {
                            if collector(
                                ui,
                                &if d.excluded.is_empty() { "Flächen wählen (optional)".to_string() } else { format!("{} Fläche(n)", d.excluded.len()) },
                                pick == Some(PickTarget::ShellExclude),
                                170.0,
                            )
                            .on_hover_text("Die KEs dieser Flächen (Zapfen, Rippe …) bleiben massiv; die Höhlung reicht nicht in sie hinein")
                            .clicked()
                            {
                                act = Act::Pick(PickTarget::ShellExclude);
                            }
                            if !d.excluded.is_empty() && ui.small_button("Alle entfernen").clicked() {
                                d.excluded.clear();
                                changed = true;
                            }
                        });
                    });
                }
                FeatureKind::Draft(d) => {
                    group(ui, "Referenzen", |ui| {
                        stack(ui, |ui| {
                            labeled(ui, "Flächen", |ui| {
                                if collector(
                                    ui,
                                    &if d.faces.is_empty() { "Flächen wählen".to_string() } else { format!("{} Fläche(n)", d.faces.len()) },
                                    pick == Some(PickTarget::Faces),
                                    140.0,
                                )
                                .clicked()
                                {
                                    act = Act::Pick(PickTarget::Faces);
                                }
                            });
                            labeled(ui, "Scharnier", |ui| {
                                if collector(ui, &pn(self, &d.hinge), pick == Some(PickTarget::Plane), 140.0).clicked() {
                                    act = Act::Pick(PickTarget::Plane);
                                }
                            });
                        });
                    });
                    group(ui, "Winkel", |ui| {
                        stack(ui, |ui| {
                            ui.horizontal(|ui| {
                                changed |= dim_field(ui, &mut d.angle, &vars, 56.0);
                                if icon_button(ui, Icon::Flip, &navinput::tip(ui.ctx(), "Formschrägenrichtung umkehren", keymap::Act::InFlip), true, d.flip, 18.0).clicked() {
                                    d.flip = !d.flip;
                                    changed = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                let mut var = d.angle2.is_some();
                                if dlgkit::check(ui, &mut var, "Variabel bis")
                                    .on_hover_text("Variable Zugschräge: der Winkel läuft über die Flächen (entlang der Scharnier-X-Richtung) bis zu diesem Wert")
                                    .changed()
                                {
                                    d.angle2 = if var { Some(Dim::v(10.0)) } else { None };
                                    changed = true;
                                }
                                if let Some(a2) = &mut d.angle2 {
                                    changed |= dim_field(ui, a2, &vars, 56.0);
                                }
                            });
                        });
                    });
                }
                FeatureKind::Pattern(d) => {
                    group(ui, "Typ", |ui| {
                        if large(ui, Icon::Pattern, "Richtung", true, d.kind == PatternKind::Direction).clicked() {
                            d.kind = PatternKind::Direction;
                            changed = true;
                        }
                        if large(ui, Icon::Revolve, "Achse", true, d.kind == PatternKind::Axis).clicked() {
                            d.kind = PatternKind::Axis;
                            changed = true;
                        }
                        if large(ui, Icon::PatternFill, "Füllen", true, d.kind == PatternKind::Fill).clicked() {
                            d.kind = PatternKind::Fill;
                            changed = true;
                        }
                        if large(ui, Icon::PatternCurve, "Kurve", true, d.kind == PatternKind::Curve).clicked() {
                            d.kind = PatternKind::Curve;
                            changed = true;
                        }
                    });
                    if large(ui, Icon::FamilyTable, "Tabelle", true, d.kind == PatternKind::Table).on_hover_text("Jede Instanz mit eigener Verschiebung (Mustertabelle)").clicked()
                    {
                        d.kind = PatternKind::Table;
                        changed = true;
                    }
                    if large(ui, Icon::Pattern, "Bemaßung", true, d.kind == PatternKind::Dimension).on_hover_text("Jede Instanz wird mit hochgezählten Maßen des Ausgangs-KEs neu erzeugt (Bemaßungsmuster)").clicked() {
                        d.kind = PatternKind::Dimension;
                        changed = true;
                    }
                    if large(ui, Icon::Pattern, "Punkt", true, d.kind == PatternKind::Point).on_hover_text("Eine Instanz an jedem skizzierten Punkt und jedem gewählten Bezugspunkt (Punktmuster)").clicked() {
                        d.kind = PatternKind::Point;
                        changed = true;
                    }
                    if large(ui, Icon::Pattern, "Referenz", true, d.kind == PatternKind::Reference).on_hover_text("Den Instanzen eines vorhandenen Musters folgen, z. B. eine Fase an jeder gemusterten Bohrung (Referenzmuster)").clicked() {
                        d.kind = PatternKind::Reference;
                        changed = true;
                    }
                    match d.kind {
                        PatternKind::Point => {
                            group(ui, "Punkte", |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Ebene", |ui| {
                                        if collector(ui, &pn(self, &d.sketch_plane), pick == Some(PickTarget::SketchPlane), 110.0).clicked() {
                                            act = Act::Pick(PickTarget::SketchPlane);
                                        }
                                    });
                                    if ui.button(if d.sketch.is_empty() { "✎ Punkte skizzieren..." } else { "✎ Punkte editieren..." }).clicked() {
                                        act = if d.sketch_plane.is_some() { Act::Sketch(Slot::Pattern) } else { Act::Pick(PickTarget::SketchPlane) };
                                    }
                                    labeled(ui, "Bezugspunkte", |ui| {
                                        let label = if d.point_ids.is_empty() { "wählen (optional)".to_string() } else { format!("{} Punkt(e)", d.point_ids.len()) };
                                        if collector(ui, &label, pick == Some(PickTarget::PatternPoints), 110.0).clicked() {
                                            act = Act::Pick(PickTarget::PatternPoints);
                                        }
                                    });
                                });
                            });
                        }
                        PatternKind::Reference => {
                            let me = self.editor.as_ref().map(|e| e.feature.id);
                            let earlier: Vec<(u64, String)> = self
                                .data
                                .features
                                .iter()
                                .take_while(|f| Some(f.id) != me)
                                .filter(|f| matches!(&f.kind, FeatureKind::Pattern(p) if p.kind != PatternKind::Dimension))
                                .map(|f| (f.id, f.name.clone()))
                                .collect();
                            group(ui, "Folgt", |ui| {
                                let cur = d.ref_pattern.and_then(|r| earlier.iter().find(|e| e.0 == r)).map(|e| e.1.clone()).unwrap_or_else(|| "Automatisch".into());
                                dlgkit::list("refpat").width(140.0).selected_text(cur).show_ui(ui, |ui| {
                                    changed |= ui.selectable_value(&mut d.ref_pattern, None, "Automatisch (Muster des Elternelements)").changed();
                                    for (id, name) in &earlier {
                                        changed |= ui.selectable_value(&mut d.ref_pattern, Some(*id), name).changed();
                                    }
                                });
                            });
                        }
                        PatternKind::Dimension => {
                            // the leader's numeric fields as choices
                            let fields: Vec<String> = d.features.first().and_then(|id| self.data.feature(*id)).map(|f| numeric_fields(&f.kind, &vars)).unwrap_or_default();
                            group(ui, "Maße", |ui| {
                                ui.vertical(|ui| {
                                    labeled(ui, "Elemente", |ui| {
                                        changed |= dim_field(ui, &mut d.count1, &vars, 40.0);
                                    });
                                    let mut del = None;
                                    for (i, x) in d.dim_incs.iter_mut().enumerate() {
                                        ui.horizontal(|ui| {
                                            dlgkit::list(("pdim", i)).width(130.0).selected_text(x.path.clone()).show_ui(ui, |ui| {
                                                for p in &fields {
                                                    changed |= ui.selectable_value(&mut x.path, p.clone(), p).changed();
                                                }
                                            });
                                            ui.label("+");
                                            changed |= dim_field(ui, &mut x.inc, &vars, 48.0);
                                            if ui.small_button("✕").clicked() {
                                                del = Some(i);
                                            }
                                        });
                                    }
                                    if let Some(i) = del {
                                        d.dim_incs.remove(i);
                                        changed = true;
                                    }
                                    if ui.small_button("+ Maß").clicked() {
                                        d.dim_incs.push(DimIncrement { path: fields.first().cloned().unwrap_or_default(), inc: Dim::v(10.0) });
                                        changed = true;
                                    }
                                });
                            });
                        }
                        PatternKind::Table => {
                            group(ui, "Mustertabelle", |ui| {
                                ui.vertical(|ui| {
                                    egui::ScrollArea::vertical().max_height(70.0).show(ui, |ui| {
                                        let mut del = None;
                                        for (i, r) in d.table.iter_mut().enumerate() {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(format!("{}", i + 2)).size(11.0).color(LABEL));
                                                for (k, a) in ["X", "Y", "Z"].iter().enumerate() {
                                                    ui.label(*a);
                                                    changed |= ui.add(egui::DragValue::new(&mut r[k]).speed(0.5).max_decimals(2)).changed();
                                                }
                                                if ui.small_button("✕").on_hover_text("Instanz entfernen").clicked() {
                                                    del = Some(i);
                                                }
                                            });
                                        }
                                        if let Some(i) = del {
                                            d.table.remove(i);
                                            changed = true;
                                        }
                                    });
                                    if ui.small_button("+ Instanz").clicked() {
                                        let last = d.table.last().copied().unwrap_or([0.0; 3]);
                                        d.table.push([last[0] + 20.0, last[1], last[2]]);
                                        changed = true;
                                    }
                                });
                            });
                        }
                        PatternKind::Direction => {
                            group(ui, "Erste Richtung", |ui| {
                                stack(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        dlgkit::list("pd1").width(80.0).selected_text(self.axis_name(&d.dir1)).show_ui(ui, |ui| {
                                            for a in [AxisRef::WorldX, AxisRef::WorldY, AxisRef::WorldZ] {
                                                changed |= ui.selectable_value(&mut d.dir1, a, self.axis_name(&a)).changed();
                                            }
                                        });
                                        if ui.small_button("Wählen").on_hover_text("Eine Achse oder eine Standardbezugsebene wählen").clicked() {
                                            act = Act::Pick(PickTarget::Direction);
                                        }
                                    });
                                    labeled(ui, "Elemente", |ui| {
                                        changed |= dim_field(ui, &mut d.count1, &vars, 40.0);
                                    });
                                    labeled(ui, "Abstand", |ui| {
                                        changed |= dim_field(ui, &mut d.spacing1, &vars, 48.0);
                                    });
                                });
                            });
                            group(ui, "Zweite Richtung", |ui| {
                                stack(ui, |ui| {
                                    changed |= dlgkit::check(ui, &mut d.use_dir2, "Verwenden").changed();
                                    if d.use_dir2 {
                                        dlgkit::list("pd2").width(80.0).selected_text(self.axis_name(&d.dir2)).show_ui(ui, |ui| {
                                            for a in [AxisRef::WorldX, AxisRef::WorldY, AxisRef::WorldZ] {
                                                changed |= ui.selectable_value(&mut d.dir2, a, self.axis_name(&a)).changed();
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            changed |= dim_field(ui, &mut d.count2, &vars, 36.0);
                                            changed |= dim_field(ui, &mut d.spacing2, &vars, 44.0);
                                        });
                                    }
                                });
                            });
                        }
                        PatternKind::Axis => {
                            group(ui, "Achse", |ui| {
                                stack(ui, |ui| {
                                    if collector(ui, &self.axis_name(&d.axis), pick == Some(PickTarget::Axis), 120.0).clicked() {
                                        act = Act::Pick(PickTarget::Axis);
                                    }
                                    labeled(ui, "Elemente", |ui| {
                                        changed |= dim_field(ui, &mut d.axis_count, &vars, 40.0);
                                    });
                                    ui.horizontal(|ui| {
                                        labeled(ui, "Winkel", |ui| {
                                            changed |= dim_field(ui, &mut d.axis_angle, &vars, 44.0);
                                        });
                                        if ui.small_button("360°").clicked() {
                                            let n = d.axis_count.value(&vars, 1.0).max(1.0);
                                            d.axis_angle = Dim::v(360.0 / n);
                                            changed = true;
                                        }
                                    });
                                });
                            });
                        }
                        PatternKind::Fill | PatternKind::Curve => {
                            let fill = d.kind == PatternKind::Fill;
                            group(ui, if fill { "Füllbereich" } else { "Kurve" }, |ui| {
                                stack(ui, |ui| {
                                    labeled(ui, "Ebene", |ui| {
                                        if collector(ui, &pn(self, &d.sketch_plane), pick == Some(PickTarget::SketchPlane), 110.0).clicked() {
                                            act = Act::Pick(PickTarget::SketchPlane);
                                        }
                                    });
                                    if ui.button(if d.sketch.is_empty() { "✎ Skizze definieren..." } else { "✎ Skizze editieren..." }).clicked() {
                                        act = if d.sketch_plane.is_some() { Act::Sketch(Slot::Pattern) } else { Act::Pick(PickTarget::SketchPlane) };
                                    }
                                });
                            });
                            if fill {
                                group(ui, "Raster", |ui| {
                                    stack(ui, |ui| {
                                        dlgkit::list("fillgrid").width(90.0).selected_text(d.fill_grid.label()).show_ui(ui, |ui| {
                                            for g in FillGrid::ALL {
                                                changed |= ui.selectable_value(&mut d.fill_grid, g, g.label()).changed();
                                            }
                                        });
                                        labeled(ui, "Abstand", |ui| {
                                            changed |= dim_field(ui, &mut d.fill_spacing, &vars, 44.0);
                                        });
                                        ui.horizontal(|ui| {
                                            labeled(ui, "Rand", |ui| {
                                                changed |= dim_field(ui, &mut d.fill_margin, &vars, 36.0);
                                            });
                                            labeled(ui, "∠", |ui| {
                                                changed |= dim_field(ui, &mut d.fill_rotation, &vars, 36.0);
                                            });
                                        });
                                    });
                                });
                            } else {
                                group(ui, "Abstand", |ui| {
                                    stack(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            if ui.selectable_label(!d.curve_by_spacing, "Elemente").clicked() {
                                                d.curve_by_spacing = false;
                                                changed = true;
                                            }
                                            if ui.selectable_label(d.curve_by_spacing, "Abstand").clicked() {
                                                d.curve_by_spacing = true;
                                                changed = true;
                                            }
                                        });
                                        if d.curve_by_spacing {
                                            changed |= dim_field(ui, &mut d.curve_spacing, &vars, 56.0);
                                        } else {
                                            changed |= dim_field(ui, &mut d.curve_count, &vars, 56.0);
                                        }
                                        changed |= dlgkit::check(ui, &mut d.curve_follow, "Kurvenrichtung folgen").changed();
                                    });
                                });
                            }
                        }
                    }
                }
                FeatureKind::Rib(d) => {
                    group(ui, "Dicke", |ui| {
                        stack(ui, |ui| {
                            ui.horizontal(|ui| {
                                changed |= dim_field(ui, &mut d.thickness, &vars, 64.0);
                                let side = ["Symmetrisch", "Seite 1", "Seite 2"][d.side.min(2) as usize];
                                if icon_button(ui, Icon::DepthSymmetric, &format!("Dickenseite wechseln ({})", side), true, d.side != 0, 18.0).clicked() {
                                    d.side = (d.side + 1) % 3;
                                    changed = true;
                                }
                                if icon_button(ui, Icon::Flip, &navinput::tip(ui.ctx(), "Materialseite umkehren", keymap::Act::InFlip), true, d.flip, 18.0).clicked() {
                                    d.flip = !d.flip;
                                    changed = true;
                                }
                            });
                            ui.label(
                                RichText::new(format!("Dicke: {}   •   Skizzierebene: {}", ["symmetrisch", "Seite 1", "Seite 2"][d.side.min(2) as usize], pn(self, &d.plane)))
                                    .size(11.0)
                                    .color(LABEL),
                            );
                        });
                    });
                    group(ui, "Skizze", |ui| {
                        if large(ui, Icon::Sketch, if d.sketch.is_empty() { "Definieren" } else { "Skizze\neditieren" }, true, false)
                            .on_hover_text("Eine offene Kette skizzieren, deren Enden das Volumen berühren")
                            .clicked()
                        {
                            act = Act::Sketch(Slot::Main);
                        }
                    });
                }
                FeatureKind::Helix(d) => {
                    group(ui, "Profil", |ui| {
                        if large(ui, Icon::Sketch, if d.profile.is_empty() { "Profil\nskizzieren" } else { "Profil\neditieren" }, true, false)
                            .on_hover_text("Mittellinie (Achse) und offene Profilkette skizzieren")
                            .clicked()
                        {
                            act = Act::Sketch(Slot::Trajectory);
                        }
                    });
                    group(ui, "Schnitt", |ui| {
                        if large(ui, Icon::SkRect, if d.section.is_empty() { "Querschnitt\nskizzieren" } else { "Querschnitt\neditieren" }, !d.profile.is_empty(), false).clicked()
                        {
                            act = Act::Sketch(Slot::Section);
                        }
                    });
                    group(ui, "Typ", |ui| {
                        stack(ui, |ui| {
                            if ui.selectable_label(!d.volume, "Spiralzug").on_hover_text("Der Querschnitt wird entlang der Spirale gezogen").clicked() {
                                d.volume = false;
                                changed = true;
                            }
                            if ui
                                .selectable_label(d.volume, "Volumen-Spiralzug")
                                .on_hover_text("Der Querschnitt wird um seine eigene Mittellinie zu einem Werkzeug gedreht (konvex, z. B. Scheibe oder Kugel), das entlang der Spirale geführt wird")
                                .clicked()
                            {
                                d.volume = true;
                                changed = true;
                            }
                        });
                    });
                    group(ui, "Steigung", |ui| {
                        stack(ui, |ui| {
                            labeled(ui, "Steigung", |ui| {
                                changed |= dim_field(ui, &mut d.pitch, &vars, 56.0);
                            });
                            ui.horizontal(|ui| {
                                if ui.selectable_label(!d.left_handed, "Rechtsgängig").clicked() {
                                    d.left_handed = false;
                                    changed = true;
                                }
                                if ui.selectable_label(d.left_handed, "Linksgängig").clicked() {
                                    d.left_handed = true;
                                    changed = true;
                                }
                            });
                        });
                    });
                    group(ui, "Variable Steigung", |ui| {
                        ui.vertical(|ui| {
                            egui::ScrollArea::vertical().id_salt("pitchpts").max_height(70.0).show(ui, |ui| {
                                let mut del = None;
                                for (i, p) in d.pitch_points.iter_mut().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("bei").size(11.0).color(LABEL));
                                        changed |= dim_field(ui, &mut p.at, &vars, 44.0);
                                        ui.label(RichText::new("Steigung").size(11.0).color(LABEL));
                                        changed |= dim_field(ui, &mut p.pitch, &vars, 40.0);
                                        if ui.small_button("✕").on_hover_text("Steigungspunkt entfernen").clicked() {
                                            del = Some(i);
                                        }
                                    });
                                }
                                if let Some(i) = del {
                                    d.pitch_points.remove(i);
                                    changed = true;
                                }
                            });
                            if ui.small_button("+ Punkt").on_hover_text("Steigung an einer Stelle entlang der Achse (Abstand vom Profilanfang); dazwischen ändert sie sich linear").clicked() {
                                let last = d.pitch_points.last().map(|p| (p.at.0.clone(), p.pitch.0.clone()));
                                let (at, pitch) = match last {
                                    Some((a, p)) => (Dim(format!("({a}) + 10")), Dim(p)),
                                    None => (Dim::v(10.0), d.pitch.clone()),
                                };
                                d.pitch_points.push(PitchPoint { at, pitch });
                                changed = true;
                            }
                        });
                    });
                    group(ui, "Einstellungen", |ui| {
                        stack(ui, |ui| {
                            changed |= toggle_small(ui, Icon::RemoveMaterial, "Material entfernen", &mut d.remove);
                        });
                    });
                }
                FeatureKind::Thread(d) => {
                    group(ui, "Referenzen", |ui| {
                        stack(ui, |ui| {
                            labeled(ui, "Fläche", |ui| {
                                if collector(ui, if d.face.is_some() { "Zylinderfläche" } else { "Fläche wählen" }, pick == Some(PickTarget::Surface), 120.0).clicked() {
                                    act = Act::Pick(PickTarget::Surface);
                                }
                            });
                            changed |= toggle_small(ui, Icon::Flip, "Am anderen Ende beginnen", &mut d.flip);
                        });
                    });
                    group(ui, "Gewinde", |ui| {
                        stack(ui, |ui| {
                            ui.horizontal(|ui| {
                                labeled(ui, "⌀", |ui| {
                                    changed |= dim_field(ui, &mut d.diameter, &vars, 48.0);
                                });
                                labeled(ui, "Steigung", |ui| {
                                    changed |= dim_field(ui, &mut d.pitch, &vars, 44.0);
                                });
                            });
                            labeled(ui, "Länge", |ui| {
                                changed |= dim_field(ui, &mut d.length, &vars, 56.0);
                            });
                            let label = crate::model::regen::thread_label(d.diameter.value(&vars, 0.0), d.pitch.value(&vars, 0.0));
                            ui.label(RichText::new(format!("Bezeichnung: {}", label)).size(11.0).color(LABEL));
                        });
                    });
                }
                FeatureKind::Mirror(d) => {
                    group(ui, "Spiegelebene", |ui| {
                        if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::Plane), 150.0).clicked() {
                            act = Act::Pick(PickTarget::Plane);
                        }
                    });
                    group(ui, "KEs", |ui| {
                        stack(ui, |ui| {
                            let names: Vec<String> = d.features.iter().filter_map(|id| self.data.feature(*id).map(|f| f.name.clone())).collect();
                            if collector(ui, &if names.is_empty() { "Gesamte Geometrie".into() } else { names.join(", ") }, pick == Some(PickTarget::Features), 160.0).clicked() {
                                act = Act::Pick(PickTarget::Features);
                            }
                            if !d.features.is_empty() && ui.small_button("Gesamte Geometrie spiegeln").clicked() {
                                d.features.clear();
                                changed = true;
                            }
                        });
                    });
                }
                _ => {}
            }
            });
            // right-hand controls: preview, OK, cancel
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.add_space(6.0);
                if let Some(help) = feature_help(&ed.feature.kind) {
                    // Creo 10's description box at the right end of the dashboard
                    egui::Frame::NONE.fill(Color32::from_rgb(236, 238, 240)).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                        ui.set_width(230.0);
                        ui.set_min_height(RIB_H);
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(egui::Label::new(RichText::new(help).size(12.5).color(TEXT)).wrap());
                            let more = ui.add(egui::Label::new(RichText::new("Mehr lesen...").size(12.5).color(Color32::from_rgb(30, 90, 200)).underline()).sense(Sense::click()));
                            if more.clicked() {
                                let id = egui::Id::new("feature_help_more");
                                let open = ui.ctx().data(|m| m.get_temp::<bool>(id)).unwrap_or(false);
                                ui.ctx().data_mut(|m| m.insert_temp(id, !open));
                            }
                        });
                    });
                    if ui.ctx().data(|m| m.get_temp::<bool>(egui::Id::new("feature_help_more"))).unwrap_or(false) {
                        let mut open = true;
                        open &= dlgkit::Dlg::new("feature_help_win", ed.feature.kind.type_name()).width(380.0).show(&ui.ctx().clone(), |ui| {
                            ui.label(RichText::new(help).size(13.0));
                            if let Some(more) = feature_help_more(&ed.feature.kind) {
                                ui.add_space(6.0);
                                ui.label(RichText::new(more).size(12.5).color(LABEL));
                            }
                        });
                        if !open {
                            ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new("feature_help_more"), false));
                        }
                    }
                    ui.add_space(8.0);
                }
                if large(ui, Icon::Cancel, "Abbrechen", true, false).on_hover_text("Abbrechen (Esc)").clicked() {
                    act = Act::Cancel;
                }
                let err = self.editor_error();
                // a missing section is shown by the red Platzierung tab, as in Creo, not as an error text
                let shown_err = err.clone().filter(|_| !Self::panel_incomplete(&ed.feature.kind, "Platzierung"));
                if large(ui, Icon::Ok, "OK", err.is_none(), false).on_hover_text(err.clone().unwrap_or_else(|| "Änderungen anwenden und speichern (Enter)".into())).clicked() {
                    act = Act::Ok;
                }
                ui.add_space(10.0);
                // Creo's tool controls: pause, no preview, separate / attached preview, verify
                let creo_controls = matches!(ed.feature.kind, FeatureKind::Hole(_) | FeatureKind::Round(_) | FeatureKind::Chamfer(_));
                if creo_controls {
                    let mut set_mode = None;
                    for (icon, tip, sel, mode) in [
                        (Icon::Preview, "Verifizierungsmodus: das Ergebnis ohne Vorschauelemente anzeigen", ed.verify, 4),
                        (Icon::PrevAttached, "Verbundene Vorschau: das KE am Modell zeigen", ed.preview && !ed.separate, 3),
                        (Icon::PrevSeparate, "Separate Vorschau: die Geometrie des KEs getrennt vom Modell zeigen", ed.preview && ed.separate, 2),
                        (Icon::NoPreview, "Keine Vorschau", !ed.preview, 1),
                        (Icon::SimPause, if ed.paused { "Werkzeug fortsetzen" } else { "Werkzeug anhalten, um andere Aktionen auszuführen" }, ed.paused, 0),
                    ] {
                        if icon_button(ui, icon, tip, true, sel, 30.0).clicked() {
                            set_mode = Some(mode);
                        }
                        if mode == 3 || mode == 1 {
                            ui.add_space(2.0);
                        }
                    }
                    if let (Some(mode), Some(e)) = (set_mode, &mut self.editor) {
                        match mode {
                            0 => {
                                e.paused = !e.paused;
                                if e.paused {
                                    e.pick = None;
                                }
                            }
                            1 => {
                                e.preview = false;
                                e.verify = false;
                            }
                            2 => {
                                e.preview = true;
                                e.separate = true;
                                e.verify = false;
                            }
                            3 => {
                                e.preview = true;
                                e.separate = false;
                            }
                            _ => {
                                e.verify = !e.verify;
                                if e.verify {
                                    e.preview = true;
                                    e.separate = false;
                                    e.pick = None;
                                }
                            }
                        }
                    }
                } else {
                    let mut prev = ed.preview;
                    if large(ui, Icon::Preview, "Vorschau", true, prev).on_hover_text(navinput::tip(ui.ctx(), "Geometrievorschau", keymap::Act::InPreview)).clicked() {
                        prev = !prev;
                        if let Some(e) = &mut self.editor {
                            e.preview = prev;
                        }
                    }
                }
                if let Some(e) = shown_err {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(format!("⚠ {}", e)).color(Color32::from_rgb(190, 40, 30)).size(11.5)).wrap());
                }
            });
        });
        // no value field here: the next dashboard must not take the keyboard
        featkeys::take_value_focus(ui.ctx());
        if let (Some(cut), FeatureKind::Flex(d)) = (flex_grow, &mut f.kind) {
            if let Some(t) = self.context.as_ref().map(|c| c.topo.clone()) {
                if let Ok(seeds) = crate::model::flex::find_faces(&t, &d.faces) {
                    let set = crate::model::flex::shape_faces(&t, &seeds, cut, false);
                    d.faces = set.iter().filter(|&&i| crate::model::flex::significant(&t, i)).map(|&i| crate::model::flex::face_ref(&t, i)).collect();
                }
            }
        }
        if f != ed.feature {
            let nf = f;
            self.update_editor(|x| *x = nf);
        }
        self.run_act(act);
    }

    fn run_act(&mut self, act: Act) {
        match act {
            Act::None => {}
            Act::Pick(t) => self.set_pick_target(Some(t)),
            Act::PickOff => self.set_pick_target(None),
            Act::Sketch(s) => self.begin_sketch(s),
            Act::SketchDialog => self.open_sketch_dialog(),
            Act::Ok => self.finish_feature(),
            Act::Cancel => {
                self.ask_cancel_feature();
            }
        }
    }

    /// The row of slide-down panel tabs ("Placement  Options  Properties") under the dashboard.
    pub fn feature_panel_tabs(&mut self, ui: &mut egui::Ui) {
        let Some(ed) = &self.editor else { return };
        let panels = Self::panels_for(&ed.feature.kind);
        if panels.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let left = if matches!(ed.feature.kind, FeatureKind::Hole(_) | FeatureKind::Round(_) | FeatureKind::Chamfer(_)) {
                ui.ctx().data(|data| data.get_temp::<f32>(egui::Id::new("feature_dashboard_left"))).unwrap_or(380.0)
            } else {
                4.0
            };
            ui.add_space(left);
            for p in panels {
                let font = FontId::proportional(13.5);
                let w = ui.fonts(|f| f.layout_no_wrap(p.to_string(), font.clone(), Color32::BLACK).size().x) + 26.0;
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 27.0), Sense::click());
                let active = self.dash_panel == Some(*p);
                let missing = Self::panel_incomplete(&ed.feature.kind, p);
                if active {
                    self.dash_panel_anchor = rect.left_bottom();
                }
                let painter = ui.painter();
                if active {
                    painter.rect_filled(rect, egui::CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }, Color32::WHITE);
                    painter.rect_stroke(rect, egui::CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
                } else if resp.hovered() {
                    painter.rect_filled(rect, 3.0, HOVER_BG);
                }
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    *p,
                    font,
                    if missing {
                        Color32::from_rgb(200, 30, 30)
                    } else if active {
                        TEXT
                    } else {
                        Color32::from_rgb(40, 90, 170)
                    },
                );
                if resp.clicked() {
                    self.dash_panel = if active { None } else { Some(*p) };
                    self.dash_panel_anchor = rect.left_bottom();
                }
            }
        });
    }

    /// Slide-down panel content for the active panel tab.
    pub fn feature_panel_ui(&mut self, ctx: &egui::Context) {
        let (Some(ed), Some(panel)) = (self.editor.clone(), self.dash_panel) else { return };
        let vars = self.ed_vars();
        let mut f = ed.feature.clone();
        let mut act = Act::None;
        let pick = ed.pick;
        let mut close = false;
        let missing = Self::panel_incomplete(&ed.feature.kind, panel);
        egui::Area::new(egui::Id::new("dash_panel")).fixed_pos(self.dash_panel_anchor).order(egui::Order::Foreground).show(ctx, |ui| {
            // the title bar is pink while a required reference is missing
            close = dlgkit::panel(ui, panel, 340.0, missing, |ui| {
                    let pn = |s: &App, r: &Option<PlaneRef>| s.plane_name(r);
                    if panel == "Eigenschaften" {
                        labeled(ui, "Name", |ui| {
                            ui.add(dlgkit::edit(&mut f.name).desired_width(200.0));
                        });
                        ui.label(RichText::new(format!("KE-Typ: {}   •   ID {}", ed.feature.kind.type_name(), ed.feature.id)).size(11.0).color(LABEL));
                    }
                    match (panel, &mut f.kind) {
                        ("Platzierung", FeatureKind::Extrude(ExtrudeDef { sketch, .. })) | ("Platzierung", FeatureKind::Revolve(RevolveDef { sketch, .. })) => {
                            ui.label(RichText::new("Skizze").size(13.5));
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                let empty = sketch.is_empty();
                                let name = if empty { "1 Element auswählen" } else { "Querschnitt 1 (intern)" };
                                let active = pick == Some(PickTarget::SketchPlane) && self.sketch_dlg.is_none();
                                if collector_req(ui, name, active, empty, 200.0).on_hover_text("Eine Ebene, eine ebene Fläche oder eine vorhandene Skizze wählen").clicked() {
                                    act = Act::Pick(PickTarget::SketchPlane);
                                }
                                if ui.add(egui::Button::new(RichText::new(if empty { "Definieren..." } else { "Editieren..." }).size(13.5)).min_size(vec2(100.0, 26.0))).clicked() {
                                    act = if empty { Act::SketchDialog } else { Act::Sketch(Slot::Main) };
                                }
                            });
                        }
                        ("Körperoptionen", FeatureKind::Extrude(_) | FeatureKind::Revolve(_) | FeatureKind::Hole(_)) => {
                            ui.add_enabled_ui(false, |ui| dlgkit::check(ui, &mut false, "Neuen Körper erzeugen")).inner;
                            labeled(ui, "Körper", |ui| {
                                ui.label("Körper 1 (Standardkörper)");
                            });
                            ui.label(RichText::new("SolidWork modelliert jedes Teil als einen Körper.").size(11.0).color(LABEL));
                        }
                        ("Optionen", FeatureKind::Extrude(d)) => {
                            egui::Grid::new("extopts").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                                ui.label("Seite 1");
                                ui.horizontal(|ui| {
                                    dlgkit::list("s1").width(100.0).selected_text(d.depth_type.label()).show_ui(ui, |ui| {
                                        for (t, n) in [
                                            (DepthType::Blind, "Variabel"),
                                            (DepthType::Symmetric, "Symmetrisch"),
                                            (DepthType::ToNext, "Bis zur nächsten"),
                                            (DepthType::ThroughAll, "Durch alle"),
                                            (DepthType::ToSelected, "Bis zur ausgewählten"),
                                            (DepthType::ThroughUntil, "Durch bis"),
                                        ] {
                                            ui.selectable_value(&mut d.depth_type, t, n);
                                        }
                                    });
                                    if matches!(d.depth_type, DepthType::Blind | DepthType::Symmetric) {
                                        dim_field(ui, &mut d.depth, &vars, 60.0);
                                    }
                                });
                                ui.end_row();
                                ui.label("Seite 2");
                                ui.horizontal(|ui| {
                                    ui.add_enabled_ui(d.depth_type != DepthType::Symmetric, |ui| {
                                        dlgkit::list("s2").width(130.0).selected_text(d.side2.label()).show_ui(ui, |ui| {
                                            for t in Side2::ALL {
                                                ui.selectable_value(&mut d.side2, t, t.label());
                                            }
                                        });
                                        if d.side2 == Side2::Blind {
                                            dim_field(ui, &mut d.depth2, &vars, 60.0);
                                        }
                                        if d.side2 == Side2::ToSelected && collector(ui, &self.end_ref_name(&d.to_ref2, d.to_point2), pick == Some(PickTarget::DepthRef2), 110.0).clicked() {
                                            act = Act::Pick(PickTarget::DepthRef2);
                                        }
                                    });
                                });
                                ui.end_row();
                                ui.label("Verjüngung hinzufügen");
                                ui.horizontal(|ui| {
                                    dim_field(ui, &mut d.taper, &vars, 60.0);
                                    ui.label("°");
                                });
                                ui.end_row();
                                ui.label("Verdrehung");
                                ui.horizontal(|ui| {
                                    dim_field(ui, &mut d.twist, &vars, 60.0);
                                    ui.label("°").on_hover_text("Das Profil dreht sich über die gesamte Tiefe um seinen Skizzenursprung (z. B. Schrägverzahnung). 0 = gerade.");
                                });
                                ui.end_row();
                            });
                        }
                        ("Optionen", FeatureKind::Revolve(d)) => {
                            labeled(ui, "Drehachse", |ui| {
                                let name = if d.axis_edge.is_some() { "Kante".into() } else { d.axis.as_ref().map(|a| self.axis_name(a)).unwrap_or_else(|| "Interne Mittellinie".into()) };
                                dlgkit::list("revaxis2").width(160.0).selected_text(name).show_ui(ui, |ui| {
                                    if ui.selectable_label(d.axis.is_none() && d.axis_edge.is_none(), "Interne Mittellinie").clicked() {
                                        d.axis = None;
                                        d.axis_edge = None;
                                    }
                                    let mut opts = vec![AxisRef::WorldX, AxisRef::WorldY, AxisRef::WorldZ];
                                    opts.extend(self.result.axes.iter().filter(|a| a.feature != f.id).map(|a| AxisRef::Axis(a.id)));
                                    for a in opts {
                                        if ui.selectable_label(d.axis == Some(a) && d.axis_edge.is_none(), self.axis_name(&a)).clicked() {
                                            d.axis = Some(a);
                                            d.axis_edge = None;
                                        }
                                    }
                                });
                                if ui.button("Im Modell…").on_hover_text("Eine Achse oder Kante im Modell wählen").clicked() {
                                    act = Act::Pick(PickTarget::RevolveAxis);
                                }
                            });
                            ui.add_enabled_ui(!d.surface, |ui| {
                                dlgkit::check(ui, &mut d.thin, "Dünn (Kurven aufdicken)");
                                if d.thin {
                                    labeled(ui, "Dicke", |ui| {
                                        dim_field(ui, &mut d.thickness, &vars, 60.0);
                                    });
                                    labeled(ui, "Wandseite", |ui| {
                                        dlgkit::list("revthinside2").width(90.0).selected_text(d.thin_side.label()).show_ui(ui, |ui| {
                                            for s in ThinSide::ALL {
                                                ui.selectable_value(&mut d.thin_side, s, s.label());
                                            }
                                        });
                                    });
                                }
                            });
                            ui.separator();
                            labeled(ui, "Seite 1 bis", |ui| {
                                let txt = if d.to_ref.is_some() || d.to_point.is_some() { self.end_ref_name(&d.to_ref, d.to_point) } else { "Winkel".into() };
                                if collector(ui, &txt, pick == Some(PickTarget::DepthRef), 120.0).on_hover_text("Bis ausgewählt: Ebene durch die Achse oder Bezugspunkt").clicked() {
                                    act = Act::Pick(PickTarget::DepthRef);
                                }
                                if (d.to_ref.is_some() || d.to_point.is_some()) && ui.small_button("✕").on_hover_text("Wieder mit Winkel drehen").clicked() {
                                    d.to_ref = None;
                                    d.to_point = None;
                                }
                            });
                            labeled(ui, "Seite 2 bis", |ui| {
                                let txt = if d.to_ref2.is_some() || d.to_point2.is_some() { self.end_ref_name(&d.to_ref2, d.to_point2) } else { "Winkel / keine".into() };
                                if collector(ui, &txt, pick == Some(PickTarget::DepthRef2), 120.0).on_hover_text("Bis ausgewählt für Seite 2").clicked() {
                                    act = Act::Pick(PickTarget::DepthRef2);
                                }
                                if (d.to_ref2.is_some() || d.to_point2.is_some()) && ui.small_button("✕").clicked() {
                                    d.to_ref2 = None;
                                    d.to_point2 = None;
                                }
                            });
                            ui.separator();
                            dlgkit::check(ui, &mut d.symmetric, "Symmetrisch zur Skizzierebene");
                            labeled(ui, "Winkel", |ui| {
                                dim_field(ui, &mut d.angle, &vars, 60.0);
                            });
                            ui.add_enabled_ui(!d.symmetric, |ui| {
                                let mut two = d.angle2.is_some();
                                if dlgkit::check(ui, &mut two, "Seite 2").changed() {
                                    d.angle2 = if two { Some(Dim::v(90.0)) } else { None };
                                }
                                if let Some(a2) = &mut d.angle2 {
                                    labeled(ui, "Winkel Seite 2", |ui| {
                                        dim_field(ui, a2, &vars, 60.0);
                                    });
                                }
                            });
                        }
                        ("Referenzen", FeatureKind::Sweep(d)) => {
                            labeled(ui, "Leitkurvenebene", |ui| {
                                if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::SketchPlane), 160.0).clicked() {
                                    act = Act::Pick(PickTarget::SketchPlane);
                                }
                            });
                            ui.horizontal(|ui| {
                                if ui.button("Leitkurve editieren...").clicked() {
                                    act = Act::Sketch(Slot::Trajectory);
                                }
                                if ui.button("Querschnitt editieren...").clicked() {
                                    act = Act::Sketch(Slot::Section);
                                }
                            });
                            ui.label(RichText::new("Der Querschnitt wird senkrecht zum Anfang der Leitkurve skizziert.").size(11.0).color(LABEL));
                            ui.separator();
                            ui.label(RichText::new("Schnittebenensteuerung").strong());
                            ui.add_enabled_ui(d.mode == SweepMode::Normal, |ui| {
                                ui.horizontal(|ui| {
                                    dlgkit::list("sworient").width(190.0).selected_text(d.orient.label()).show_ui(ui, |ui| {
                                        for o in SweepOrient::ALL {
                                            ui.selectable_value(&mut d.orient, o, o.label());
                                        }
                                    });
                                    if d.orient != SweepOrient::NormalToTrajectory {
                                        let cur = match (&d.orient_dir, &d.orient_plane) {
                                            (Some(a), _) => self.axis_name(a),
                                            (None, Some(p)) => format!("Normale von {}", self.plane_name(&Some(*p))),
                                            _ => "Richtung wählen".into(),
                                        };
                                        dlgkit::list("sworientdir").width(150.0).selected_text(cur).show_ui(ui, |ui| {
                                            let mut opts = vec![AxisRef::WorldX, AxisRef::WorldY, AxisRef::WorldZ];
                                            opts.extend(self.result.axes.iter().filter(|a| a.feature != f.id).map(|a| AxisRef::Axis(a.id)));
                                            for a in opts {
                                                if ui.selectable_label(d.orient_dir == Some(a), self.axis_name(&a)).clicked() {
                                                    d.orient_dir = Some(a);
                                                    d.orient_plane = None;
                                                }
                                            }
                                            ui.separator();
                                            let planes: Vec<u64> = self.data.features.iter().filter(|x| matches!(x.kind, FeatureKind::DatumPlane(_)) && x.id != f.id).map(|x| x.id).collect();
                                            for id in planes {
                                                let p = PlaneRef::Datum(id);
                                                if ui.selectable_label(d.orient_dir.is_none() && d.orient_plane == Some(p), format!("Normale von {}", self.plane_name(&Some(p)))).clicked() {
                                                    d.orient_dir = None;
                                                    d.orient_plane = Some(p);
                                                }
                                            }
                                        });
                                    }
                                });
                            });
                            ui.separator();
                            ui.label(RichText::new("Zusätzliche Leitkurven (variabler Querschnitt)").strong());
                            let mut del = None;
                            for i in 0..d.trajectories.len() {
                                ui.horizontal(|ui| {
                                    ui.label(format!("Zusätzliche Leitkurve {}  (TRAJ{}_X, TRAJ{}_Y)", i + 1, i + 1, i + 1));
                                    if ui.button("Editieren...").clicked() {
                                        act = Act::Sketch(Slot::Rail(i));
                                    }
                                    if ui.small_button("✕").on_hover_text("Leitkurve entfernen").clicked() {
                                        del = Some(i);
                                    }
                                });
                            }
                            if !d.trajectories.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.label("X-Leitkurve");
                                    let cur = d.x_traj.map(|i| format!("Zusätzliche Leitkurve {}", i + 1)).unwrap_or("Automatisch".into());
                                    dlgkit::list("swxtraj").width(170.0).selected_text(cur).show_ui(ui, |ui| {
                                        ui.selectable_value(&mut d.x_traj, None, "Automatisch");
                                        for i in 0..d.trajectories.len() {
                                            ui.selectable_value(&mut d.x_traj, Some(i), format!("Zusätzliche Leitkurve {}", i + 1));
                                        }
                                    })
                                    .response
                                    .on_hover_text("Die x-Achse des Querschnitts zeigt zum Durchstoßpunkt dieser Leitkurve");
                                });
                            }
                            if let Some(i) = del {
                                // keep the X-Leitkurve pointing at the same sketch
                                d.x_traj = match d.x_traj {
                                    Some(x) if x == i => None,
                                    Some(x) if x > i => Some(x - 1),
                                    x => x,
                                };
                                d.trajectories.remove(i);
                            }
                            if ui.add_enabled(!d.trajectory.is_empty() && d.mode == SweepMode::Normal, egui::Button::new("Leitkurve hinzufügen...")).clicked() {
                                act = Act::Sketch(Slot::Rail(d.trajectories.len()));
                            }
                            ui.label(
                                RichText::new("Querschnittsbemaßungen können TRAJPAR (0 am Anfang, 1 am Ende der Leitkurve) und TRAJn_X/TRAJn_Y (Durchstoßpunkt der Leitkurve n im Querschnitt) verwenden.")
                                    .size(11.0)
                                    .color(LABEL),
                            );
                        }
                        ("Schnitte", FeatureKind::Blend(d)) => {
                            labeled(ui, "Skizzierebene", |ui| {
                                if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::SketchPlane), 160.0).clicked() {
                                    act = Act::Pick(PickTarget::SketchPlane);
                                }
                            });
                            egui::Grid::new("blendsec").striped(true).show(ui, |ui| {
                                ui.label(RichText::new("#").strong());
                                ui.label(RichText::new("Schnitt").strong());
                                ui.label(RichText::new(if d.rotational { "Winkel zum vorherigen (°)" } else { "Versatz zum vorherigen" }).strong());
                                ui.end_row();
                                for i in 0..d.sections.len() {
                                    ui.label(format!("{}", i + 1));
                                    if ui.button(if d.sections[i].is_empty() { "Skizze..." } else { "Editieren..." }).clicked() {
                                        act = Act::Sketch(Slot::Blend(i));
                                    }
                                    if i > 0 {
                                        while d.offsets.len() < i {
                                            d.offsets.push(Dim::v(if d.rotational { 45.0 } else { 20.0 }));
                                        }
                                        dim_field(ui, &mut d.offsets[i - 1], &vars, 60.0);
                                    } else {
                                        ui.label("—");
                                    }
                                    ui.end_row();
                                }
                            });
                            if ui.button("Querschnitt einfügen").clicked() {
                                act = Act::Sketch(Slot::Blend(d.sections.len()));
                            }
                        }
                        ("Optionen", FeatureKind::Blend(d)) => {
                            dlgkit::check(ui, &mut d.flip, "Verbundrichtung umkehren");
                            ui.label(
                                RichText::new(if d.rotational {
                                    "Querschnitte werden um die Mittellinie von Querschnitt 1 gedreht und glatt verbunden."
                                } else {
                                    "Querschnitte werden mit geraden (Regel-)Flächen verbunden."
                                })
                                .size(11.0)
                                .color(LABEL),
                            );
                        }
                        ("Platzierung", FeatureKind::Hole(d)) => {
                            section_rule(ui, "Typ");
                            ui.horizontal(|ui| {
                                dlgkit::list("hole_place_type").width(250.0).selected_text(d.placement.label()).show_ui(ui, |ui| {
                                    for t in HolePlacement::ALL {
                                        ui.selectable_value(&mut d.placement, t, t.label());
                                    }
                                });
                                if ui.add(egui::Button::new(RichText::new("⇅").size(15.0)).min_size(vec2(30.0, 26.0))).on_hover_text("Bohrrichtung umkehren").clicked() {
                                    d.flip = !d.flip;
                                }
                            });
                            ui.add_space(8.0);
                            section_rule(ui, "Platzierung");
                            if collector_req(ui, &if d.plane.is_some() { pn(self, &d.plane) } else { "Keine Elemente".into() }, pick == Some(PickTarget::Plane), d.plane.is_none(), 300.0).clicked() {
                                act = Act::Pick(PickTarget::Plane);
                            }
                            ui.add_space(8.0);
                            section_rule(ui, "Versatzreferenzen");
                            let axis_name = |s: &App, a: &Option<AxisRef>| match a {
                                Some(AxisRef::Axis(id)) => s.displayed().axis(*id).map(|x| x.name.clone()).unwrap_or_else(|| "Achse".into()),
                                Some(AxisRef::WorldX) => "X-Achse".into(),
                                Some(AxisRef::WorldY) => "Y-Achse".into(),
                                Some(AxisRef::WorldZ) => "Z-Achse".into(),
                                None => "Achse wählen".into(),
                            };
                            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(6.0).show(ui, |ui| {
                                ui.set_width(288.0);
                                egui::Grid::new("holeplace").spacing(vec2(6.0, 8.0)).show(ui, |ui| match d.placement {
                                    HolePlacement::Linear => {
                                        for (reference, value, target, label) in
                                            [(&mut d.offset_x, &mut d.x, PickTarget::HoleOffsetX, "X"), (&mut d.offset_y, &mut d.y, PickTarget::HoleOffsetY, "Y")]
                                        {
                                            ui.label(label);
                                            let text = if reference.is_some() { pn(self, reference) } else { format!("Lokale {}-Achse", label) };
                                            if collector(ui, &text, pick == Some(target), 150.0).clicked() {
                                                act = Act::Pick(target);
                                            }
                                            ui.label(RichText::new("Versatz").size(11.5).color(LABEL));
                                            dim_field(ui, value, &vars, 50.0);
                                            if ui.small_button("✕").on_hover_text("Versatz wieder vom lokalen Ursprung messen").clicked() {
                                                *reference = None;
                                            }
                                            ui.end_row();
                                        }
                                    }
                                    HolePlacement::Radial | HolePlacement::Diameter => {
                                        ui.label("Achse");
                                        if collector_req(ui, &axis_name(self, &d.axis_ref), pick == Some(PickTarget::Axis), d.axis_ref.is_none(), 130.0).clicked() {
                                            act = Act::Pick(PickTarget::Axis);
                                        }
                                        ui.label(RichText::new(if d.placement == HolePlacement::Diameter { "Durchmesser" } else { "Radius" }).size(11.5).color(LABEL));
                                        dim_field(ui, &mut d.x, &vars, 50.0);
                                        ui.end_row();
                                        ui.label("Ebene");
                                        if collector(ui, &if d.angle_ref.is_some() { pn(self, &d.angle_ref) } else { "Ebene wählen".into() }, pick == Some(PickTarget::HoleAngleRef), 130.0).clicked() {
                                            act = Act::Pick(PickTarget::HoleAngleRef);
                                        }
                                        ui.label(RichText::new("Winkel").size(11.5).color(LABEL));
                                        dim_field(ui, &mut d.angle, &vars, 50.0);
                                        ui.end_row();
                                    }
                                    HolePlacement::Coaxial => {
                                        ui.label("Achse");
                                        if collector_req(ui, &axis_name(self, &d.axis_ref), pick == Some(PickTarget::Axis), d.axis_ref.is_none(), 200.0).clicked() {
                                            act = Act::Pick(PickTarget::Axis);
                                        }
                                        ui.end_row();
                                    }
                                    HolePlacement::OnPoint => {
                                        ui.label("Punkt");
                                        let name = d.point_ref.and_then(|id| self.displayed().points.iter().find(|p| p.id == id).map(|p| p.name.clone())).unwrap_or_else(|| "Punkt wählen".into());
                                        if collector_req(ui, &name, pick == Some(PickTarget::HolePoint), d.point_ref.is_none(), 200.0).clicked() {
                                            act = Act::Pick(PickTarget::HolePoint);
                                        }
                                        ui.end_row();
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            section_rule(ui, "Bohrungsorientierung");
                            ui.horizontal(|ui| {
                                if collector(ui, &if d.orient_ref.is_some() { pn(self, &d.orient_ref) } else { "Hier klicken, um Element hinzuzufügen".into() }, pick == Some(PickTarget::HoleOrient), 232.0).clicked() {
                                    act = Act::Pick(PickTarget::HoleOrient);
                                }
                                ui.add_enabled_ui(d.orient_ref.is_some(), |ui| {
                                    if ui.add(egui::Button::new("//").selected(!d.orient_normal).min_size(vec2(26.0, 26.0))).on_hover_text("Parallel zur Referenz").clicked() {
                                        d.orient_normal = false;
                                    }
                                    if ui.add(egui::Button::new("⊥").selected(d.orient_normal).min_size(vec2(26.0, 26.0))).on_hover_text("Normal zur Referenz").clicked() {
                                        d.orient_normal = true;
                                    }
                                });
                            });
                            if d.orient_ref.is_some() && ui.small_button("Orientierung entfernen").clicked() {
                                d.orient_ref = None;
                            }
                        }
                        ("Notiz", FeatureKind::Hole(d)) => {
                            dlgkit::check(ui, &mut d.note, "Notiz hinzufügen");
                            ui.add_space(6.0);
                            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).fill(if d.note { Color32::WHITE } else { Color32::from_rgb(244, 245, 246) }).inner_margin(8.0).show(ui, |ui| {
                                ui.set_width(288.0);
                                ui.set_min_height(60.0);
                                let text = crate::model::regen::hole_note_text(d, &vars);
                                ui.label(RichText::new(text).size(13.5).color(if d.note { TEXT } else { DIM_TEXT }));
                            });
                        }
                        ("Form", FeatureKind::Hole(d)) => {
                            hole_shape_diagram(ui, d, &vars);
                        }
                        ("Sätze", FeatureKind::Round(d)) => {
                            let mut active = self.round_set.min(d.sets.len() - 1);
                            let mut delete = None;
                            let mut new_set = false;
                            ui.horizontal_top(|ui| {
                                egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(4.0).show(ui, |ui| {
                                    ui.set_width(110.0);
                                    ui.set_min_height(360.0);
                                    ui.vertical(|ui| {
                                        for i in 0..d.sets.len() {
                                            let r = ui.add_sized([102.0, 24.0], egui::SelectableLabel::new(i == active, format!("Satz {}", i + 1)));
                                            if r.clicked() {
                                                active = i;
                                            }
                                            r.context_menu(|ui| {
                                                if ui.add_enabled(d.sets.len() > 1, egui::Button::new("Entfernen")).clicked() {
                                                    delete = Some(i);
                                                    ui.close_menu();
                                                }
                                            });
                                        }
                                        new_set = ui.add_sized([102.0, 24.0], egui::SelectableLabel::new(false, "*Neuer Satz")).clicked();
                                    });
                                });
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    let set = &mut d.sets[active];
                                    round_section_combo(ui, "roundshape_panel", set, 176.0);
                                    ui.add_enabled_ui(set.section.has_rho(), |ui| {
                                        if set.section.has_rho() {
                                            dim_field(ui, &mut set.rho, &vars, 176.0);
                                        } else {
                                            let mut zero = "0.000".to_string();
                                            ui.add(dlgkit::edit(&mut zero).desired_width(176.0));
                                        }
                                    })
                                    .response
                                    .on_hover_text("Konischer Parameter (0.05 bis 0.95)");
                                    dlgkit::list("round_method").width(176.0).selected_text(set.method.label()).show_ui(ui, |ui| {
                                        for m in [RoundMethod::RollingBall, RoundMethod::NormalToSpine] {
                                            ui.selectable_value(&mut set.method, m, m.label());
                                        }
                                    });
                                    let wide = |ui: &mut egui::Ui, label: &str, on: bool, enabled: bool| ui.add_enabled(enabled, egui::Button::new(label).selected(on).min_size(vec2(188.0, 30.0))).clicked();
                                    if wide(ui, "Flächen verlängern", set.extend_surfaces, true) {
                                        set.extend_surfaces = !set.extend_surfaces;
                                    }
                                    if wide(ui, "Vollrundung", set.full, set.edges.len() == 2) {
                                        set.full = !set.full;
                                        if set.full {
                                            set.curve = None;
                                            set.chord = false;
                                        }
                                    }
                                    if wide(ui, "Durch Kurve", set.curve.is_some() || pick == Some(PickTarget::RoundCurve), true) {
                                        if set.curve.is_some() {
                                            set.curve = None;
                                        } else {
                                            set.full = false;
                                            act = Act::Pick(PickTarget::RoundCurve);
                                        }
                                    }
                                    if wide(ui, "Sehne", set.chord, !set.full) {
                                        set.chord = !set.chord;
                                    }
                                });
                            });
                            if new_set {
                                let mut set = d.sets[active].clone();
                                set.edges.clear();
                                set.excluded.clear();
                                set.full = false;
                                set.curve = None;
                                d.sets.push(set);
                                active = d.sets.len() - 1;
                                act = Act::Pick(PickTarget::Edges);
                            }
                            if let Some(i) = delete {
                                d.sets.remove(i);
                                if i < active {
                                    active -= 1;
                                }
                                active = active.min(d.sets.len() - 1);
                            }
                            ui.add_space(6.0);
                            ui.label("Referenzen");
                            let set = &mut d.sets[active];
                            let names: Vec<String> = set.edges.iter().map(|e| edge_name(self.context.as_ref().unwrap_or(&self.result), &self.data, e)).collect();
                            if edge_references(ui, &mut set.edges, &names, pick == Some(PickTarget::Edges), "round") {
                                act = Act::Pick(PickTarget::Edges);
                            }
                            set.excluded.retain(|&i| i < set.edges.len());
                            if set.full && set.edges.len() != 2 {
                                set.full = false;
                            }
                            ui.add_space(6.0);
                            ui.label(RichText::new("Steuerkurve").color(if set.curve.is_some() || pick == Some(PickTarget::RoundCurve) { TEXT } else { DIM_TEXT }));
                            ui.horizontal(|ui| {
                                let text = match &set.curve {
                                    Some(c) => edge_name(self.context.as_ref().unwrap_or(&self.result), &self.data, c).replacen("Kante", "Kurve", 1),
                                    None => String::new(),
                                };
                                if collector(ui, &text, pick == Some(PickTarget::RoundCurve), 220.0).clicked() {
                                    act = Act::Pick(PickTarget::RoundCurve);
                                }
                                if set.curve.is_some() && ui.small_button("✕").clicked() {
                                    set.curve = None;
                                }
                            });
                            ui.add_space(6.0);
                            // Creo's value table: one row for a constant radius, start and end for a variable one
                            let value_name = if set.chord {
                                "Sehne"
                            } else if set.section.two_distances() {
                                "D1"
                            } else if set.section.has_rho() {
                                "Abstand"
                            } else {
                                "Radius"
                            };
                            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(4.0).show(ui, |ui| {
                                ui.set_width(300.0);
                                ui.set_min_height(90.0);
                                ui.add_enabled_ui(!set.full && set.curve.is_none(), |ui| {
                                    egui::Grid::new("round_values").striped(true).num_columns(if set.section.two_distances() { 3 } else { 2 }).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
                                        ui.label("Nr.");
                                        ui.label(value_name);
                                        if set.section.two_distances() {
                                            ui.label("D2");
                                        }
                                        ui.end_row();
                                        ui.label("1");
                                        dim_field(ui, &mut set.radius, &vars, 90.0);
                                        if set.section.two_distances() {
                                            dim_field(ui, &mut set.d2, &vars, 70.0);
                                        }
                                        ui.end_row();
                                        if set.variable {
                                            ui.label("2");
                                            dim_field(ui, &mut set.radius_end, &vars, 90.0);
                                            ui.end_row();
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        if !set.variable && ui.small_button("Radius hinzufügen").on_hover_text("Variable Rundung: einen zweiten Wert am Kantenende").clicked() {
                                            set.variable = true;
                                            set.radius_end = set.radius.clone();
                                        }
                                        if set.variable && ui.small_button("Radius entfernen").clicked() {
                                            set.variable = false;
                                        }
                                    });
                                });
                            });
                            self.round_set = active;
                        }
                        ("Sätze", FeatureKind::Chamfer(d)) => {
                            let mut active = self.round_set.min(d.additional_sets.len());
                            let mut remove_set = None;
                            let mut new_set = false;
                            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(4.0).show(ui, |ui| {
                                ui.set_width(300.0);
                                ui.set_min_height(120.0);
                                let n = d.additional_sets.len() + 1;
                                for i in 0..n {
                                    let r = ui.add_sized([290.0, 24.0], egui::SelectableLabel::new(active == i, format!("Satz {}", i + 1)));
                                    if r.clicked() {
                                        active = i;
                                    }
                                    r.context_menu(|ui| {
                                        if ui.add_enabled(n > 1 && !d.corner, egui::Button::new("Entfernen")).clicked() {
                                            remove_set = Some(i);
                                            ui.close_menu();
                                        }
                                    });
                                }
                                if !d.corner {
                                    new_set = ui.add_sized([290.0, 24.0], egui::SelectableLabel::new(false, "*Neuer Satz")).clicked();
                                }
                            });
                            if new_set {
                                let mut set = d.set_mut(active).clone();
                                set.edges.clear();
                                set.excluded.clear();
                                d.additional_sets.push(set);
                                active = d.additional_sets.len();
                                act = Act::Pick(PickTarget::Edges);
                            }
                            if let Some(i) = remove_set {
                                if i == 0 {
                                    d.primary = d.additional_sets.remove(0);
                                } else {
                                    d.additional_sets.remove(i - 1);
                                }
                                if i < active {
                                    active -= 1;
                                }
                                active = active.min(d.additional_sets.len());
                            }
                            ui.add_space(6.0);
                            let corner = d.corner;
                            let set = d.set_mut(active);
                            ui.label("Referenzen");
                            let names: Vec<String> = set.edges.iter().map(|e| edge_name(self.context.as_ref().unwrap_or(&self.result), &self.data, e)).collect();
                            if edge_references(ui, &mut set.edges, &names, pick == Some(PickTarget::Edges), "chamfer") {
                                act = Act::Pick(PickTarget::Edges);
                            }
                            set.excluded.retain(|&i| i < set.edges.len());
                            ui.add_space(6.0);
                            let (n1, n2) = set.kind.dim_names();
                            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(4.0).show(ui, |ui| {
                                ui.set_width(300.0);
                                ui.set_min_height(70.0);
                                egui::Grid::new("chamfer_values").striped(true).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
                                    ui.label("Nr.");
                                    ui.label(n1);
                                    if let Some(n2) = n2 {
                                        ui.label(n2);
                                    }
                                    ui.end_row();
                                    ui.label("1");
                                    if set.by_reference {
                                        ui.label(RichText::new("Referenz").color(LABEL));
                                    } else {
                                        dim_field(ui, &mut set.d1, &vars, 80.0);
                                    }
                                    if n2.is_some() {
                                        if set.kind == ChamferKind::AnglexD {
                                            dim_field(ui, &mut set.angle, &vars, 80.0);
                                        } else {
                                            dim_field(ui, &mut set.d2, &vars, 80.0);
                                        }
                                    }
                                    ui.end_row();
                                });
                            });
                            if !corner {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    dlgkit::list("chamfer_value_kind").width(120.0).selected_text(if set.by_reference { "Referenz" } else { "Wert" }).show_ui(ui, |ui| {
                                        ui.selectable_value(&mut set.by_reference, false, "Wert").on_hover_text("Den Abstand als Wert eingeben");
                                        if ui.selectable_value(&mut set.by_reference, true, "Referenz").on_hover_text("Der Abstand reicht bis zu einem gewählten Bezugspunkt").clicked() {
                                            act = Act::Pick(PickTarget::ChamferRef);
                                        }
                                    });
                                    if set.by_reference {
                                        let name = set.d_ref.and_then(|id| self.displayed().points.iter().find(|p| p.id == id).map(|p| p.name.clone())).unwrap_or_else(|| "Punkt wählen".into());
                                        if collector_req(ui, &name, pick == Some(PickTarget::ChamferRef), set.d_ref.is_none(), 160.0).clicked() {
                                            act = Act::Pick(PickTarget::ChamferRef);
                                        }
                                    }
                                });
                                ui.add_space(4.0);
                                chamfer_scheme_combo(ui, "chamfer_panel_scheme", set, 150.0);
                                ui.add_space(4.0);
                                dlgkit::list("chamfer_method").width(240.0).selected_text(set.method.label()).show_ui(ui, |ui| {
                                    for m in [ChamferMethod::OffsetSurfaces, ChamferMethod::TangentDistance] {
                                        ui.selectable_value(&mut set.method, m, m.label());
                                    }
                                });
                            }
                            self.round_set = active;
                        }
                        ("Übergänge", FeatureKind::Round(_) | FeatureKind::Chamfer(_)) => {
                            let is_round = matches!(f.kind, FeatureKind::Round(_));
                            let refs: Vec<EdgeRef> = match &f.kind {
                                FeatureKind::Round(d) => d.sets.iter().flat_map(|s| s.edges.iter().enumerate().filter(|(i, _)| !s.excluded.contains(i)).map(|(_, e)| *e)).collect(),
                                FeatureKind::Chamfer(d) => d.sets().flat_map(|s| s.edges.iter().enumerate().filter(|(i, _)| !s.excluded.contains(i)).map(|(_, e)| *e)).collect(),
                                _ => vec![],
                            };
                            let topo = &self.context.as_ref().unwrap_or(&self.result).topo;
                            let chains: Vec<crate::kernel::topology::EdgeChain> = refs.iter().filter_map(|e| topo.match_chain(e).map(|ci| topo.chains[ci].clone())).collect();
                            let tol = (topo.bbox.diagonal() * 1e-5).max(1e-6);
                            let corners = crate::model::regen::edge_corners(&chains, tol);
                            let list = match &mut f.kind {
                                FeatureKind::Round(d) => &mut d.transitions,
                                FeatureKind::Chamfer(d) => &mut d.transitions,
                                _ => unreachable!(),
                            };
                            ui.label("Übergänge");
                            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(6.0).show(ui, |ui| {
                                ui.set_width(300.0);
                                ui.set_min_height(120.0);
                                if corners.is_empty() {
                                    ui.label(RichText::new("Keine Übergänge: die gewählten Kanten treffen sich in keiner Ecke.").size(12.0).color(LABEL));
                                }
                                let kinds: &[TransitionKind] = if is_round { &[TransitionKind::Standard, TransitionKind::Sphere] } else { &[TransitionKind::Standard, TransitionKind::CornerChamfer] };
                                for (k, (p, edges)) in corners.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.label(format!("Übergang {}  ({} Kanten)", k + 1, edges.len())).on_hover_text(format!("Ecke bei ({}, {}, {})", fmt_num(p.x, 1), fmt_num(p.y, 1), fmt_num(p.z, 1)));
                                        let mut cur = crate::model::regen::transition_at(list, *p, tol);
                                        let before = cur;
                                        dlgkit::list(("trans", k)).width(150.0).selected_text(cur.label()).show_ui(ui, |ui| {
                                            for t in kinds {
                                                ui.selectable_value(&mut cur, *t, t.label());
                                            }
                                        });
                                        if cur != before {
                                            list.retain(|t| (t.point - *p).length() >= tol);
                                            if cur != TransitionKind::Standard {
                                                list.push(Transition { point: *p, kind: cur });
                                            }
                                        }
                                    });
                                }
                            });
                            ui.label(
                                RichText::new(if is_round { "Kugelecke: drei Rundungen gleichen Radius laufen in einer Kugelfläche zusammen." } else { "Eckfase: die Spitze, an der drei Fasen zusammenlaufen, wird eben abgeschnitten." })
                                    .size(11.0)
                                    .color(LABEL),
                            );
                        }
                        ("Stücke", FeatureKind::Round(_) | FeatureKind::Chamfer(_)) => {
                            let topo = self.context.as_ref().unwrap_or(&self.result).topo.clone();
                            let active = self.round_set;
                            let set_edges: Option<(&mut Vec<EdgeRef>, &mut Vec<usize>)> = match &mut f.kind {
                                FeatureKind::Round(d) => {
                                    let i = active.min(d.sets.len() - 1);
                                    let s = &mut d.sets[i];
                                    Some((&mut s.edges, &mut s.excluded))
                                }
                                FeatureKind::Chamfer(d) => {
                                    let i = active.min(d.additional_sets.len());
                                    let s = d.set_mut(i);
                                    Some((&mut s.edges, &mut s.excluded))
                                }
                                _ => None,
                            };
                            if let Some((edges, excluded)) = set_edges {
                                ui.label(format!("Stücke von Satz {}", active + 1));
                                egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(6.0).show(ui, |ui| {
                                    ui.set_width(300.0);
                                    ui.set_min_height(120.0);
                                    if edges.is_empty() {
                                        ui.label(RichText::new("Keine Elemente").color(LABEL));
                                    }
                                    for (i, e) in edges.iter().enumerate() {
                                        let len = topo.match_chain(e).map(|ci| topo.chains[ci].points.windows(2).map(|w| (w[1] - w[0]).length()).sum::<f64>()).unwrap_or(0.0);
                                        let mut on = !excluded.contains(&i);
                                        if dlgkit::check(ui, &mut on, format!("Stück {}   Länge {}", i + 1, fmt_num(len, 2))).on_hover_text("Ausgeschaltete Stücke werden nicht gerundet").changed() {
                                            if on {
                                                excluded.retain(|&x| x != i);
                                            } else {
                                                excluded.push(i);
                                            }
                                        }
                                    }
                                });
                                ui.label(RichText::new("Ein ausgeschlossenes Stück bleibt im Satz, wird aber nicht bearbeitet.").size(11.0).color(LABEL));
                            }
                        }
                        ("Optionen", FeatureKind::Round(_) | FeatureKind::Chamfer(_)) => {
                            let surface = match &mut f.kind {
                                FeatureKind::Round(d) => &mut d.surface,
                                FeatureKind::Chamfer(d) => &mut d.surface,
                                _ => unreachable!(),
                            };
                            section_rule(ui, "Anhängen");
                            if dlgkit::choice(ui, !*surface, "Volumenkörper").on_hover_text("Den Volumenkörper abrunden bzw. abschrägen").clicked() {
                                *surface = false;
                            }
                            if dlgkit::choice(ui, *surface, "Fläche").on_hover_text("Die Rundung als Fläche erzeugen; der Volumenkörper bleibt unverändert").clicked() {
                                *surface = true;
                            }
                            ui.add_space(6.0);
                            let mut new_surface = *surface;
                            ui.add_enabled_ui(false, |ui| dlgkit::check(ui, &mut new_surface, "Neue Fläche erstellen")).inner
                                .on_disabled_hover_text("Eine Fläche aus Kanten eines Volumenkörpers ist immer eine neue Sammelfläche.");
                            if let FeatureKind::Round(d) = &mut f.kind {
                                section_rule(ui, "Qualität");
                                dlgkit::check(ui, &mut d.fine, "Feine Rundungen")
                                    .on_hover_text("Feinere Rundungsflächen; Rundungen, die sich in einer Ecke treffen, werden auf Gehrung geschnitten");
                            }
                        }
                        ("Referenzen", FeatureKind::Shell(ShellDef { faces, .. })) | ("Referenzen", FeatureKind::Draft(DraftDef { faces, .. })) => {
                            ui.label("Flächen");
                            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(4.0).show(ui, |ui| {
                                ui.set_min_height(60.0);
                                ui.set_width(290.0);
                                let mut remove = None;
                                for (i, fr) in faces.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.label(format!("Fläche {}   Normale ({}, {}, {})", i + 1, fmt_num(fr.normal.x, 2), fmt_num(fr.normal.y, 2), fmt_num(fr.normal.z, 2)));
                                        if ui.small_button("✕").clicked() {
                                            remove = Some(i);
                                        }
                                    });
                                }
                                if let Some(i) = remove {
                                    faces.remove(i);
                                }
                            });
                            if ui.button(if pick == Some(PickTarget::Faces) { "Auswahl beendet" } else { "Flächen hinzufügen..." }).clicked() {
                                act = Act::Pick(PickTarget::Faces);
                            }
                        }
                        ("Referenzen", FeatureKind::Rib(d)) => {
                            labeled(ui, "Skizzierebene", |ui| {
                                if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::SketchPlane), 160.0).clicked() {
                                    act = Act::Pick(PickTarget::SketchPlane);
                                }
                            });
                            if ui.button(if d.sketch.is_empty() { "Skizze definieren..." } else { "Skizze editieren..." }).clicked() {
                                act = Act::Sketch(Slot::Main);
                            }
                            ui.label(
                                RichText::new("Die offene Skizze wird bis zum Volumen geschlossen; die Rippe wächst auf der Seite, auf der das Volumen liegt.")
                                    .size(11.0)
                                    .color(LABEL),
                            );
                        }
                        ("Referenzen", FeatureKind::Helix(d)) => {
                            labeled(ui, "Profilebene", |ui| {
                                if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::SketchPlane), 160.0).clicked() {
                                    act = Act::Pick(PickTarget::SketchPlane);
                                }
                            });
                            ui.horizontal(|ui| {
                                if ui.button("Profil editieren...").clicked() {
                                    act = Act::Sketch(Slot::Trajectory);
                                }
                                if ui.button("Querschnitt editieren...").clicked() {
                                    act = Act::Sketch(Slot::Section);
                                }
                            });
                            ui.label(RichText::new("Profil: Mittellinie als Achse und eine offene Kette, deren Abstand zur Achse den Radius vorgibt.").size(11.0).color(LABEL));
                        }
                        ("Optionen", FeatureKind::Helix(d)) => {
                            labeled(ui, "Steigung", |ui| {
                                dim_field(ui, &mut d.pitch, &vars, 70.0);
                            });
                            dlgkit::check(ui, &mut d.left_handed, "Linksgängig (sonst rechtsgängig)");
                            ui.label(RichText::new("Querschnittsausrichtung: durch die Achse").size(11.0).color(LABEL));
                        }
                        ("Referenzen", FeatureKind::Thread(d)) => {
                            labeled(ui, "Gewindefläche", |ui| {
                                if collector(ui, if d.face.is_some() { "Zylinderfläche" } else { "Fläche wählen" }, pick == Some(PickTarget::Surface), 160.0).clicked() {
                                    act = Act::Pick(PickTarget::Surface);
                                }
                            });
                            dlgkit::check(ui, &mut d.flip, "Am anderen Ende der Fläche beginnen");
                            egui::Grid::new("thr").show(ui, |ui| {
                                ui.label("Durchmesser");
                                dim_field(ui, &mut d.diameter, &vars, 70.0);
                                ui.end_row();
                                ui.label("Steigung");
                                dim_field(ui, &mut d.pitch, &vars, 70.0);
                                ui.end_row();
                                ui.label("Länge");
                                dim_field(ui, &mut d.length, &vars, 70.0);
                                ui.end_row();
                            });
                        }
                        ("Referenzen", FeatureKind::Mirror(d)) => {
                            labeled(ui, "Spiegelebene", |ui| {
                                if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::Plane), 160.0).clicked() {
                                    act = Act::Pick(PickTarget::Plane);
                                }
                            });
                            ui.label("KEs (leer = gesamte Geometrie)");
                            if ui.button("KEs wählen...").clicked() {
                                act = Act::Pick(PickTarget::Features);
                            }
                        }
                        ("Referenzen", FeatureKind::Pattern(d)) => {
                            ui.label("Gemusterte KEs");
                            for id in &d.features {
                                ui.label(format!("• {}", self.data.feature(*id).map(|f| f.name.clone()).unwrap_or_default()));
                            }
                            if ui.button("KEs wählen...").clicked() {
                                act = Act::Pick(PickTarget::Features);
                            }
                        }
                        ("Optionen", FeatureKind::Pattern(d)) => {
                            ui.label(RichText::new("Musterelemente werden als identische Kopien der gewählten KEs regeneriert.").size(11.0).color(LABEL));
                            ui.add_space(6.0);
                            ui.label(RichText::new("Instanzen").strong());
                            ui.label(RichText::new("Abgewählte Instanzen werden ausgelassen (Index Richtung 1, Richtung 2).").size(11.0).color(LABEL));
                            let list = self.displayed().pattern_instances.get(&ed.feature.id).cloned().unwrap_or_default();
                            if list.is_empty() {
                                ui.label("Nach dem Regenerieren erscheinen hier die Instanzen.");
                            }
                            egui::ScrollArea::vertical().max_height(160.0).id_salt("patinst").show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (l, _) in &list {
                                        let mut on = !d.excluded.contains(l);
                                        if dlgkit::check(ui, &mut on, format!("{},{}", l[0], l[1])).changed() {
                                            if on {
                                                d.excluded.retain(|x| x != l);
                                            } else {
                                                d.excluded.push(*l);
                                            }
                                        }
                                    }
                                });
                            });
                            if !d.excluded.is_empty() && ui.button("Alle wieder einschließen").clicked() {
                                d.excluded.clear();
                            }
                        }
                        _ => {}
                    }
            });
        });
        if close {
            self.dash_panel = None;
        }
        if f != ed.feature {
            let nf = f;
            self.update_editor(|x| *x = nf);
        }
        self.run_act(act);
    }

    /// Creo's "Skizze" dialog opened from Platzierung ▸ Definieren... of a Profil or Drehen:
    /// sketch plane, view direction and the (standard) orientation reference.
    pub fn sketch_setup_dialog(&mut self, ctx: &egui::Context) {
        if self.sketch_dlg.is_none() || self.sketch.is_some() {
            return;
        }
        let Some(ed) = self.editor.clone() else { return };
        let pick = ed.pick;
        let plane = ed.feature.kind.sketch_plane();
        let shown = self.context.clone().unwrap_or_else(|| self.result.clone());
        let orient = plane.and_then(|p| shown.frame_for(&p)).and_then(|fr| default_orientation(&shown, &fr));
        let prev = self.previous_sketch_plane();
        let mut act = Act::None;
        let mut flip = false;
        let mut use_prev = false;
        let mut cancel = false;
        let mut x_open = true;
        x_open &= dlgkit::Dlg::new("sketch_setup", "Skizze").at(pos2(self.viewport_size.0 + 20.0, 170.0)).width(470.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let _ = ui.selectable_label(true, RichText::new("Platzierung").size(13.5));
            });
            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_width(446.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                section_rule(ui, "Skizzierebene");
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new("Ebene").size(13.5));
                    let active = pick == Some(PickTarget::SketchPlane);
                    let name = if plane.is_some() { self.plane_name(&plane) } else { String::new() };
                    if collector(ui, &name, active, 160.0).clicked() && !active {
                        act = Act::Pick(PickTarget::SketchPlane);
                    }
                    if ui
                        .add_enabled(prev.is_some(), egui::Button::new(RichText::new("Vorherig. verwenden").size(13.5)).min_size(vec2(0.0, 26.0)))
                        .on_hover_text("Die Skizzierebene des vorherigen Skizzen-KEs verwenden")
                        .clicked()
                    {
                        use_prev = true;
                    }
                });
                section_rule(ui, "Skizzenorientierung");
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new("Skizzen-Ansichtsrichtung").size(13.5));
                    if ui
                        .add_enabled(plane.is_some(), egui::Button::new(RichText::new("Umkehren").size(13.5)).min_size(vec2(0.0, 26.0)))
                        .on_hover_text("Die Seite umkehren, von der auf die Skizzierebene geschaut wird (und in die das Profil zeigt)")
                        .clicked()
                    {
                        flip = true;
                    }
                });
                egui::Grid::new("sk_orient").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new("Referenz").size(13.5));
                    });
                    collector(ui, &orient.as_ref().map(|o| o.0.clone()).unwrap_or_default(), false, 300.0)
                        .on_hover_text("Standardreferenz: SolidWork richtet die Skizze nach der Standardbezugsebene aus");
                    ui.end_row();
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new("Orientierung").size(13.5));
                    });
                    ui.add_enabled_ui(false, |ui| {
                        dlgkit::list("sk_orient_dir").width(90.0).selected_text(orient.as_ref().map(|o| o.1).unwrap_or("")).show_ui(ui, |_| {});
                    });
                    ui.end_row();
                });
            });
            let (go, no) = dlgkit::ok_cancel(ui, "Skizze", plane.is_some());
            if go {
                act = Act::Sketch(Slot::Main);
            }
            cancel |= no;
        });
        if use_prev {
            if let Some(p) = prev {
                self.update_editor(|f| f.kind.set_sketch_plane(p));
                if let Some(e) = &mut self.editor {
                    e.pick = None;
                }
            }
        }
        if flip {
            self.update_editor(|f| match &mut f.kind {
                FeatureKind::Extrude(d) => d.flip = !d.flip,
                FeatureKind::Revolve(d) => d.flip = !d.flip,
                _ => {}
            });
        }
        if cancel || !x_open {
            self.cancel_sketch_dialog();
            return;
        }
        self.run_act(act);
    }

    /// Setup ▸ Skizzen-Setup while sketching: the same "Skizze" dialog; Skizze moves the sketch to
    /// the chosen plane.
    pub fn sketch_resetup_dialog(&mut self, ctx: &egui::Context) {
        let Some((plane, flip)) = self.resetup else { return };
        let shown = self.context.clone().unwrap_or_else(|| self.result.clone());
        let orient = shown.frame_for(&plane).and_then(|fr| default_orientation(&shown, &fr));
        let prev = self.previous_sketch_plane();
        let (mut go, mut cancel, mut x_open, mut new_flip, mut new_plane) = (false, false, true, flip, plane);
        x_open &= dlgkit::Dlg::new("sketch_resetup", "Skizze").at(pos2(self.viewport_size.0 + 20.0, 170.0)).width(470.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let _ = ui.selectable_label(true, RichText::new("Platzierung").size(13.5));
            });
            egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_width(446.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                section_rule(ui, "Skizzierebene");
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new("Ebene").size(13.5));
                    collector(ui, &self.plane_name(&Some(plane)), true, 160.0);
                    if ui.add_enabled(prev.is_some(), egui::Button::new(RichText::new("Vorherig. verwenden").size(13.5)).min_size(vec2(0.0, 26.0))).clicked() {
                        if let Some(p) = prev {
                            new_plane = p;
                        }
                    }
                });
                section_rule(ui, "Skizzenorientierung");
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new("Skizzen-Ansichtsrichtung").size(13.5));
                    if ui.add(egui::Button::new(RichText::new("Umkehren").size(13.5)).selected(flip).min_size(vec2(0.0, 26.0))).clicked() {
                        new_flip = !flip;
                    }
                });
                egui::Grid::new("sk_reorient").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new("Referenz").size(13.5));
                    });
                    collector(ui, &orient.as_ref().map(|o| o.0.clone()).unwrap_or_default(), false, 300.0);
                    ui.end_row();
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new("Orientierung").size(13.5));
                    });
                    ui.add_enabled_ui(false, |ui| {
                        dlgkit::list("sk_reorient_dir").width(90.0).selected_text(orient.as_ref().map(|o| o.1).unwrap_or("")).show_ui(ui, |_| {});
                    });
                    ui.end_row();
                });
            });
            let (o, c) = dlgkit::ok_cancel(ui, "Skizze", true);
            go |= o;
            cancel |= c;
        });
        if cancel || !x_open {
            self.resetup = None;
            return;
        }
        if go {
            self.resetup = None;
            let same = self.editor.as_ref().and_then(|e| e.feature.kind.sketch_plane()) == Some(new_plane);
            if !same || new_flip {
                self.resetup_sketch(new_plane, new_flip);
            }
            return;
        }
        self.resetup = Some((new_plane, new_flip));
    }

    /// Creo-style dialog boxes for datum features and the sketch setup.
    pub fn datum_dialog(&mut self, ctx: &egui::Context) {
        let Some(ed) = self.editor.clone() else { return };
        if !Self::uses_dialog(&ed.feature.kind) || self.sketch.is_some() {
            return;
        }
        let vars = self.ed_vars();
        let mut f = ed.feature.clone();
        let mut act = Act::None;
        let pick = ed.pick;
        let title = match f.kind {
            FeatureKind::DatumPlane(_) => "Bezugsebene",
            FeatureKind::DatumAxis(_) => "Bezugsachse",
            FeatureKind::DatumPoint(_) => "Bezugspunkt",
            FeatureKind::DatumCsys(_) => "Koordinatensystem",
            FeatureKind::Curve(_) => "Kurve durch Punkte",
            _ => "Skizze",
        };
        let tabs: &[&str] = match f.kind {
            FeatureKind::Sketch(_) | FeatureKind::Curve(_) => &["Platzierung", "Eigenschaften"],
            FeatureKind::DatumCsys(_) => &["Ursprung", "Ausrichtung", "Eigenschaften"],
            _ => &["Platzierung", "Anzeige", "Eigenschaften"],
        };
        let err = self.editor_error();
        let mut x_open = true;
        x_open &= dlgkit::Dlg::new("datum_dialog", title).at(pos2(320.0, 170.0)).width(330.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (i, t) in tabs.iter().enumerate() {
                    if ui.selectable_label(self.dialog_tab == i as u8, *t).clicked() {
                        self.dialog_tab = i as u8;
                    }
                }
            });
            ui.separator();
            let tab = tabs.get(self.dialog_tab as usize).copied().unwrap_or(tabs[0]);
            let pn = |s: &App, r: &Option<PlaneRef>| s.plane_name(r);
            match (tab, &mut f.kind) {
                ("Eigenschaften", _) => {
                    labeled(ui, "Name", |ui| {
                        ui.add(dlgkit::edit(&mut f.name).desired_width(200.0));
                    });
                }
                ("Platzierung", FeatureKind::DatumPlane(d)) => {
                    dlgkit::list("dpk").width(200.0).selected_text(d.kind.label()).show_ui(ui, |ui| {
                        for (k, label) in PlaneKind::USER {
                            ui.selectable_value(&mut d.kind, k, label);
                        }
                    });
                    ui.label("Referenzen");
                    let point_names = |s: &App, ids: &[u64]| -> String {
                        if ids.is_empty() {
                            return String::new();
                        }
                        ids.iter().map(|id| s.data.feature(*id).map(|f| f.name.clone()).unwrap_or_else(|| "?".into())).collect::<Vec<_>>().join(", ")
                    };
                    let uses_ref = matches!(d.kind, PlaneKind::Offset | PlaneKind::Angle | PlaneKind::Midplane | PlaneKind::ParallelThroughPoint | PlaneKind::Tangent);
                    if d.kind == PlaneKind::Tangent {
                        ui.horizontal(|ui| {
                            let text = if d.face.is_some() { "1 Zylinderfläche" } else { "Zylinderfläche wählen" };
                            if collector(ui, text, pick == Some(PickTarget::Faces), 200.0).clicked() {
                                act = Act::Pick(PickTarget::Faces);
                            }
                            ui.label("Tangential");
                        });
                    }
                    if uses_ref {
                        ui.horizontal(|ui| {
                            if collector(ui, &pn(self, &d.reference), pick == Some(PickTarget::Plane), 200.0).clicked() {
                                act = Act::Pick(PickTarget::Plane);
                            }
                            ui.label(match d.kind {
                                PlaneKind::Offset => "Versatz",
                                PlaneKind::Midplane => "Mittelebene",
                                PlaneKind::ParallelThroughPoint | PlaneKind::Tangent => "Parallel",
                                _ => "Versatz",
                            });
                        });
                    }
                    if d.kind == PlaneKind::Midplane {
                        ui.horizontal(|ui| {
                            if collector(ui, &pn(self, &d.reference2), pick == Some(PickTarget::Plane2), 200.0).clicked() {
                                act = Act::Pick(PickTarget::Plane2);
                            }
                            ui.label("Mittelebene");
                        });
                    }
                    if matches!(d.kind, PlaneKind::Angle | PlaneKind::NormalToAxis) {
                        ui.horizontal(|ui| {
                            let an = d.axis.map(|a| self.axis_name(&a)).unwrap_or("Eine Achse wählen".into());
                            if collector(ui, &an, pick == Some(PickTarget::Plane2), 200.0).clicked() {
                                act = Act::Pick(PickTarget::Plane2);
                            }
                            ui.label(if d.kind == PlaneKind::Angle { "Durch" } else { "Normal" });
                        });
                    }
                    if matches!(d.kind, PlaneKind::ThreePoints | PlaneKind::NormalToAxis | PlaneKind::ParallelThroughPoint) {
                        let want = if d.kind == PlaneKind::ThreePoints { 3 } else { 1 };
                        ui.horizontal(|ui| {
                            let names = point_names(self, &d.points);
                            let text = if names.is_empty() { if want == 3 { "Drei Bezugspunkte wählen".to_string() } else { "Einen Bezugspunkt wählen".to_string() } } else { names };
                            if collector(ui, &text, pick == Some(PickTarget::Points), 200.0).clicked() {
                                act = Act::Pick(PickTarget::Points);
                            }
                            ui.label("Durch");
                        });
                    }
                    match d.kind {
                        PlaneKind::Angle => {
                            ui.group(|ui| {
                                labeled(ui, "Drehung", |ui| {
                                    dim_field(ui, &mut d.angle, &vars, 80.0);
                                    ui.label("°");
                                });
                            });
                        }
                        PlaneKind::Offset => {
                            ui.group(|ui| {
                                labeled(ui, "Versatz   Verschiebung", |ui| {
                                    dim_field(ui, &mut d.offset, &vars, 80.0);
                                });
                            });
                        }
                        PlaneKind::Midplane => {
                            ui.label(RichText::new("Parallele Referenzen: Ebene in der Mitte. Nicht parallele: Winkelhalbierende (Anzeige ▸ Umkehren wählt die zweite).").size(11.0).color(LABEL));
                        }
                        _ => {}
                    }
                }
                ("Anzeige", FeatureKind::DatumPlane(d)) => {
                    if ui.button("Umkehren").clicked() {
                        d.flip = !d.flip;
                    }
                    ui.label(RichText::new("Kehrt die Ebene auf die andere Seite ihrer Referenz.").size(11.0).color(LABEL));
                }
                ("Platzierung", FeatureKind::DatumAxis(d)) => {
                    dlgkit::list("dak").width(200.0).selected_text(d.kind.label()).show_ui(ui, |ui| {
                        for (k, label) in AxisKind::USER {
                            ui.selectable_value(&mut d.kind, k, label);
                        }
                    });
                    ui.label("Referenzen");
                    match d.kind {
                        AxisKind::TwoPlanes => {
                            ui.horizontal(|ui| {
                                if collector(ui, &pn(self, &d.p1), pick == Some(PickTarget::Plane), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Plane);
                                }
                                ui.label("Durch");
                            });
                            ui.horizontal(|ui| {
                                if collector(ui, &pn(self, &d.p2), pick == Some(PickTarget::Plane2), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Plane2);
                                }
                                ui.label("Durch");
                            });
                        }
                        AxisKind::World => {
                            ui.horizontal(|ui| {
                                for (i, n) in ["X", "Y", "Z"].iter().enumerate() {
                                    ui.selectable_value(&mut d.world, i as u8, format!("BASIS: {}", n));
                                }
                            });
                        }
                        AxisKind::Normal => {
                            ui.horizontal(|ui| {
                                if collector(ui, &pn(self, &d.p1), pick == Some(PickTarget::Plane2), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Plane2);
                                }
                                ui.label("Normal");
                            });
                            ui.horizontal(|ui| {
                                labeled(ui, "Versatz X", |ui| {
                                    dim_field(ui, &mut d.x, &vars, 60.0);
                                });
                                labeled(ui, "Y", |ui| {
                                    dim_field(ui, &mut d.y, &vars, 60.0);
                                });
                            });
                        }
                        AxisKind::TwoPoints => {
                            ui.horizontal(|ui| {
                                let names: Vec<String> = d.points.iter().map(|id| self.data.feature(*id).map(|f| f.name.clone()).unwrap_or_else(|| "?".into())).collect();
                                let text = if names.is_empty() { "Zwei Bezugspunkte wählen".to_string() } else { names.join(", ") };
                                if collector(ui, &text, pick == Some(PickTarget::Points), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Points);
                                }
                                ui.label("Durch");
                            });
                        }
                        AxisKind::Edge => {
                            ui.horizontal(|ui| {
                                let text = if d.edge.is_some() { "1 Kante" } else { "Eine Kante wählen" };
                                if collector(ui, text, pick == Some(PickTarget::Edges), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Edges);
                                }
                                ui.label("Durch");
                            });
                            ui.label(RichText::new("Gerade Kante: Achse entlang der Kante. Kreisförmige Kante: Achse durch den Mittelpunkt.").size(11.0).color(LABEL));
                        }
                        AxisKind::Surface => {
                            ui.horizontal(|ui| {
                                let text = if d.face.is_some() { "1 Fläche" } else { "Zylinder- oder Kegelfläche wählen" };
                                if collector(ui, text, pick == Some(PickTarget::Faces), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Faces);
                                }
                                ui.label("Durch");
                            });
                        }
                    }
                }
                ("Platzierung", FeatureKind::DatumPoint(d)) => {
                    dlgkit::list("dpt_kind").width(200.0).selected_text(d.kind.label()).show_ui(ui, |ui| {
                        for (k, label) in PointKind::ALL {
                            ui.selectable_value(&mut d.kind, k, label);
                        }
                    });
                    match d.kind {
                        PointKind::Offset => {
                            let csys: Vec<(u64, String)> = self.data.features.iter().filter(|x| matches!(x.kind, FeatureKind::DatumCsys(_))).map(|x| (x.id, x.name.clone())).collect();
                            let cur = d.csys.and_then(|id| csys.iter().find(|c| c.0 == id).map(|c| c.1.clone())).unwrap_or_else(|| "BASIS".into());
                            labeled(ui, "Koordinatensystem", |ui| {
                                dlgkit::list("dpt_csys").width(120.0).selected_text(cur).show_ui(ui, |ui| {
                                    ui.selectable_value(&mut d.csys, None, "BASIS");
                                    for (id, n) in &csys {
                                        ui.selectable_value(&mut d.csys, Some(*id), n);
                                    }
                                });
                            });
                            labeled(ui, "Versatztyp", |ui| {
                                dlgkit::list("dpt_coord").width(120.0).selected_text(CoordType::ALL.iter().find(|c| c.0 == d.coord).map(|c| c.1).unwrap_or("")).show_ui(ui, |ui| {
                                    for (c, l) in CoordType::ALL {
                                        ui.selectable_value(&mut d.coord, c, l);
                                    }
                                });
                            });
                            let names = d.coord.names();
                            egui::Grid::new("dpt").show(ui, |ui| {
                                for (k, dim) in [&mut d.x, &mut d.y, &mut d.z].into_iter().enumerate() {
                                    ui.label(names[k]);
                                    dim_field(ui, dim, &vars, 80.0);
                                    ui.end_row();
                                }
                            });
                        }
                        PointKind::OnEdge => {
                            ui.horizontal(|ui| {
                                let text = if d.edge.is_some() { "1 Kante" } else { "Eine Kante wählen" };
                                if collector(ui, text, pick == Some(PickTarget::Edges), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Edges);
                                }
                                ui.label("Auf");
                            });
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut d.by_length, false, "Verhältnis");
                                ui.selectable_value(&mut d.by_length, true, "Reell (Länge)");
                                dim_field(ui, &mut d.ratio, &vars, 80.0);
                            });
                            dlgkit::check(ui, &mut d.from_end, "Vom anderen Ende messen");
                        }
                        PointKind::AxisPlane => {
                            ui.horizontal(|ui| {
                                let an = d.axis.map(|a| self.axis_name(&a)).unwrap_or("Eine Achse wählen".into());
                                if collector(ui, &an, pick == Some(PickTarget::Axis), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Axis);
                                }
                                ui.label("Achse");
                            });
                            ui.horizontal(|ui| {
                                if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::Plane), 200.0).clicked() {
                                    act = Act::Pick(PickTarget::Plane);
                                }
                                ui.label("Ebene");
                            });
                        }
                    }
                }
                ("Platzierung", FeatureKind::Sketch(d)) => {
                    ui.label(RichText::new("Skizzierebene").strong());
                    labeled(ui, "Ebene", |ui| {
                        if collector(ui, &pn(self, &d.plane), pick == Some(PickTarget::SketchPlane), 200.0).clicked() {
                            act = Act::Pick(PickTarget::SketchPlane);
                        }
                    });
                    ui.label(RichText::new("Skizzenausrichtung").strong());
                    ui.label(RichText::new("Referenz: Standard (aus der Ebene abgeleitet)    Ausrichtung: Rechts").size(11.0).color(LABEL));
                }
                ("Ursprung", FeatureKind::DatumCsys(d)) => {
                    ui.label("Referenz: BASIS   •   Versatztyp: Kartesisch");
                    egui::Grid::new("csysorg").show(ui, |ui| {
                        ui.label("X");
                        dim_field(ui, &mut d.x, &vars, 80.0);
                        ui.end_row();
                        ui.label("Y");
                        dim_field(ui, &mut d.y, &vars, 80.0);
                        ui.end_row();
                        ui.label("Z");
                        dim_field(ui, &mut d.z, &vars, 80.0);
                        ui.end_row();
                    });
                }
                ("Ausrichtung", FeatureKind::DatumCsys(d)) => {
                    ui.label("Bezüglich ausgewähltem Koordinatensystem ausrichten (Drehung um X, dann Y, dann Z)");
                    egui::Grid::new("csysrot").show(ui, |ui| {
                        ui.label("Um X");
                        dim_field(ui, &mut d.rx, &vars, 80.0);
                        ui.label("°");
                        ui.end_row();
                        ui.label("Um Y");
                        dim_field(ui, &mut d.ry, &vars, 80.0);
                        ui.label("°");
                        ui.end_row();
                        ui.label("Um Z");
                        dim_field(ui, &mut d.rz, &vars, 80.0);
                        ui.label("°");
                        ui.end_row();
                    });
                }
                ("Platzierung", FeatureKind::Curve(d)) => {
                    ui.label("Punkte");
                    egui::Frame::NONE.stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(4.0).show(ui, |ui| {
                        ui.set_min_height(70.0);
                        ui.set_width(310.0);
                        if d.points.is_empty() {
                            ui.label(RichText::new("Bezugspunkte der Reihe nach wählen").color(LABEL));
                        }
                        let mut remove = None;
                        for (i, id) in d.points.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(format!("{}   {}", i + 1, self.data.feature(*id).map(|f| f.name.clone()).unwrap_or_default()));
                                if ui.small_button("✕").clicked() {
                                    remove = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove {
                            d.points.remove(i);
                        }
                    });
                    if ui.button(if pick == Some(PickTarget::Points) { "Auswahl beendet" } else { "Punkte hinzufügen..." }).clicked() {
                        act = Act::Pick(PickTarget::Points);
                    }
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut d.spline, true, "Spline");
                        ui.selectable_value(&mut d.spline, false, "Gerade Segmente");
                    });
                }
                ("Anzeige", _) => {
                    ui.label(RichText::new("Keine Anzeigeoptionen für diesen Bezug.").color(LABEL));
                }
                _ => {}
            }
            if let Some(e) = &err {
                ui.label(RichText::new(format!("⚠ {}", e)).color(Color32::from_rgb(190, 40, 30)));
            }
            let is_sketch = matches!(f.kind, FeatureKind::Sketch(_));
            let (go, no) = super::dlgkit::ok_cancel(ui, if is_sketch { "Skizze" } else { "OK" }, err.is_none() || is_sketch);
            if go {
                act = if is_sketch { Act::Sketch(Slot::Main) } else { Act::Ok };
            } else if no {
                act = Act::Cancel;
            }
        });
        if f != ed.feature {
            let nf = f;
            self.update_editor(|x| *x = nf);
        }
        if !x_open {
            act = Act::Cancel;
        }
        self.run_act(act);
    }
}

/// Small annotated diagram of the hole profile (Creo's Shape panel).
fn hole_shape_diagram(ui: &mut egui::Ui, d: &mut HoleDef, vars: &Vars) {
    let (rect, _) = ui.allocate_exact_size(vec2(300.0, 170.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, Color32::from_rgb(250, 251, 252));
    let r = d.diameter.value(vars, 10.0) / 2.0;
    let depth = if d.through_all { r * 5.0 } else { d.depth.value(vars, 20.0) };
    let prof = crate::model::regen::hole_profile(d, vars, depth).unwrap_or_default();
    if prof.is_empty() {
        return;
    }
    let maxr = prof.iter().map(|q| q.x).fold(0.0, f64::max).max(1e-6);
    let maxd = prof.iter().map(|q| q.y).fold(0.0, f64::max).max(1e-6);
    let s = ((rect.width() as f64 * 0.32) / maxr).min((rect.height() as f64 - 30.0) / maxd);
    let cx = rect.center().x;
    let top = rect.top() + 16.0;
    let to = |x: f64, y: f64| pos2(cx + (x * s) as f32, top + (y.max(0.0) * s) as f32);
    for sign in [-1.0, 1.0] {
        let pts: Vec<egui::Pos2> = prof.iter().map(|q| to(q.x * sign, q.y)).collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.6_f32, Color32::from_rgb(30, 60, 140))));
    }
    p.extend(egui::Shape::dashed_line(&[pos2(cx, top - 8.0), pos2(cx, rect.bottom() - 4.0)], Stroke::new(1.0_f32, Color32::GRAY), 6.0, 3.0));
    let r = crate::model::regen::hole_drill(d, vars).unwrap_or(r * 2.0) / 2.0;
    if d.ty == HoleType::Standard && d.tapped {
        if let Some(spec) = crate::model::threads::find(d.standard, &d.size) {
            let td = if d.through_all { depth } else { d.thread_depth.value(vars, depth).min(depth) };
            for sign in [-1.0, 1.0] {
                p.extend(egui::Shape::dashed_line(
                    &[to(sign * spec.major / 2.0, 0.0), to(sign * spec.major / 2.0, td)],
                    Stroke::new(1.2_f32, Color32::from_rgb(220, 120, 30)),
                    4.0,
                    2.0,
                ));
            }
            p.text(pos2(cx, top - 10.0), Align2::CENTER_CENTER, crate::model::threads::callout(d.standard, spec), FontId::proportional(11.5), Color32::from_rgb(200, 100, 20));
        }
    }
    p.text(to(r, depth * 0.5) + vec2(8.0, 0.0), Align2::LEFT_CENTER, format!("⌀{}", fmt_num(r * 2.0, 2)), FontId::proportional(11.5), STRONG_DIM);
    if !d.through_all {
        p.text(to(-r, depth * 0.5) - vec2(8.0, 0.0), Align2::RIGHT_CENTER, fmt_num(depth, 2), FontId::proportional(11.5), STRONG_DIM);
    } else {
        p.text(pos2(cx, rect.bottom() - 10.0), Align2::CENTER_CENTER, "Durch alle", FontId::proportional(11.0), STRONG_DIM);
    }
}

/// Description shown at the right end of a dashboard (Creo 10).
fn feature_help(k: &FeatureKind) -> Option<&'static str> {
    match k {
        FeatureKind::Round(_) => Some("Kanten ersetzen, indem eine gerundete Fläche zwischen den ursprünglichen Flächen erzeugt wird, die an jede Kante angrenzen."),
        FeatureKind::Chamfer(_) => Some("Kanten ersetzen, indem eine abgeschrägte Fläche zwischen den ursprünglichen Flächen, die an jede Kante angrenzen, erzeugt wird."),
        FeatureKind::Hole(_) => Some("Eine einfache, eine skizzierte oder eine Normbohrung durch Wegnehmen von Material erzeugen."),
        FeatureKind::Extrude(_) => Some("3D-Geometrie durch Verschieben eines Schnitts senkrecht zur Skizzierebene als Volumenkörper oder Fläche erzeugen."),
        _ => None,
    }
}

/// Longer explanation behind "Mehr lesen...".
fn feature_help_more(k: &FeatureKind) -> Option<&'static str> {
    match k {
        FeatureKind::Round(_) => Some(
            "Sätze fassen Kanten mit gleichem Querschnitt zusammen. Bemaßungsschema: Kreisförmig, Konisch (konischer Parameter 0.05 bis 0.95), C2 Kontinuierlich oder D1 x D2. \
             Vollrundung ersetzt die Fläche zwischen zwei Kanten. Durch Kurve bestimmt den Radius über eine Steuerkurve. Sehne bemaßt den Abstand der Tangentialpunkte. \
             Unter Übergänge lässt sich eine Ecke aus drei gleichen Rundungen als Kugelecke ausbilden; unter Stücke werden einzelne Kanten eines Satzes ausgeschlossen.",
        ),
        FeatureKind::Chamfer(_) => Some(
            "Bemaßungsschemata: D x D, D1 x D2, Winkel x D, 45 x D (nur zwischen senkrechten Flächen), O x O und O1 x O2 (Versatz der Flächen). \
             Unter Übergänge kann die Spitze, an der drei Fasen zusammenlaufen, als Eckfase abgeschnitten werden; unter Stücke werden einzelne Kanten eines Satzes ausgeschlossen.",
        ),
        FeatureKind::Hole(_) => Some(
            "Einfache Bohrungen haben ein flaches Profil, ein Standardbohrprofil mit Bohrspitze und optionaler Senkung oder ein skizziertes Profil um eine Mittellinie. \
             Tiefe: Variabel, Symmetrisch, Bis zur nächsten, Durch alle, Bis zur ausgewählten Fläche. Platzierung: Linear, Radial, Durchmesser, Koaxial oder Auf Punkt. \
             Geometrielos zeigt die Bohrung nur als Achse und Kontur, ohne Material zu entfernen.",
        ),
        _ => None,
    }
}

const STRONG_DIM: Color32 = Color32::from_rgb(24, 46, 150);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimension_boxes_calculate_when_committed() {
        for combo in [false, true] {
            for commit_key in [egui::Key::Enter, egui::Key::Tab] {
                let ctx = egui::Context::default();
                let mut dimension = Dim::v(10.0);
                let mut field_rect = Rect::NOTHING;
                let mut frame = |events| {
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))), events, ..Default::default() };
                    let _ = ctx.run(input, |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            field_rect = ui
                                .scope(|ui| {
                                    if combo {
                                        dim_combo(ui, &mut dimension, &Vars::new(), 120.0, "test_depth");
                                    } else {
                                        dim_field(ui, &mut dimension, &Vars::new(), 120.0);
                                    }
                                })
                                .response
                                .rect;
                            let _ = ui.button("Next field");
                        });
                    });
                    (field_rect, dimension.0.clone())
                };
                let (rect, _) = frame(vec![]);
                let pos = rect.left_center() + vec2(10.0, 0.0);
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
                ]);
                frame(vec![
                    egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND },
                    egui::Event::Text("10-7".into()),
                ]);
                let (_, text) = frame(vec![egui::Event::Key { key: commit_key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
                assert_eq!(text, "3", "combo={combo}, key={commit_key:?}");
            }
        }
    }
}

/// Dotted paths of the fields of a definition that hold a dimension (text that evaluates to a
/// number) or a number, for the dimension pattern; sketches and references are left out.
fn numeric_fields(kind: &FeatureKind, vars: &Vars) -> Vec<String> {
    fn walk(v: &serde_json::Value, path: String, vars: &Vars, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(o) => {
                for (k, x) in o {
                    if matches!(k.as_str(), "sketch" | "plane" | "face" | "faces" | "edges" | "point" | "normal" | "owner" | "key" | "features") {
                        continue;
                    }
                    walk(x, if path.is_empty() { k.clone() } else { format!("{path}.{k}") }, vars, out);
                }
            }
            serde_json::Value::Array(a) => {
                for (i, x) in a.iter().enumerate().take(8) {
                    walk(x, format!("{path}.{i}"), vars, out);
                }
            }
            serde_json::Value::String(s) if crate::model::expr::eval(s, vars).is_ok() => out.push(path),
            serde_json::Value::Number(_) => out.push(path),
            _ => {}
        }
    }
    let mut out = vec![];
    if let Ok(serde_json::Value::Object(o)) = serde_json::to_value(kind) {
        if let Some(inner) = o.values().next() {
            walk(inner, String::new(), vars, &mut out);
        }
    }
    out.truncate(60);
    out
}
