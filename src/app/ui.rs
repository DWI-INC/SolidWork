//! Main window layout: panels, keyboard shortcuts, the status bar, the in-graphics toolbar
//! and the selection mini toolbar.

use super::camera::StdView;
use super::icons::{self, Icon};
use super::render::Style;
use super::ribbon::{icon_button, menu_row, menu_spacing, style_icon, theme::*};
use super::sketcher::Outcome;
use super::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Stroke};

impl App {
    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Neu works in every tool, the other keys belong to the tool shown
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::N)) {
            self.confirm_new();
        }
        if self.tab == Tab::Pcb {
            return self.pcb_shortcuts(ctx);
        }
        if self.tab == Tab::Draft2d {
            return self.d2_shortcuts(ctx);
        }
        let typing = ctx.wants_keyboard_input();
        let (cmd, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        let pressed = |k: egui::Key| ctx.input(|i| i.key_pressed(k));
        if cmd && pressed(egui::Key::Z) && !typing {
            if let Some(s) = &mut self.sketch {
                if shift {
                    s.redo()
                } else {
                    s.undo()
                }
            } else if shift {
                self.do_redo()
            } else {
                self.do_undo()
            }
        }
        if cmd && pressed(egui::Key::S) {
            self.save(shift);
        }
        if cmd && shift && pressed(egui::Key::E) {
            self.export_dialog(None);
        }
        if cmd && pressed(egui::Key::O) {
            self.open();
        }
        // ⌘, opens the settings like every Mac app
        if cmd && pressed(egui::Key::Comma) {
            self.open_settings(None);
        }
        // Anzeigestil: Strg+1 … Strg+6
        if cmd && !typing {
            for (k, st) in [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6].into_iter().zip(Style::ALL) {
                if pressed(k) {
                    self.style = st;
                }
            }
        }
        if typing || self.sketch.is_some() {
            return;
        }
        // the question about the whole edge loop takes Enter (Ja) and Esc (Nein) itself
        if self.loop_offer.is_some() {
            return;
        }
        // keys go to the file dialogs while one is open
        if self.creo.open.is_some() || self.creo.export.is_some() || self.creo.name_dialog.is_some() || self.creo.browser.is_some() || self.creo.suppress.is_some() {
            return;
        }
        if self.placing() {
            if pressed(egui::Key::Escape) {
                let side = self.place_editor().and_then(|e| e.side);
                if self.dash_panel.is_some() {
                    self.dash_panel = None;
                } else if side.is_some() {
                    if let Some(e) = self.asm.as_mut().and_then(|a| a.place.as_mut()) {
                        e.side = None;
                    }
                } else {
                    self.place_cancel();
                }
            }
            if pressed(egui::Key::Enter) {
                self.place_finish();
            }
            if cmd && pressed(egui::Key::G) {
                self.place_update();
            }
            return;
        }
        if self.in_asm() && !cmd && (pressed(egui::Key::Delete) || pressed(egui::Key::Backspace)) && !self.tree_selection.is_empty() {
            let ids = self.tree_selection.clone();
            self.asm_delete(&ids);
            return;
        }
        if pressed(egui::Key::Escape) {
            if self.file_menu {
                self.file_menu = false;
            } else if self.edit_dims.is_some() {
                self.edit_dims = None;
                self.selection.clear();
            } else if let Some(ed) = &self.editor {
                if ed.pick.is_some() {
                    self.set_pick_target(None);
                } else if self.dash_panel.is_some() {
                    self.dash_panel = None;
                } else {
                    self.ask_cancel_feature();
                }
            } else {
                self.selection.clear();
                self.tree_selection.clear();
                self.measure = false;
                self.mini = None;
            }
        }
        if pressed(egui::Key::Enter) && self.editor.is_some() {
            self.finish_feature();
        }
        // Creo: Strg+E Definition editieren, R Rundung on the selected edges
        if cmd && !shift && pressed(egui::Key::E) && self.editor.is_none() {
            if let Some(o) = self.tree_selection.first().copied() {
                self.mini = None;
                self.edit_feature(o);
            }
        }
        // Creo's keys of the Modell tab: R Rundung, X Profil, S Skizze
        if !cmd && self.editor.is_none() && !self.in_asm() && !self.drawing_active() && !self.creo.home {
            let kind = if pressed(egui::Key::R) {
                Some(FeatureKind::new_round())
            } else if pressed(egui::Key::X) {
                Some(FeatureKind::new_extrude())
            } else if pressed(egui::Key::S) {
                Some(FeatureKind::new_sketch())
            } else {
                None
            };
            if let Some(k) = kind {
                // a round needs solid geometry to attach to
                if !matches!(k, FeatureKind::Round(_)) || !self.result.topo.polys.is_empty() {
                    self.mini = None;
                    self.start_feature(k);
                }
            }
        }
        if !cmd && (pressed(egui::Key::Delete) || pressed(egui::Key::Backspace)) && self.editor.is_none() && !self.tree_selection.is_empty() {
            let ids = self.tree_selection.clone();
            self.ask_delete_features(&ids);
        }
        if cmd && pressed(egui::Key::G) {
            self.regenerate(true);
        }
        if cmd && pressed(egui::Key::D) {
            self.camera.rot = StdView::Standard.rotation();
            self.fit_pending = true;
        }
        if cmd && pressed(egui::Key::F) {
            self.fit_pending = true;
        }
    }

    pub fn status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status").exact_height(44.0).frame(egui::Frame::NONE.fill(STATUS_BG).inner_margin(egui::Margin::symmetric(4, 2))).show(ctx, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment([r.left_top() - vec2(4.0, 2.0), r.right_top() + vec2(4.0, -2.0)], Stroke::new(1.0_f32, BORDER));
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if icon_button(ui, Icon::TreeTab, "Navigator ein-/ausblenden", true, self.show_nav, 18.0).clicked() {
                    self.show_nav = !self.show_nav;
                }
                if icon_button(ui, Icon::Globe, "Ordner-Browser", true, self.nav_tab == NavTab::Browser && self.show_nav, 18.0).clicked() {
                    self.nav_tab = NavTab::Browser;
                    self.show_nav = true;
                }
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                if icon_button(ui, Icon::FullScreen, "Vollbild", true, full, 18.0).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                }
                let (sep, _) = ui.allocate_exact_size(vec2(9.0, 36.0), egui::Sense::hover());
                ui.painter().line_segment([sep.center_top(), sep.center_bottom()], Stroke::new(1.0_f32, SEP));
                // Creo's message area: the last two messages, newest at the bottom with a bullet
                let msgs: Vec<&Message> = self.messages.iter().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect();
                let w = (ui.available_width() - 330.0 - self.collab_status_width()).max(160.0);
                // a new message lights up for a moment, so it is noticed without looking for it
                let key = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (self.messages.len(), self.messages.last().map(|m| m.text.as_str())).hash(&mut h);
                    h.finish()
                };
                let shown = super::anim::since_change(ui.ctx(), egui::Id::new("status_msg"), key, 0.7);
                let resp = ui
                    .allocate_ui(vec2(w, 40.0), |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            if msgs.len() < 2 {
                                ui.add_space(19.0);
                            }
                            for (i, m) in msgs.iter().enumerate() {
                                let newest = i + 1 == msgs.len();
                                let (icon, c) = match m.kind {
                                    MsgKind::Info => ("•", Color32::from_rgb(40, 110, 200)),
                                    MsgKind::Success => ("•", Color32::from_rgb(40, 110, 200)),
                                    MsgKind::Warning => ("⚠", Color32::from_rgb(200, 130, 0)),
                                    MsgKind::Error => ("⚠", Color32::from_rgb(200, 36, 28)),
                                    MsgKind::Prompt => ("➤", Color32::from_rgb(40, 110, 200)),
                                };
                                let glow = ui.painter().add(egui::Shape::Noop);
                                let row = ui.horizontal(|ui| {
                                    if newest {
                                        ui.multiply_opacity((shown * 5.0).min(1.0));
                                    }
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(RichText::new(if newest { icon } else { " " }).color(c).size(12.5));
                                    let tc = match m.kind {
                                        MsgKind::Error => Color32::from_rgb(190, 30, 24),
                                        MsgKind::Warning => Color32::from_rgb(150, 90, 0),
                                        _ => Color32::from_rgb(75, 75, 75),
                                    };
                                    ui.add(egui::Label::new(RichText::new(&m.text).color(tc).size(12.5)).truncate());
                                });
                                if newest && shown < 1.0 {
                                    ui.painter().set(glow, egui::Shape::rect_filled(row.response.rect.expand2(vec2(3.0, 0.0)), 3.0, c.gamma_multiply(0.22 * (1.0 - shown))));
                                }
                            }
                        })
                        .response
                    })
                    .inner
                    .interact(egui::Sense::click());
                if resp.on_hover_text("Klicken für das Meldungsprotokoll").clicked() {
                    self.windows.messages = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let label = self.filter_label();
                    egui::Frame::NONE.fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, BORDER)).show(ui, |ui| {
                        let cb = dlgkit::list("filter").width(150.0).height(300.0).selected_text(RichText::new(label).size(13.0));
                        super::ribbon::demo_popup(ui, ui.make_persistent_id(egui::Id::new("filter")).with("popup"), "filter");
                        if let Some(s) = &mut self.sketch {
                            cb.show_ui(ui, |ui| {
                                menu_spacing(ui);
                                for f in super::sketcher::SkFilter::ALL {
                                    if menu_row(ui, Some(f.icon()), f.name(), "", true, s.filter == f).clicked() {
                                        s.filter = f;
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Auswahlfilter");
                        } else {
                            cb.show_ui(ui, |ui| {
                                menu_spacing(ui);
                                for f in Filter::ALL {
                                    if menu_row(ui, Some(f.icon()), f.name(), "", true, self.filter == f).clicked() {
                                        self.filter = f;
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Auswahlfilter");
                        }
                    });
                    let (sep, _) = ui.allocate_exact_size(vec2(5.0, 32.0), egui::Sense::hover());
                    ui.painter().line_segment([sep.center_top(), sep.center_bottom()], Stroke::new(1.0_f32, SEP));
                    if icon_button(ui, Icon::Search, if self.creo.home { "Modelle auf diesem Mac suchen" } else { "Suchen" }, true, self.creo.search.is_some(), 18.0).clicked() {
                        if self.creo.home {
                            self.home_search();
                        } else {
                            self.creo.search = Some(String::new());
                        }
                    }
                    self.collab_status(ui);
                    if self.creo.home {
                        return;
                    }
                    let failed = !self.result.errors.is_empty() || !self.result.param_errors.is_empty();
                    let r = icon_button(
                        ui,
                        if failed { Icon::RegenFail } else { Icon::RegenOk },
                        if failed { "Regenerierungsfehler — siehe Modellbaum" } else { "Modell erfolgreich regeneriert" },
                        true,
                        false,
                        16.0,
                    );
                    if r.clicked() {
                        self.regenerate(true);
                    }
                    if let Some(ed) = self.place_editor().filter(|e| e.guide.is_none()) {
                        let st = ed.status.clone();
                        ui.label(RichText::new(format!("Status: {}", st.text())).size(12.0).color(match st {
                            crate::model::assembly::PlaceStatus::Full | crate::model::assembly::PlaceStatus::Assumed => Color32::from_rgb(20, 130, 50),
                            crate::model::assembly::PlaceStatus::Invalid(_) => Color32::from_rgb(200, 36, 28),
                            _ => Color32::from_rgb(190, 120, 0),
                        }));
                    }
                    if let Some(s) = &self.sketch {
                        let weak = s.sketch.constraints.iter().filter(|c| c.weak).count();
                        ui.label(RichText::new(if s.dof == 0 { "Vollständig definiert".to_string() } else { format!("{} schwache Bem.", weak) }).size(12.0).color(LABEL));
                    }
                    let n = if self.sketch.is_some() {
                        self.sketch.as_ref().map(|s| s.selection.len()).unwrap_or(0)
                    } else {
                        self.selection.len() + self.tree_selection.len().min(if self.selection.is_empty() { usize::MAX } else { 0 })
                    };
                    if n > 0 {
                        ui.label(RichText::new(format!("{} ausgewählt", n)).size(12.0).color(LABEL));
                    }
                });
            });
        });
    }

    /// Anzeigestil drop-down, shared by the graphics toolbar and the Ansicht ribbon.
    pub(super) fn style_menu(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        for s in Style::ALL {
            if menu_row(ui, Some(style_icon(s)), s.name(), &navinput::hint(ui.ctx(), s.act()), true, self.style == s).clicked() {
                self.style = s;
            }
        }
    }

    /// Gespeicherte Orientierungen drop-down, shared by the graphics toolbar and the Ansicht ribbon.
    /// Returns true when Senkrechte Ansicht was chosen.
    pub(super) fn views_menu(&mut self, ui: &mut egui::Ui) -> bool {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            // Creo: the two fixed orientations first, then all named views alphabetically
            let mut named: Vec<(String, glam::DQuat, Icon)> = StdView::ALL[2..].iter().map(|v| (v.name().to_string(), v.rotation(), v.icon())).collect();
            named.extend(self.data.views.iter().map(|v| (v.name.clone(), v.rot, Icon::SavedViews)));
            named.sort_by(|a, b| a.0.cmp(&b.0));
            let list: Vec<(String, glam::DQuat, Icon)> = StdView::ALL[..2].iter().map(|v| (v.name().to_string(), v.rotation(), v.icon())).chain(named).collect();
            for (n, q, ic) in list {
                if menu_row(ui, Some(ic), &n, "", true, false).clicked() {
                    self.push_view();
                    self.camera.rot = q;
                    self.fit_pending = true;
                }
            }
        });
        ui.separator();
        if menu_row(ui, Some(Icon::Reorient), "Neu orientieren...", "", true, false).clicked() {
            self.reorient = Some(Reorient { base: self.camera.rot, h: 0.0, v: 0.0, z: 0.0, name: String::new() });
        }
        menu_row(ui, Some(Icon::NormalView), "Senkrechte Ansicht", "", true, false).clicked()
    }

    /// Senkrechte Ansicht: look straight at the sketch plane, or at the selected plane / planar face.
    pub(super) fn normal_view(&mut self) {
        if self.sketch.is_some() {
            self.sketch_view();
            return;
        }
        let sel = self.selection.clone();
        let Some(fr) = self.plane_ref(&sel).and_then(|p| self.displayed().frame_for(&p)) else {
            self.say("Eine Ebene oder ebene Fläche wählen, dann Senkrechte Ansicht.", MsgKind::Prompt);
            return;
        };
        self.push_view();
        self.camera.rot = glam::DQuat::from_mat3(&glam::DMat3::from_cols(fr.x, fr.y, fr.z()));
        self.fit_pending = true;
    }

    /// Neu orientieren...: dynamic rotation about the screen axes and saving the view by name.
    pub(super) fn reorient_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut ro) = self.reorient.clone() else { return };
        let (mut ok, mut cancel, mut save, mut open) = (false, false, false, true);
        open &= dlgkit::Dlg::new("reorient", "Ansicht").at(pos2(420.0, 200.0)).width(330.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Typ");
                ui.add_enabled_ui(false, |ui| {
                    dlgkit::list("ro_type").width(200.0).selected_text("Dynamische Orientierung").show_ui(ui, |_| {});
                });
            });
            ui.label(RichText::new("Drehen").strong());
            egui::Grid::new("ro_grid").num_columns(2).show(ui, |ui| {
                for (l, v) in [("H", &mut ro.h), ("V", &mut ro.v), ("Z", &mut ro.z)] {
                    ui.label(l);
                    ui.add(egui::Slider::new(v, -180.0..=180.0).suffix("°"));
                    ui.end_row();
                }
            });
            ui.separator();
            ui.label(RichText::new("Gespeicherte Orientierungen").strong());
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(dlgkit::edit(&mut ro.name).desired_width(170.0));
                if ui.add_enabled(!ro.name.trim().is_empty(), egui::Button::new("Speichern")).clicked() {
                    save = true;
                }
            });
            let (o, c) = dlgkit::ok_cancel(ui, "OK", true);
            ok |= o;
            cancel |= c;
        });
        let q = ro.base * glam::DQuat::from_rotation_y(ro.h.to_radians()) * glam::DQuat::from_rotation_x(-ro.v.to_radians()) * glam::DQuat::from_rotation_z(ro.z.to_radians());
        self.camera.rot = q;
        if save {
            let n = ro.name.trim().to_uppercase();
            self.commit("", |d| {
                d.views.retain(|v| v.name != n);
                d.views.push(crate::model::features::SavedView { name: n.clone(), rot: q });
            });
            self.say(format!("Orientierung {} gespeichert.", n), MsgKind::Success);
        }
        if cancel || !open {
            self.camera.rot = ro.base;
            self.reorient = None;
        } else if ok {
            self.reorient = None;
        } else {
            self.reorient = Some(ro);
        }
    }

    /// Startseite: Creo's window before any model is opened.
    fn home_frame(&mut self, ctx: &egui::Context) {
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
            self.open_file(p);
            return;
        }
        let (cmd, _) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::N)) {
            self.confirm_new();
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::O)) {
            self.open();
        }
        self.set_title(ctx, "SolidWork".into());
        self.title_bar(ctx);
        self.tab_strip(ctx);
        if !self.creo.ribbon_min_hidden() {
            egui::TopBottomPanel::top("ribbon").frame(egui::Frame::NONE.fill(RIB_TOP).inner_margin(egui::Margin::symmetric(4, 3))).show(ctx, |ui| {
                self.ribbon_body(ui);
                let r = ui.max_rect();
                ui.painter().line_segment([pos2(r.left() - 4.0, r.bottom() + 2.5), pos2(r.right() + 4.0, r.bottom() + 2.5)], Stroke::new(1.0_f32, BORDER));
            });
        }
        self.status_bar(ctx);
        self.collab_panel(ctx);
        if self.show_nav {
            egui::SidePanel::left("home_nav")
                .resizable(true)
                .default_width(220.0)
                .width_range(170.0..=420.0)
                .frame(egui::Frame::NONE.fill(PANEL_BG).inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 4 }))
                .show(ctx, |ui| self.home_navigator(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            graphics_background_bg(ui.painter(), ui.max_rect(), self.creo.bg);
        });
        self.file_menu_ui(ctx);
        self.dialogs(ctx);
        self.home_windows(ctx);
        self.new_dialogs(ctx);
        self.open_dialog_ui(ctx);
        self.creo_file_ui(ctx);
        self.file_browser_ui(ctx);
        self.name_dialog_ui(ctx);
        self.collab_windows(ctx);
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        super::demo::right_click(raw);
        self.input_hook(ctx, raw);
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Tabs and tools change in the middle of a pass (a click on a tab or in a ribbon), when
        // part of the window is already laid out for the old one. Such a pass is never shown:
        // egui runs another one right away, so the new tool appears complete.
        let before = self.screen();
        self.close_question_keys(ctx);
        self.question_keys(ctx);
        self.cam_keys(ctx);
        self.run_acts(ctx);
        dlgkit::begin_frame(ctx);
        self.frame(ctx, frame);
        self.cams_window(ctx);
        self.settings_window(ctx);
        self.question_ui(ctx);
        self.close_question_ui(ctx);
        if self.screen() != before {
            ctx.request_discard("Werkzeug gewechselt");
        }
    }

    fn save(&mut self, _: &mut dyn eframe::Storage) {
        // demo scenes and screenshots never overwrite the user's settings
        if std::env::var_os("FREO_DEMO").is_none() {
            self.save_prefs();
        }
    }

    /// Place and panel sizes are remembered from the first window.
    fn persist_egui_memory(&self) -> bool {
        !self.extra_window
    }
}

