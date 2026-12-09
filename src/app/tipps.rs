//! The "Tipps" card of the manufacturing workspaces (Slicer, CNC, Leiterplatte): what you are
//! doing right now, what comes next, and what could go wrong with the current settings.
//!
//! Each workspace builds its `Tips` from its live state every frame (`print_tips`, `cnc_tips`,
//! `pcb_tips`); `card` shows them at the bottom left of the viewport. The card folds down to a
//! small pill that still counts errors and warnings.

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind};

/// How serious an entry is; the card lists the most serious first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum TipKind {
    /// will fail or damage something: fix before going on
    Error,
    /// may go wrong: check it
    Warn,
    /// advice for a better result
    Tip,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    pub kind: TipKind,
    pub title: String,
    pub text: String,
    /// a button that fixes it: (label, key the workspace acts on)
    pub action: Option<(String, &'static str)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tips {
    /// what the user is doing now ("Jetzt")
    pub step: String,
    /// what to do after it ("Als Nächstes")
    pub next: Option<String>,
    pub items: Vec<Tip>,
}

impl Tips {
    pub fn new(step: impl Into<String>) -> Tips {
        Tips { step: step.into(), next: None, items: vec![] }
    }
    pub fn then(mut self, next: impl Into<String>) -> Tips {
        self.next = Some(next.into());
        self
    }
    fn push(&mut self, kind: TipKind, title: impl Into<String>, text: impl Into<String>) {
        let (title, text) = (title.into(), text.into());
        // the same message from two checks is shown once
        if !self.items.iter().any(|t| t.title == title) {
            self.items.push(Tip { kind, title, text, action: None });
        }
    }
    pub fn error(&mut self, title: impl Into<String>, text: impl Into<String>) {
        self.push(TipKind::Error, title, text);
    }
    pub fn warn(&mut self, title: impl Into<String>, text: impl Into<String>) {
        self.push(TipKind::Warn, title, text);
    }
    pub fn tip(&mut self, title: impl Into<String>, text: impl Into<String>) {
        self.push(TipKind::Tip, title, text);
    }
    /// Gives the entry added last a button; `card` returns `key` when it is clicked.
    pub fn act(&mut self, label: impl Into<String>, key: &'static str) {
        if let Some(t) = self.items.last_mut() {
            t.action = Some((label.into(), key));
        }
    }
    /// The action key of the entry whose title contains `title_part`.
    pub fn action(&self, title_part: &str) -> Option<&'static str> {
        self.items.iter().find(|t| t.title.contains(title_part)).and_then(|t| t.action.as_ref().map(|a| a.1))
    }
    pub fn count(&self, kind: TipKind) -> usize {
        self.items.iter().filter(|t| t.kind == kind).count()
    }
    pub fn has(&self, title_part: &str) -> bool {
        self.items.iter().any(|t| t.title.contains(title_part))
    }
    /// Errors first, then warnings, then tips; the order within a kind is kept.
    pub fn sorted(&self) -> Vec<&Tip> {
        let mut v: Vec<&Tip> = self.items.iter().collect();
        v.sort_by_key(|t| t.kind);
        v
    }
}

const BG: Color32 = Color32::from_rgba_premultiplied(246, 247, 248, 242);
const BORDER: Color32 = Color32::from_rgb(196, 200, 206);
const TEXT: Color32 = Color32::from_rgb(36, 40, 46);
const DIM: Color32 = Color32::from_rgb(96, 102, 110);
pub const RED: Color32 = Color32::from_rgb(196, 40, 30);
pub const ORANGE: Color32 = Color32::from_rgb(214, 120, 0);
pub const BLUE: Color32 = Color32::from_rgb(30, 110, 200);
const GREEN: Color32 = Color32::from_rgb(40, 150, 70);

fn color(k: TipKind) -> Color32 {
    match k {
        TipKind::Error => RED,
        TipKind::Warn => ORANGE,
        TipKind::Tip => BLUE,
    }
}

