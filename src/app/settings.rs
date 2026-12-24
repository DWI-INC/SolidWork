//! Einstellungen: one window for all of SolidWork's preferences, with a page list on the left
//! (Darstellung, Tastenkürzel, Maus, Trackpad, Tastatur, Dateien & Ordner, 3D-Druck, Über). Opened with the gear on
//! the tab strip, ⌘, , Datei ▸ Einstellungen and the Einstellungen group of the Startseite.
//! Changes apply at once and are kept between sessions, like the macOS system settings.

use super::creo::{fieldset, open_path, Background};
use super::dlgkit::{btn, chk, combo, cwin, lbl, pad, radio};
use super::home::{trail_dir, DisplayOpts};
use super::icons::{self, Icon};
use super::print_models;
use super::ribbon::theme::*;
use super::*;
use crate::slicer::config::{BedShape, Printer};
use crate::slicer::printers;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SetPage {
    #[default]
    Display,
    Keys,
    Mouse,
    Pad,
    Keyboard,
    Files,
    Print,
    Cams,
    About,
}

impl SetPage {
    pub const ALL: [SetPage; 9] = [SetPage::Display, SetPage::Keys, SetPage::Mouse, SetPage::Pad, SetPage::Keyboard, SetPage::Files, SetPage::Print, SetPage::Cams, SetPage::About];
    pub fn name(self) -> &'static str {
        match self {
            SetPage::Display => "Darstellung",
            SetPage::Keys => "Tastenkürzel",
            SetPage::Mouse => "Maus",
            SetPage::Pad => "Trackpad",
            SetPage::Keyboard => "Tastatur",
            SetPage::Files => "Dateien & Ordner",
            SetPage::Print => "3D-Druck",
            SetPage::Cams => "Maschinenkameras",
            SetPage::About => "Über SolidWork",
        }
    }
    fn icon(self) -> Icon {
        match self {
            SetPage::Display => Icon::ModelDisplay,
            SetPage::Keys => Icon::Options,
            SetPage::Mouse => Icon::SkSelect,
            SetPage::Pad => Icon::MoPlane,
            SetPage::Keyboard => Icon::TlFeatList,
            SetPage::Files => Icon::Open,
            SetPage::Print => Icon::PrPrinter,
            SetPage::Cams => Icon::MachineCam,
            SetPage::About => Icon::Help,
        }
    }
}

/// The gear drawn on the tab strip (white on the dark strip).
pub fn paint_gear(p: &egui::Painter, c: egui::Pos2, col: Color32) {
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.0;
        let d = vec2(a.cos(), a.sin());
        p.line_segment([c + d * 4.5, c + d * 7.6], Stroke::new(2.6_f32, col));
    }
    p.circle_stroke(c, 5.0, Stroke::new(2.2_f32, col));
}

impl App {
    /// Opens the Einstellungen window (at `page`, or where it was last).
    pub fn open_settings(&mut self, page: Option<SetPage>) {
        let last = self.creo.hm.settings.unwrap_or_default();
        self.creo.hm.settings = Some(page.unwrap_or(last));
        self.file_menu = false;
    }