impl App {
    /// Name of the document shown, for the title (several windows are told apart by it).
    pub(super) fn shown_name(&self) -> String {
        match self.tab {
            Tab::Pcb => self.pcb.project.name.clone(),
            Tab::Draft2d => crate::draft::title(&self.d2.s),
            _ => self.data.name.clone(),
        }
    }

    /// What fills the window: another value means another ribbon, panel and viewport.
    fn screen(&self) -> (Tab, bool, bool, bool) {
        (self.tab, self.creo.home, self.drawing_active(), self.page_open())
    }

    fn frame(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if std::env::var("FREO_DEMO").as_deref() == Ok("icons") {
            super::demo::icon_sheet(ctx);
            self.demo_tick(ctx);
            return;
        }
        // Printables over the 3D-Druck viewport (placed where last frame's layout put it)
        self.print_web_sync(ctx, frame);
        self.window_shortcuts(ctx);
        self.close_tick(ctx);
        // files opened from Finder (double-click, "Öffnen mit", Dock) or sent by another window
        for p in crate::macos_open::take() {
            self.open_file(p);
        }
        // a part still being read on its worker: polled before the Startseite, drawing and
        // idea screens return, or a part opened from there (taking > 50 ms) never shows up
        self.poll_open(ctx);
        if self.collab.ctx.is_none() {
            self.collab.ctx = Some(ctx.clone());
        }
        if self.collab_tick() {
            ctx.request_repaint();
        }
        self.collab_keys(ctx);
        if let Some(job) = &self.open_job {
            // a large part is still being read and regenerated on its worker
            if job.started.elapsed() > std::time::Duration::from_millis(150) {
                let name = job.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                egui::Area::new(egui::Id::new("open_job")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).interactable(false).show(ctx, |ui| {
                    dlgkit::frame(ctx).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("{} wird geöffnet …", name));
                        });
                    });
                });
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        // also before the Startseite, drawing and idea screens, which return early
        self.leave_tools();
        self.trail_tick(ctx);
        if self.idea.is_some() {
            if let Some(path) = ctx.input(|input| input.raw.dropped_files.first().and_then(|file| file.path.clone())) {
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
                if matches!(ext.as_str(), "png" | "jpeg" | "jpg") {
                    self.idea.as_mut().unwrap().import_picture(ctx, &path);
                } else { self.open_file(path); }
            }
            if self.idea.is_some() { self.idea_frame(ctx); }
            self.page_dialogs(ctx);
            return;
        }
        if self.format.is_some() {
            if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
                self.open_file(p);
            }
            self.format_frame(ctx);
            self.page_dialogs(ctx);
            return;
        }
        if self.creo.home {
            self.home_frame(ctx);
            hand_cursor(ctx);
            self.demo_tick(ctx);
            return;
        }
        if self.drawing_active() {
            if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
                self.open_file(p);
            }
            self.drawing_frame(ctx);
            self.open_dialog_ui(ctx);
            self.creo_file_ui(ctx);
            self.file_browser_ui(ctx);
            self.name_dialog_ui(ctx);
            hand_cursor(ctx);
            self.demo_tick(ctx);
            return;
        }
        self.shortcuts(ctx);
        self.set_title(ctx, format!("{} (Aktiv) - SolidWork", self.shown_name()));
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() && self.assembler_workspace() {
            self.queue_assembler_files(dropped);
        } else if let Some(p) = dropped.into_iter().next() {
            // a part dropped on an assembly is assembled, like dragging from Creo's browser
            if self.in_asm() && crate::filetypes::path_ext(&p) == Some(crate::filetypes::PART) {
                if !self.placing() {
                    self.assemble_path(p);
                }
            } else {
                self.open_file(p);
            }
        }

        self.poll_preview(ctx);
        self.sim_tick(ctx);
        self.print_tick(ctx);
        self.cnc_tick(ctx);
        self.mould_tick(ctx);
        self.pcb_tick();
        self.d2_tick();
        self.title_bar(ctx);
        self.tab_strip(ctx);
        // a tab clicked just now: its tool's state is right for the rest of this pass
        self.leave_tools();
        let mut outcome = Outcome::None;
        // a minimised ribbon still shows feature dashboards (they are the only way to finish them)
        let show_ribbon = !self.creo.ribbon_min_hidden() || self.tab == Tab::Context || self.assembler_workspace();
        if show_ribbon {
            egui::TopBottomPanel::top("ribbon").frame(egui::Frame::NONE.fill(RIB_TOP).inner_margin(egui::Margin::symmetric(4, 3))).show(ctx, |ui| {
                outcome = self.ribbon_body(ui);
                if self.tab == Tab::Context && self.sketch.is_none() && self.editor.is_some() {
                    self.feature_panel_tabs(ui);
                }
                if self.tab == Tab::Context && self.placing() && self.placement_guide().is_none() {
                    self.placement_panel_tabs(ui);
                }
                let r = ui.max_rect();
                ui.painter().line_segment([pos2(r.left() - 4.0, r.bottom() + 2.5), pos2(r.right() + 4.0, r.bottom() + 2.5)], Stroke::new(1.0_f32, BORDER));
            });
        }
        self.status_bar(ctx);
        if self.show_nav {
            egui::SidePanel::left("model_navigator")
                .resizable(true)
                .default_width(380.0)
                .width_range(220.0..=620.0)
                .frame(egui::Frame::NONE.fill(PANEL_BG).inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 4 }))
                .show(ctx, |ui| {
                    if self.assembler_workspace() {
                        self.assembler_panel(ui)
                    } else if self.tab == Tab::Print {
                        self.print_panel(ui)
                    } else if self.tab == Tab::Pcb {
                        self.pcb_panel(ui)
                    } else if self.tab == Tab::Draft2d {
                        self.d2_panel(ui)
                    } else if self.tab == Tab::Cnc {
                        self.cnc_panel(ui)
                    } else if self.tab == Tab::Mould {
                        self.mould_panel(ui)
                    } else {
                        self.navigator(ui)
                    }
                });
        }
        self.collab_panel(ctx);
        let mut central = Rect::NOTHING;
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            central = ui.max_rect();
            self.viewport_ui(ui);
        });
        if let Some(s) = &mut self.sketch {
            for (t, k) in std::mem::take(&mut s.messages) {
                self.messages.push(Message { text: t, kind: k, failed: None });
            }
        }
        // chosen in the right-click menu of the sketch
        if let Some((r, sk)) = self.sketch.as_mut().and_then(|s| s.request.take().map(|r| (r, s.sketch.clone()))) {
            match r {
                super::sketcher::SkRequest::Finish => outcome = Outcome::Done(sk),
                super::sketcher::SkRequest::Cancel => outcome = Outcome::Cancel,
                super::sketcher::SkRequest::View => self.sketch_view(),
            }
        }
        match outcome {
            Outcome::Done(sk) => {
                let slot = self.sketch.as_ref().map(|s| s.slot).unwrap_or(Slot::Main);
                self.finish_sketch(sk, slot);
            }
            Outcome::Cancel => self.ask_cancel_sketch(),
            Outcome::None => {}
        }
        self.combo_bar(ctx, central);
        // the view toolbar has nothing to do over Printables (and would sit on its toolbar)
        if !(self.tab == Tab::Print && self.print.web_open) && self.tab != Tab::Draft2d {
            self.graphics_toolbar(ctx, central);
        }
        self.file_menu_ui(ctx);
        if self.editor.as_ref().is_some_and(|editor| matches!(editor.feature.kind, FeatureKind::Hole(_) | FeatureKind::Round(_) | FeatureKind::Chamfer(_))) {
            self.dash_panel_anchor = central.left_top();
            ctx.data_mut(|data| data.insert_temp(egui::Id::new("feature_dashboard_left"), central.left()));
        }
        self.feature_panel_ui(ctx);
        self.placement_panel_ui(ctx);
        self.datum_dialog(ctx);
        self.sketch_setup_dialog(ctx);
        self.drawing2d_dialog(ctx);
        self.sketch_resetup_dialog(ctx);
        self.dialogs(ctx);
        self.asm_windows(ctx);
        self.project_windows(ctx);
        self.assembler_windows(ctx);
        self.new_dialogs(ctx);
        self.tool_windows(ctx);
        self.sim_windows(ctx);
        self.apps_windows(ctx);
        self.mech_windows(ctx);
        self.weld_windows(ctx);
        self.blech_windows(ctx);
        self.print_windows(ctx);
        self.cnc_windows(ctx);
        self.mould_windows(ctx);
        self.pcb_windows(ctx);
        self.open_dialog_ui(ctx);
        self.export_dialog_ui(ctx);
        self.creo_file_ui(ctx);
        self.file_browser_ui(ctx);
        self.name_dialog_ui(ctx);
        self.mini_toolbar(ctx);
        self.suppress_dialog(ctx);
        self.replace_refs_dialog(ctx);
        self.collab_windows(ctx);
        hand_cursor(ctx);
        self.demo_tick(ctx);
    }
}