/// A round badge with a letter: "!" for problems, "i" for tips.
fn badge(p: &egui::Painter, c: egui::Pos2, k: TipKind) {
    p.circle_filled(c, 7.5, color(k));
    let s = if k == TipKind::Tip { "i" } else { "!" };
    p.text(c + vec2(0.0, 0.5), Align2::CENTER_CENTER, s, FontId::proportional(11.0), Color32::WHITE);
}

/// Most entries listed when the card is open; the rest are counted.
const MAX_ROWS: usize = 6;
const WIDTH: f32 = 330.0;

/// Shows `tips` at the bottom left of `rect` (the workspace viewport). `key` keeps the open /
/// folded state apart per workspace. `lift` moves the card up past bars along the bottom edge.
/// Returns the key of an entry's button when it was clicked.
pub fn card(ui: &egui::Ui, rect: Rect, key: &str, tips: &Tips, lift: f32) -> Option<&'static str> {
    let mut clicked = None;
    let ctx = ui.ctx();
    let id = egui::Id::new(("tipps", key));
    let mut open = ctx.data_mut(|d| *d.get_persisted_mut_or(id, true));
    // too little room: fold it rather than cover the model
    let room = rect.height() > 560.0 + lift && rect.width() > 560.0;
    let anchor = pos2(rect.left() + 12.0, rect.bottom() - 12.0 - lift);
    let (errs, warns) = (tips.count(TipKind::Error), tips.count(TipKind::Warn));
    egui::Area::new(id.with("area"))
        .order(egui::Order::Middle)
        .fixed_pos(anchor)
        .pivot(Align2::LEFT_BOTTOM)
        .constrain_to(rect)
        .show(ctx, |ui| {
            if !(open && room) {
                // ---- folded: a pill with the counts
                let label = "Tipps";
                let font = FontId::proportional(13.0);
                let tw = ui.fonts(|f| f.layout_no_wrap(label.into(), font.clone(), TEXT).size().x);
                let extra = [(errs, TipKind::Error), (warns, TipKind::Warn)].iter().filter(|(n, _)| *n > 0).count() as f32 * 34.0;
                let (r, resp) = ui.allocate_exact_size(vec2(36.0 + tw + extra + 10.0, 28.0), Sense::click());
                let p = ui.painter();
                p.rect_filled(r, 14.0, if resp.hovered() { Color32::WHITE } else { BG });
                p.rect_stroke(r, 14.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
                badge(p, pos2(r.left() + 16.0, r.center().y), TipKind::Tip);
                p.text(pos2(r.left() + 30.0, r.center().y), Align2::LEFT_CENTER, label, font, TEXT);
                let mut x = r.left() + 36.0 + tw;
                for (n, k) in [(errs, TipKind::Error), (warns, TipKind::Warn)] {
                    if n > 0 {
                        badge(p, pos2(x + 8.0, r.center().y), k);
                        p.text(pos2(x + 18.0, r.center().y), Align2::LEFT_CENTER, n.to_string(), FontId::proportional(12.5), color(k));
                        x += 34.0;
                    }
                }
                let hover = if room { "Tipps einblenden" } else { "Tipps einblenden (Fenster vergrößern)" };
                if resp.on_hover_text(hover).clicked() && room {
                    open = true;
                }
                return;
            }
            // ---- open
            egui::Frame::new()
                .fill(BG)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
                    // header
                    ui.horizontal(|ui| {
                        let (b, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        badge(ui.painter(), b.center(), TipKind::Tip);
                        ui.label(egui::RichText::new("Tipps").size(14.0).color(TEXT).strong());
                        let state = if errs > 0 {
                            egui::RichText::new(format!("{} Fehler", errs)).color(RED)
                        } else if warns > 0 {
                            egui::RichText::new(format!("{} Warnung{}", warns, if warns == 1 { "" } else { "en" })).color(ORANGE)
                        } else {
                            egui::RichText::new("alles in Ordnung").color(GREEN)
                        };
                        ui.label(state.size(12.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 3.0, Color32::from_rgb(226, 229, 233));
                            }
                            ui.painter().line_segment([r.center() - vec2(5.0, 0.0), r.center() + vec2(5.0, 0.0)], Stroke::new(1.6_f32, DIM));
                            if resp.on_hover_text("Tipps ausblenden").clicked() {
                                open = false;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    step_row(ui, "Jetzt", &tips.step, TEXT);
                    if let Some(n) = &tips.next {
                        step_row(ui, "Als Nächstes", n, DIM);
                    }
                    let rows = tips.sorted();
                    if !rows.is_empty() {
                        ui.add_space(3.0);
                        let (sep, _) = ui.allocate_exact_size(vec2(WIDTH, 1.0), Sense::hover());
                        ui.painter().rect_filled(sep, 0.0, Color32::from_rgb(220, 223, 227));
                        ui.add_space(3.0);
                    }
                    for t in rows.iter().take(MAX_ROWS) {
                        if let Some(k) = tip_row(ui, t) {
                            clicked = Some(k);
                        }
                    }
                    if rows.len() > MAX_ROWS {
                        let more: Vec<&str> = rows[MAX_ROWS..].iter().map(|t| t.title.as_str()).collect();
                        ui.label(egui::RichText::new(format!("+ {} weitere", rows.len() - MAX_ROWS)).size(11.5).color(DIM)).on_hover_text(more.join("\n"));
                    }
                });
        });
    ctx.data_mut(|d| d.insert_persisted(id, open));
    clicked
}

fn step_row(ui: &mut egui::Ui, head: &str, text: &str, col: Color32) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(78.0, 16.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
            ui.set_min_width(78.0);
            ui.label(egui::RichText::new(head).size(11.5).color(DIM));
        });
        ui.add(egui::Label::new(egui::RichText::new(text).size(12.5).color(col)).wrap());
    });
}