    pub fn settings_window(&mut self, ctx: &egui::Context) {
        let Some(mut page) = self.creo.hm.settings else { return };
        let mut done = false;
        let alive = cwin(ctx, "settings_dlg", "Einstellungen", pos2(330.0, 90.0), 820.0, |ui| {
            pad(ui, 0.0, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    // page list
                    egui::Frame::NONE.fill(PANEL_BG).inner_margin(egui::Margin::symmetric(6, 8)).show(ui, |ui| {
                        ui.set_width(186.0);
                        ui.set_min_height(562.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for pg in SetPage::ALL {
                                if page_row(ui, pg, pg == page) {
                                    page = pg;
                                }
                            }
                        });
                    });
                    let (sep, _) = ui.allocate_exact_size(vec2(1.0, 578.0), Sense::hover());
                    ui.painter().rect_filled(sep, 0.0, SEP);
                    ui.vertical(|ui| {
                        egui::Frame::NONE.inner_margin(egui::Margin { left: 16, right: 14, top: 12, bottom: 6 }).show(ui, |ui| {
                            ui.set_width(600.0);
                            ui.label(RichText::new(page.name()).size(18.0).strong().color(TEXT));
                            ui.add_space(6.0);
                            // the key list scrolls by itself, below its search field
                            if page == SetPage::Keys {
                                ui.allocate_ui(vec2(580.0, 500.0), |ui| {
                                    ui.set_min_height(500.0);
                                    self.settings_keys(ui);
                                });
                            } else {
                                egui::ScrollArea::vertical().id_salt(("settings_scroll", page.name())).max_height(500.0).auto_shrink([false, false]).show(ui, |ui| {
                                    ui.set_width(580.0);
                                    match page {
                                        SetPage::Display => self.settings_display(ui),
                                        SetPage::Keys => {}
                                        SetPage::Mouse => self.settings_mouse(ui),
                                        SetPage::Pad => self.settings_pad(ui),
                                        SetPage::Keyboard => self.settings_keyboard(ui),
                                        SetPage::Files => self.settings_files(ui),
                                        SetPage::Print => self.settings_print(ui),
                                        SetPage::Cams => self.settings_cams(ui),
                                        SetPage::About => self.settings_about(ui),
                                    }
                                });
                            }
                            ui.add_space(8.0);
                            lbl(ui, "Änderungen werden sofort übernommen.");
                        });
                    });
                });
            });
            done = super::dlgkit::footer(ui, &[], &[("Fertig", true)]).is_some();
        });
        // a page button may have closed it (e.g. the folder picker)
        if self.creo.hm.settings.is_none() {
            return;
        }
        self.creo.hm.settings = (alive && !done).then_some(page);
    }

    fn settings_display(&mut self, ui: &mut egui::Ui) {
        let mut o = self.display_opts();
        let before = o;
        self.settings_theme(ui);
        ui.add_space(4.0);
        fieldset(ui, "Standard-Darstellungsstil", |ui| {
            for (i, s) in Style::ALL.iter().enumerate() {
                if radio(ui, o.style == i, &navinput::tip(ui.ctx(), s.name(), s.act()), true) {
                    o.style = i;
                }
            }
        });
        ui.add_space(4.0);
        fieldset(ui, "Bezugsanzeige", |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    chk(ui, &mut o.planes, "Bezugsebenen", true);
                    chk(ui, &mut o.axes, "Bezugsachsen", true);
                    chk(ui, &mut o.points, "Bezugspunkte", true);
                });
                ui.add_space(30.0);
                ui.vertical(|ui| {
                    chk(ui, &mut o.csys, "Koordinatensysteme", true);
                    chk(ui, &mut o.curves, "Kurven", true);
                    chk(ui, &mut o.tags, "Bezugsbeschriftungen", true);
                });
            });
        });
        ui.add_space(4.0);
        fieldset(ui, "Weitere", |ui| {
            chk(ui, &mut o.spin, "Drehmittelpunkt anzeigen", true);
            chk(ui, &mut o.transparent, "Modell transparent darstellen", true);
            chk(ui, &mut o.suppressed, "Unterdrückte KEs im Modellbaum anzeigen", true);
        });
        if o != before {
            self.apply_display_opts(o);
        }
        ui.add_space(4.0);
        let bg = self.creo.bg;
        let choice = match bg {
            Background::Standard => 0,
            Background::White => 1,
            Background::Dark => 2,
            Background::Custom(..) => 3,
        };
        let (t, b) = bg.colors();
        let (mut top, mut bot) = ([t.r(), t.g(), t.b()], [b.r(), b.g(), b.b()]);
        fieldset(ui, "Hintergrund des Grafikfensters (Systemfarben)", |ui| {
            ui.horizontal(|ui| {
                for (i, n) in ["Standard", "Weiss", "Dunkel", "Benutzerdefiniert"].iter().enumerate() {
                    if radio(ui, choice == i, n, true) && choice != i {
                        self.set_background([Background::Standard, Background::White, Background::Dark, Background::Custom(top, bot)][i]);
                    }
                    ui.add_space(8.0);
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(choice == 3, |ui| {
                    ui.label("Oben:");
                    let a = ui.color_edit_button_srgb(&mut top).changed();
                    ui.add_space(16.0);
                    ui.label("Unten:");
                    let b = ui.color_edit_button_srgb(&mut bot).changed();
                    if a || b {
                        self.creo.bg = Background::Custom(top, bot);
                    }
                });
            });
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
            let (t, b) = self.creo.bg.colors();
            super::dlgkit::gradient(ui.painter(), r, t, b);
            ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
        });
        ui.add_space(8.0);
        if btn(ui, "Standard wiederherstellen", 120.0, 0) {
            self.apply_display_opts(DisplayOpts::default());
            self.set_background(Background::Standard);
            super::themes::show(self.creo.theme_std);
            self.say("Darstellung auf Standard zurückgesetzt.", MsgKind::Success);
        }
    }

    fn settings_files(&mut self, ui: &mut egui::Ui) {
        fieldset(ui, "Arbeitsverzeichnis", |ui| {
            path_row(ui, &self.work_dir.display().to_string());
            ui.horizontal(|ui| {
                if btn(ui, "Ändern …", 90.0, 0) {
                    self.pick_work_dir();
                }
                if btn(ui, "Im Finder zeigen", 90.0, 0) {
                    open_path(&self.work_dir);
                }
            });
            let mut keep = self.creo.keep_work_dir;
            if chk(ui, &mut keep, "Beim nächsten Start wieder verwenden", true) {
                self.creo.keep_work_dir = keep;
            }
        });
        ui.add_space(4.0);
        fieldset(ui, "Traildateien", |ui| {
            let mut rec = !self.creo.hm.trail_off;
            if chk(ui, &mut rec, "Jede Sitzung als Traildatei aufzeichnen (die letzten 20 bleiben)", true) {
                self.creo.hm.trail_off = !rec;
                self.creo.hm.trail_rec = rec && std::env::var_os("FREO_DEMO").is_none();
            }
            let dir = trail_dir();
            path_row(ui, &dir.display().to_string());
            ui.horizontal(|ui| {
                if btn(ui, "Ordner öffnen", 90.0, 0) {
                    let _ = std::fs::create_dir_all(&dir);
                    open_path(&dir);
                }
                if btn(ui, "Traildatei abspielen …", 90.0, 0) {
                    self.creo.hm.settings = None;
                    self.pick_trail();
                }
            });
        });
        ui.add_space(4.0);
        fieldset(ui, "Zuletzt geöffnete Dateien", |ui| {
            let n = self.recent.len();
            lbl(ui, &match n {
                0 => "Die Liste ist leer.".to_string(),
                1 => "1 Datei in der Liste (Datei ▸ Zuletzt geöffnete Dateien).".to_string(),
                n => format!("{} Dateien in der Liste (Datei ▸ Zuletzt geöffnete Dateien).", n),
            });
            ui.add_enabled_ui(n > 0, |ui| {
                if btn(ui, "Liste leeren", 90.0, if n > 0 { 0 } else { 2 }) && n > 0 {
                    self.recent.clear();
                    self.say("Liste der zuletzt geöffneten Dateien geleert.", MsgKind::Success);
                }
            });
        });
    }

    fn settings_print(&mut self, ui: &mut egui::Ui) {
        fieldset(ui, "Drucker", |ui| {
            let all: Vec<Printer> = self.print.user_printers.iter().cloned().chain(printers::all_printers()).collect();
            let names: Vec<String> = all.iter().map(|p| p.name()).collect();
            let cur_name = self.print.settings.printer.name();
            let mut list: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            let extra = format!("{} (geändert)", cur_name);
            let found = names.iter().position(|n| *n == cur_name);
            if found.is_none() {
                list.insert(0, &extra);
            }
            let mut shown = found.unwrap_or(0);
            let before = shown;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Standarddrucker").color(LABEL));
                ui.add_space(8.0);
                if combo(ui, "set_printer", 320.0, &mut shown, &list, true, Some(Icon::PrPrinter)) && shown != before {
                    let k = if found.is_none() { shown.wrapping_sub(1) } else { shown };
                    if let Some(p) = all.get(k) {
                        self.print_set_printer(p.clone());
                    }
                }
            });
            let p = &self.print.settings.printer;
            lbl(ui, &format!("{:.0} × {:.0} × {:.0} mm · Düse {:.2} mm · {}", p.bed_x, p.bed_y, p.height, p.nozzle, p.flavor.name()));
        });
        ui.add_space(4.0);
        fieldset(ui, "Druckplatte", |ui| {
            let plates = print_models::plates();
            let p = &mut self.print.settings.printer;
            if plates.is_empty() || !matches!(p.shape, BedShape::Rect) {
                lbl(ui, "Für diesen Drucker gibt es keine Plattenmodelle.");
                return;
            }
            let mut names: Vec<&str> = vec!["Einfache Oberfläche"];
            names.extend(plates.iter().map(|a| a.name.as_str()));
            let mut cur = plates.iter().position(|a| a.id == p.plate_model).map(|k| k + 1).unwrap_or(0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Plattenmodell").color(LABEL));
                ui.add_space(8.0);
                if combo(ui, "set_plate_model", 320.0, &mut cur, &names, true, None) {
                    match cur.checked_sub(1).and_then(|k| plates.get(k)) {
                        Some(a) => {
                            p.plate_model = a.id.clone();
                            p.plate = a.kind;
                        }
                        None => p.plate_model.clear(),
                    }
                }
            });
            lbl(ui, &format!("Oberfläche: {}", p.plate.name()));
        });
        ui.add_space(4.0);
        fieldset(ui, "Ansicht im Slicer", |ui| {
            let has_model = print_models::printer_model(&self.print.settings.printer.vendor, &self.print.settings.printer.model).is_some();
            let mut on = self.print.in_printer;
            if chk(ui, &mut on, "Teil im 3D-Modell des Druckers zeigen", true) {
                self.print.in_printer = on;
                self.fit_pending = self.tab == Tab::Print;
            }
            if !has_model {
                lbl(ui, "Für den gewählten Drucker gibt es noch kein 3D-Modell – das Teil steht dann auf der Druckplatte.");
            }
        });
        ui.add_space(8.0);
        if btn(ui, "Slicer öffnen", 90.0, 0) {
            self.creo.hm.settings = None;
            self.print_open();
        }
    }

    fn settings_about(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            icons::paint(ui.painter(), r.shrink(8.0), Icon::Options, true);
            ui.vertical(|ui| {
                ui.label(RichText::new("SolidWork").size(22.0).strong().color(TEXT));
                ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(LABEL));
            });
        });
        ui.add_space(6.0);
        ui.add(egui::Label::new("Ein parametrischer, KE-basierter 3D-CAD-Modellierer im Stil von Creo für macOS, geschrieben in Rust.").wrap());
        ui.add(egui::Label::new("Geometriekern: BSP-Baum-CSG-B-Rep mit Topologiereparatur, Skizzierer mit Bedingungslöser, historienbasierte Regenerierung.").wrap());
        ui.add_space(8.0);
        fieldset(ui, "Bibliotheken", |ui| {
            match print_models::assets_root() {
                Some(root) => {
                    let printers = print_models::printer_count();
                    lbl(ui, &format!("{} Druckermodelle · {} Druckplatten", printers, print_models::plates().len()));
                    path_row(ui, &root.display().to_string());
                    if btn(ui, "Ordner öffnen", 90.0, 0) {
                        open_path(&root);
                    }
                }
                None => {
                    lbl(ui, "Der Ordner mit den Drucker- und Plattenmodellen wurde nicht gefunden.");
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if btn(ui, "Meldungsprotokoll", 90.0, 0) {
                self.windows.messages = true;
            }
        });
    }
}

/// One entry of the page list.
fn page_row(ui: &mut egui::Ui, pg: SetPage, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let p = ui.painter();
    if on {
        p.rect_filled(r, 3.0, SEL_BG);
        p.rect_stroke(r, 3.0, Stroke::new(1.0_f32, SEL_BORDER), egui::StrokeKind::Inside);
    } else {
        super::anim::hover_fill(p, r, 3.0, &resp, true, HOVER_BG);
    }
    icons::paint(p, Rect::from_center_size(pos2(r.left() + 18.0, r.center().y), vec2(18.0, 18.0)), pg.icon(), true);
    p.text(pos2(r.left() + 36.0, r.center().y), Align2::LEFT_CENTER, pg.name(), FontId::proportional(14.0), TEXT);
    resp.clicked()
}

/// A folder path in a grey box.
fn path_row(ui: &mut egui::Ui, path: &str) {
    egui::Frame::NONE.fill(Color32::from_rgb(242, 244, 245)).stroke(Stroke::new(1.0_f32, SEP)).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(path).monospace().size(12.0).color(LABEL)).truncate()).on_hover_text(path);
    });
    ui.add_space(4.0);
}