/// Widgets that sense clicks but are work areas, not buttons (3D view, sheet, tree rows,
/// title-bar drag zone): they keep the arrow cursor.
pub fn no_hand(ctx: &egui::Context, id: egui::Id) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<egui::Id>>(egui::Id::new("freo_no_hand")).push(id));
}

/// Pointing-hand cursor over everything clickable (buttons, tabs, menus, check boxes …),
/// unless a widget already chose a cursor (text field, resize, drag).
pub fn hand_cursor(ctx: &egui::Context) {
    let skip: Vec<egui::Id> = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<egui::Id>>(egui::Id::new("freo_no_hand"))));
    if ctx.output(|o| o.cursor_icon) != egui::CursorIcon::Default || ctx.dragged_id().is_some() {
        return;
    }
    let hovered = ctx.interaction_snapshot(|i| i.hovered.clone());
    let clickable = hovered.iter().any(|id| !skip.contains(id) && ctx.read_response(*id).map(|r| r.enabled() && r.sense.senses_click()).unwrap_or(false));
    if clickable {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

/// Paint the Creo graphics-area background gradient into `rect`.
pub fn graphics_background(painter: &egui::Painter, rect: Rect) {
    graphics_background_bg(painter, rect, super::creo::Background::Standard);
}

pub fn graphics_background_bg(painter: &egui::Painter, rect: Rect, bg: super::creo::Background) {
    let (top, bot) = bg.colors();
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bot);
    mesh.colored_vertex(rect.left_bottom(), bot);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Datum names are plain text in Creo 10 (no tag box).
pub fn datum_tag(painter: &egui::Painter, pos: egui::Pos2, text: &str, color: Color32) {
    painter.text(pos + vec2(2.0, 1.0), Align2::LEFT_TOP, text, FontId::proportional(13.0), color);
    let _ = icons::Icon::Plane;
}