fn tip_row(ui: &mut egui::Ui, t: &Tip) -> Option<&'static str> {
    let mut clicked = None;
    ui.horizontal_top(|ui| {
        let (b, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        badge(ui.painter(), b.center(), t.kind);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(egui::Label::new(egui::RichText::new(&t.title).size(12.5).color(if t.kind == TipKind::Tip { TEXT } else { color(t.kind) }).strong()).wrap());
            if !t.text.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(&t.text).size(11.5).color(DIM)).wrap());
            }
            if let Some((label, key)) = &t.action {
                ui.add_space(2.0);
                let b = egui::Button::new(egui::RichText::new(label).size(12.0).color(Color32::WHITE)).fill(color(t.kind)).corner_radius(4.0).min_size(vec2(0.0, 22.0));
                if ui.add(b).clicked() {
                    clicked = Some(*key);
                }
            }
        });
    });
    ui.add_space(2.0);
    clicked
}

impl super::App {
    /// The Tipps card of the application running in the 3D viewport (Blech, Schweißen,
    /// Mechanismus); nothing in plain part and assembly modelling.
    pub(super) fn workspace_tips(&self, ui: &egui::Ui, rect: Rect) {
        use super::tipps_rules as r;
        let (key, tips) = if self.mech.active && self.asm.is_some() {
            let a = self.asm.as_ref().unwrap();
            ("mech", r::mechanism(&r::MechState { mech: &a.data.mechanism, dof: self.mech.dof, running: self.mech.job.is_some(), dragging: self.mech.dragging }))
        } else if self.weld.active && self.asm.is_some() {
            let comps = self.asm.as_ref().map(|a| a.data.components.iter().filter(|c| !c.suppressed).count()).unwrap_or(0);
            ("weld", r::weld(&self.weld_facts(ui.ctx()), comps, self.weld.edit.is_some()))
        } else if self.blech.on && self.is_sheet_part() {
            ("sheet", r::sheet(self.result.sheet.as_ref()))
        } else {
            return;
        };
        let _ = card(ui, rect, key, &tips, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_puts_errors_first_and_drops_repeats() {
        let mut t = Tips::new("x");
        t.tip("a", "");
        t.warn("b", "");
        t.error("c", "");
        t.warn("b", "again");
        let order: Vec<&str> = t.sorted().iter().map(|t| t.title.as_str()).collect();
        assert_eq!(order, ["c", "b", "a"]);
        assert_eq!(t.count(TipKind::Warn), 1);
    }
}
