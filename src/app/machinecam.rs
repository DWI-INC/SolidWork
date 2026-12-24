//! Maschinenkameras: the window with the live pictures. It says which cameras should run and
//! draws what they publish (`crate::machcam::stream::Hub`); the setup is in `camwizard`.
//!
//! Streams run only while the window is open and visible, and never more than the user allows.

use super::camwizard::Wizard;
use super::creo::fieldset;
use super::dlgkit::{self, btn, combo, lbl, Dlg};
use super::icons::Icon;
use super::ribbon::theme::*;
use super::*;
use crate::machcam::secret::{Keychain, Memory, Store};
use crate::machcam::stream::{rate_text, Hub, Status, Wake, PAUSES};
use crate::machcam::{Camera as Cam, Config, Fault, Method, State};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind};
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Behind the pictures.
const DARK: Color32 = Color32::from_rgb(28, 32, 36);
const PALE: Color32 = Color32::from_rgb(222, 226, 230);
/// Room under a picture for its name and buttons.
const BAR: f32 = 34.0;
const GAP: f32 = 8.0;

#[derive(Default)]
pub struct CamUi {
    pub open: bool,
    pub cfg: Config,
    /// made when the window opens for the first time
    hub: Option<Hub>,
    /// shown pictures: number of the picture and its texture
    tex: HashMap<String, (u64, egui::TextureHandle)>,
    /// tiles, or one large picture with the others beside it
    pub tiles: bool,
    pub main: Option<String>,
    paused: HashSet<String>,
    pub full: Option<String>,
    /// the window was made full screen for `full` and goes back afterwards
    full_window: bool,
    pub wizard: Option<Wizard>,
    remove: Option<String>,
    /// passwords on their way into or out of the keychain
    keys: Vec<mpsc::Receiver<Result<(), String>>>,
    note: Option<String>,
    /// demo scenes: states to show instead of real streams
    pub fake: HashMap<String, Status>,
}

/// What the user asked for in a picture's bar.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Do {
    Start,
    Pause,
    Again,
    Full,
    Main,
    Edit,
    Remove,
}

/// The cameras that may run, the most important first: all that fit into the limit.
fn wanted<'a>(cfg: &'a Config, paused: &HashSet<String>, main: Option<&str>, full: Option<&str>) -> Vec<(&'a Cam, u32)> {
    let runs = |c: &&Cam| !paused.contains(&c.id);
    if let Some(f) = full {
        // the others cannot be seen
        return cfg.cameras.iter().filter(|c| c.id == f).filter(runs).map(|c| (c, 0)).collect();
    }
    let first = cfg.cameras.iter().filter(|c| Some(c.id.as_str()) == main);
    let rest = cfg.cameras.iter().filter(|c| Some(c.id.as_str()) != main);
    let mut v: Vec<(&Cam, u32)> = first.map(|c| (c, 0)).chain(rest.map(|c| (c, cfg.tile_fps))).filter(|(c, _)| runs(c)).collect();
    v.truncate(cfg.max_streams.clamp(1, Config::MOST));
    v
}

/// Columns for `n` tiles in `w` × `h`, so that 4:3 pictures get as large as possible.
fn columns(n: usize, w: f32, h: f32) -> usize {
    let width = |cols: usize| {
        let rows = n.div_ceil(cols) as f32;
        let tw = (w - GAP * (cols as f32 - 1.0)) / cols as f32;
        let th = (h - GAP * (rows - 1.0)) / rows - BAR;
        // so low that it has to scroll: then the width counts
        tw.min(th.max(110.0) * 4.0 / 3.0)
    };
    (1..=n.max(1)).max_by(|a, b| width(*a).total_cmp(&width(*b)).then(b.cmp(a))).unwrap_or(1)
}

/// `size` as large as possible in the middle of `r`.
fn fit(size: egui::Vec2, r: Rect) -> Rect {
    let k = (r.width() / size.x.max(1.0)).min(r.height() / size.y.max(1.0));
    Rect::from_center_size(r.center(), size * k)
}

fn color(s: State) -> Color32 {
    match s {
        State::Connected => Color32::from_rgb(46, 160, 67),
        State::Connecting => Color32::from_rgb(64, 132, 214),
        State::Off => Color32::from_rgb(140, 146, 154),
        State::Unreachable | State::Broken => Color32::from_rgb(214, 48, 40),
        State::Unsupported | State::Misconfigured => Color32::from_rgb(214, 124, 0),
    }
}

/// `t` on at most `rows` lines of width `w`, cut with "…".
fn text(ui: &egui::Ui, t: &str, size: f32, col: Color32, w: f32, rows: usize) -> Arc<egui::Galley> {
    let mut j = egui::text::LayoutJob::simple(t.to_string(), FontId::proportional(size), col, w.max(10.0));
    j.wrap.max_rows = rows.max(1);
    j.wrap.break_anywhere = rows <= 1;
    ui.fonts(|f| f.layout_job(j))
}

/// "MJPEG · 640 × 480 · 15 Bilder/s · …"
fn details(s: &Status) -> String {
    let mut v = vec![s.format.to_string(), format!("{} × {}", s.size.0, s.size.1)];
    if s.rate > 0.0 {
        // fewer are shown than come in: say both
        v.push(if s.shown_rate < s.rate * 0.8 { format!("{} (gezeigt {})", rate_text(s.rate), rate_text(s.shown_rate)) } else { rate_text(s.rate) });
    }
    if s.bits > 0.0 {
        v.push(format!("{:.1} Mbit/s", s.bits / 1e6).replace('.', ","));
    }
    v.retain(|t| !t.is_empty());
    v.join(" · ")
}

/// What of the delay can be measured, in milliseconds.
fn delay(s: &Status) -> String {
    let ms = |d: Duration| if d < Duration::from_millis(1) { "< 1 ms".to_string() } else { format!("{} ms", d.as_millis()) };
    match s.rtt {
        Some(r) => format!("Netzwerk {} · Verarbeitung {}", ms(r), ms(s.work)),
        None => format!("Verarbeitung {}", ms(s.work)),
    }
}

/// The headline and the explanation when there is no live picture.
fn message(s: Option<&Status>, paused: bool, full_up: usize) -> (State, String, String) {
    let Some(s) = s.filter(|_| !paused) else {
        return if paused {
            (State::Off, "Angehalten".into(), "Die Verbindung ist beendet. „Starten“ zeigt das Bild wieder.".into())
        } else {
            (State::Off, "Wartet".into(), format!("Es laufen schon {full_up} Kameras gleichzeitig, mehr sind nicht erlaubt. Eine andere anhalten oder die Grenze oben erhöhen."))
        };
    };
    let state = s.state();
    let mut t = s.fault.as_ref().map(Fault::text).unwrap_or_default();
    if let Some(r) = s.retry {
        let left = r.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
        t.push_str(&format!("\nNeuer Versuch in {left} s ({} von {}).", s.tries, PAUSES.len()));
    } else if s.given_up() && s.fault.as_ref().is_some_and(|f| !f.permanent()) {
        t.push_str("\nSolidWork versucht es nicht weiter. „Neu verbinden“ beginnt von vorn.");
    } else if s.fault.is_some() && s.fault.as_ref().is_some_and(|f| matches!(f, Fault::Consent(_) | Fault::Cert { .. } | Fault::OtherHost(_))) {
        t.push_str("\nZum Zustimmen die Kamera bearbeiten.");
    }
    (state, state.name().to_string(), t)
}

const ADD: &str = "Kamera hinzufügen …";
const LIMIT: &str = "Gleichzeitig höchstens";

/// Parts of these widths put side by side, a new line where the next one no longer fits.
fn lines(widths: &[f32], gap: f32, room: f32) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = vec![];
    let mut x = 0.0;
    for (i, w) in widths.iter().enumerate() {
        match out.last_mut().filter(|_| x + gap + w <= room) {
            Some(l) => {
                l.end = i + 1;
                x += gap + w;
            }
            None => {
                out.push(i..i + 1);
                x = *w;
            }
        }
    }
    out
}

impl CamUi {
    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.cfg).unwrap_or_default()
    }
    pub fn load_json(&mut self, s: &str) {
        if let Ok(c) = serde_json::from_str::<Config>(s) {
            self.cfg = c;
        }
    }

    fn hub(&mut self, ctx: &egui::Context) -> &mut Hub {
        self.hub.get_or_insert_with(|| {
            let ctx = ctx.clone();
            let wake: Wake = Arc::new(move || ctx.request_repaint());
            // demo scenes and tests leave the user's keychain alone
            let store: Arc<dyn Store> = if std::env::var_os("FREO_DEMO").is_some() { Arc::new(Memory::default()) } else { Arc::new(Keychain::default()) };
            Hub::new(store, wake)
        })
    }
    pub(super) fn store(&mut self, ctx: &egui::Context) -> Arc<dyn Store> {
        self.hub(ctx).store().clone()
    }

    fn status(&self, id: &str) -> Option<Status> {
        self.fake.get(id).cloned().or_else(|| self.hub.as_ref()?.status(id))
    }

    /// Runs `f` with the keychain in the background; a problem comes back as a note.
    fn key_job(&mut self, ctx: &egui::Context, f: impl FnOnce(&dyn Store) -> Result<(), String> + Send + 'static) {
        let store = self.store(ctx);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f(&*store));
            ctx.request_repaint();
        });
        self.keys.push(rx);
    }

    /// Takes over what the setup made.
    pub(super) fn keep(&mut self, ctx: &egui::Context, mut cam: Cam, secret: crate::machcam::Secret, changed: bool) {
        let id = cam.id.clone();
        let had = self.cfg.cameras.iter().any(|c| c.id == id && c.has_secret);
        cam.has_secret = !secret.is_empty();
        if cam.has_secret && changed {
            self.store(ctx).keep(&id, &secret);
            let k = id.clone();
            self.key_job(ctx, move |s| {
                s.set(&k, &secret).map_err(|e| format!("Das Passwort konnte nicht im Schlüsselbund gespeichert werden ({e}). Es gilt nur, bis SolidWork beendet wird."))
            });
        } else if had && !cam.has_secret {
            let k = id.clone();
            self.key_job(ctx, move |s| s.delete(&k).map_err(|e| format!("Das alte Passwort ließ sich nicht aus dem Schlüsselbund löschen ({e}).")));
        }
        self.paused.remove(&id);
        match self.cfg.cameras.iter_mut().find(|c| c.id == id) {
            Some(c) => *c = cam,
            None => self.cfg.cameras.push(cam),
        }
        if let Some(h) = &mut self.hub {
            h.again(&id);
        }
        self.main = Some(id);
    }

    fn drop_camera(&mut self, ctx: &egui::Context, id: &str) {
        let had = self.cfg.cameras.iter().any(|c| c.id == id && c.has_secret);
        self.cfg.cameras.retain(|c| c.id != id);
        self.tex.remove(id);
        self.paused.remove(id);
        if let Some(h) = &mut self.hub {
            h.stop(id);
        }
        if had {
            let k = id.to_string();
            self.key_job(ctx, move |s| s.delete(&k).map_err(|e| format!("Das Passwort ließ sich nicht aus dem Schlüsselbund löschen ({e}). Es steht dort unter „SolidWork Maschinenkameras“.")));
        }
    }

    /// The newest picture of a camera as a texture.
    fn texture(&mut self, ctx: &egui::Context, id: &str, s: Option<&Status>) -> Option<egui::TextureHandle> {
        if let Some((seq, p)) = s.and_then(|s| Some((s.seq, s.picture.as_ref()?))) {
            let old = self.tex.get_mut(id);
            if old.as_ref().is_none_or(|t| t.0 != seq) {
                let img = egui::ColorImage { size: [p.w, p.h], pixels: p.rgba.as_chunks::<4>().0.iter().map(|c| Color32::from_rgb(c[0], c[1], c[2])).collect() };
                match old {
                    Some(t) => {
                        t.0 = seq;
                        t.1.set(img, egui::TextureOptions::LINEAR);
                    }
                    None => {
                        self.tex.insert(id.into(), (seq, ctx.load_texture(format!("kamera {id}"), img, egui::TextureOptions::LINEAR)));
                    }
                }
            }
        }
        self.tex.get(id).map(|t| t.1.clone())
    }

    /// The picture, or why there is none. Returns whether it was clicked, and double-clicked.
    fn picture(&mut self, ui: &mut egui::Ui, r: Rect, cam: &Cam) -> (bool, bool) {
        let s = self.status(&cam.id);
        let paused = self.paused.contains(&cam.id);
        let tex = self.texture(ui.ctx(), &cam.id, s.as_ref());
        let resp = ui.interact(r, ui.id().with(("bild", &cam.id)), Sense::click());
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        p.rect_filled(r, 0.0, DARK);
        let live = s.as_ref().is_some_and(|s| s.live) && !paused;
        if let Some(t) = &tex {
            // an old picture must not pass for a live one
            let tint = if live { Color32::WHITE } else { Color32::from_gray(70) };
            p.image(t.id(), fit(t.size_vec2(), r), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
        }
        if live {
            let old = s.as_ref().and_then(|s| s.shown_at).map(|t| t.elapsed()).filter(|e| *e > Duration::from_secs(4));
            if let Some(e) = old {
                let g = text(ui, &format!("Bild ist {} s alt", e.as_secs()), 13.0, Color32::WHITE, r.width() - 24.0, 1);
                let b = Rect::from_min_size(r.min + vec2(8.0, 8.0), g.size() + vec2(12.0, 6.0));
                p.rect_filled(b, 3.0, Color32::from_rgb(180, 100, 0));
                p.galley(b.min + vec2(6.0, 3.0), g, Color32::WHITE);
            }
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        } else {
            let (st, head, t) = message(s.as_ref(), paused, self.cfg.max_streams);
            if s.as_ref().is_some_and(|s| s.retry.is_some()) {
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            let w = (r.width() - 24.0).min(560.0);
            let small = r.height() < 200.0;
            let head = text(ui, &head, if small { 14.0 } else { 17.0 }, Color32::WHITE, w - 20.0, 1);
            let room = ((r.height() - 24.0 - head.size().y) / 17.5).floor().max(0.0) as usize;
            let body = text(ui, &t, if small { 12.5 } else { 14.0 }, PALE, w, room.min(12));
            let cut = body.elided;
            let has_body = room > 0 && !t.is_empty();
            let h = head.size().y + if has_body { 8.0 + body.size().y } else { 0.0 };
            let top = r.center().y - h * 0.5;
            let hx = r.center().x - head.size().x * 0.5 + 9.0;
            p.circle_filled(pos2(hx - 13.0, top + head.size().y * 0.5), 5.0, color(st));
            let hh = head.size().y;
            p.galley(pos2(hx, top), head, Color32::WHITE);
            if has_body {
                p.galley(pos2(r.center().x - w * 0.5, top + hh + 8.0), body, PALE);
            }
            if cut && resp.hovered() {
                resp.clone().on_hover_text(&t);
            }
        }
        (resp.clicked(), resp.double_clicked())
    }

    /// Name, state and buttons of a camera on one line.
    fn bar(&mut self, ui: &mut egui::Ui, r: Rect, cam: &Cam, main: bool) -> Option<Do> {
        let s = self.status(&cam.id);
        let paused = self.paused.contains(&cam.id);
        let live = s.as_ref().is_some_and(|s| s.live) && !paused;
        let st = message(s.as_ref(), paused, 0).0;
        let state = if live { State::Connected } else { st };
        let mut hit = None;
        let mut buttons: Vec<(Icon, &str, Do)> = vec![];
        if paused {
            buttons.push((Icon::Player, "Starten", Do::Start));
        } else {
            buttons.push((Icon::SimPause, "Anhalten (Verbindung beenden)", Do::Pause));
        }
        buttons.push((Icon::Regenerate, "Neu verbinden", Do::Again));
        buttons.push((Icon::FullScreen, "Vollbild (Esc beendet es)", Do::Full));
        if main {
            buttons.push((Icon::EditDef, "Kamera bearbeiten", Do::Edit));
            buttons.push((Icon::Delete, "Kamera entfernen", Do::Remove));
        }
        let bw = 32.0;
        let left = r.width() - 8.0 - bw * buttons.len() as f32;
        ui.painter().rect_filled(r, 0.0, Color32::from_rgb(250, 251, 252));
        let dot = pos2(r.left() + 12.0, r.center().y);
        ui.painter().circle_filled(dot, 4.5, color(state));
        let title = cam.title();
        let g = text(ui, &title, 14.0, TEXT, left - 26.0, 1);
        let tw = g.size().x;
        ui.painter().galley(pos2(r.left() + 22.0, r.center().y - g.size().y * 0.5), g, TEXT);
        // the state in words where there is room; the dot alone is not enough for everybody
        let room = left - 26.0 - tw - 12.0;
        let word = if paused { "Angehalten" } else { state.name() };
        if room > dlgkit::tw(ui, word, 12.5) {
            ui.painter().text(pos2(r.left() + 22.0 + tw + 10.0, r.center().y + 0.5), Align2::LEFT_CENTER, word, FontId::proportional(12.5), LABEL);
        }
        let name = Rect::from_min_max(r.min, pos2(r.left() + left, r.bottom()));
        ui.interact(name, ui.id().with(("name", &cam.id)), Sense::hover()).on_hover_ui(|ui| {
            ui.set_max_width(380.0);
            ui.label(RichText::new(&title).strong());
            ui.label(format!("{}: {}", cam.method.name(), word));
            if let Some(s) = s.as_ref().filter(|_| live) {
                ui.label(details(s));
                ui.label(format!("Quelle: {}", s.label));
            }
        });
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.left() + left, r.top()), r.right_bottom())).layout(egui::Layout::left_to_right(egui::Align::Center)));
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, tip, d) in buttons {
            if dlgkit::tool(&mut ui, i, true, tip).clicked() {
                hit = Some(d);
            }
        }
        hit
    }

    /// One camera in `r`: picture above, bar below.
    fn tile(&mut self, ui: &mut egui::Ui, r: Rect, cam: &Cam, main: bool) -> Option<Do> {
        let pic = Rect::from_min_max(r.min, pos2(r.right(), r.bottom() - BAR));
        let (click, twice) = self.picture(ui, pic, cam);
        let hit = self.bar(ui, Rect::from_min_max(pos2(r.left(), pic.bottom()), r.max), cam, main);
        let sel = !main && !self.tiles && self.main.as_deref() == Some(&cam.id);
        ui.painter().rect_stroke(r, 0.0, Stroke::new(if sel { 2.0_f32 } else { 1.0 }, if sel { SEL_BORDER } else { dlgkit::LINE }), StrokeKind::Inside);
        hit.or(if twice { Some(Do::Full) } else if click && !main { Some(Do::Main) } else { None })
    }

    fn act(&mut self, ctx: &egui::Context, id: &str, d: Do) {
        match d {
            Do::Start => {
                self.paused.remove(id);
            }
            Do::Pause => {
                self.paused.insert(id.into());
            }
            Do::Again => {
                self.paused.remove(id);
                if let Some(h) = &mut self.hub {
                    h.again(id);
                }
            }
            Do::Full => {
                self.full = Some(id.into());
                if !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                    self.full_window = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                }
            }
            Do::Main => {
                self.main = Some(id.into());
                self.tiles = false;
            }
            Do::Edit => {
                if let Some(c) = self.cfg.cameras.iter().find(|c| c.id == id).cloned() {
                    let store = self.store(ctx);
                    self.wizard = Some(Wizard::edit(c, store, ctx));
                }
            }
            Do::Remove => self.remove = Some(id.into()),
        }
    }

    fn leave_full(&mut self, ctx: &egui::Context) {
        self.full = None;
        if std::mem::take(&mut self.full_window) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    /// The whole window for one camera.
    fn full_screen(&mut self, ctx: &egui::Context, id: &str) {
        let Some(cam) = self.cfg.cameras.iter().find(|c| c.id == id).cloned() else { return self.leave_full(ctx) };
        let all = ctx.screen_rect();
        let mut hit = None;
        let mut leave = false;
        egui::Area::new(egui::Id::new("cam_full")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
            // nothing behind it gets a click
            ui.allocate_rect(all, Sense::click_and_drag());
            ui.set_clip_rect(all);
            dlgkit::controls(ui);
            let bar = Rect::from_min_max(pos2(all.left(), all.bottom() - 44.0), all.max);
            ui.painter().rect_filled(all, 0.0, Color32::BLACK);
            let (_, twice) = self.picture(ui, Rect::from_min_max(all.min, pos2(all.right(), bar.top())), &cam);
            leave = twice;
            ui.painter().rect_filled(bar, 0.0, Color32::from_rgb(250, 251, 252));
            let end = 180.0;
            hit = self.bar(ui, Rect::from_min_max(bar.min, pos2(bar.right() - end, bar.bottom())), &cam, false);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(bar.right() - end + 8.0, bar.top()), bar.max)).layout(egui::Layout::left_to_right(egui::Align::Center)));
            leave |= btn(&mut ui, "Vollbild beenden", 160.0, 0);
        });
        match hit {
            Some(Do::Full) => leave = true,
            Some(d) => self.act(ctx, id, d),
            None => {}
        }
        if leave {
            self.leave_full(ctx);
        }
    }

    fn head(&mut self, ui: &mut egui::Ui) -> bool {
        let several = self.cfg.cameras.len() > 1;
        let limit = dlgkit::tw(ui, LIMIT, 14.0) + 8.0 + 64.0;
        // the parts with their widths; a narrow window puts them into several lines
        let mut parts = vec![(0, dlgkit::tw(ui, ADD, 14.0) + 24.0)];
        if several {
            parts.push((1, 130.0));
            if !self.tiles {
                parts.push((2, 220.0));
            }
            parts.push((3, limit));
        }
        let widths: Vec<f32> = parts.iter().map(|p| p.1).collect();
        let mut add = false;
        for line in lines(&widths, 8.0, ui.available_width()) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (part, _) in &parts[line] {
                    match part {
                        0 => add |= btn(ui, ADD, 0.0, 0),
                        1 => {
                            let mut v = usize::from(!self.tiles);
                            if combo(ui, "cam_view", 130.0, &mut v, &["Kacheln", "Hauptbild"], true, None) {
                                self.tiles = v == 0;
                            }
                        }
                        2 => {
                            let names: Vec<String> = self.cfg.cameras.iter().map(Cam::title).collect();
                            let list: Vec<&str> = names.iter().map(String::as_str).collect();
                            let mut k = self.cfg.cameras.iter().position(|c| Some(&c.id) == self.main.as_ref()).unwrap_or(0);
                            if combo(ui, "cam_main", 220.0, &mut k, &list, true, Some(Icon::MachineCam)) {
                                self.main = self.cfg.cameras.get(k).map(|c| c.id.clone());
                            }
                        }
                        _ => {
                            lbl(ui, LIMIT).on_hover_text("So viele Kameras laufen zugleich. Jede braucht Netzwerk und Rechenleistung.");
                            limit_combo(ui, "cam_limit", &mut self.cfg.max_streams);
                        }
                    }
                }
            });
        }
        add
    }

    fn numbers(&self, ui: &mut egui::Ui, id: &str) {
        let Some(s) = self.status(id).filter(|s| s.live && !self.paused.contains(id)) else {
            ui.label(RichText::new(" ").size(12.5));
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(14.0, 2.0);
            let t = |ui: &mut egui::Ui, t: String| ui.label(RichText::new(t).size(12.5).color(LABEL));
            t(ui, details(&s));
            t(ui, delay(&s)).on_hover_text("Netzwerk: einmal zur Kamera und zurück, gemessen beim Verbinden. Verarbeitung: vom Empfang bis zum fertigen Bild. Was Kamera und Maschine selbst brauchen, lässt sich hier nicht messen – meist ist das der größte Teil.");
            if s.load > 0.0 {
                t(ui, format!("Prozessor {:.0} %", (s.load * 100.0).max(1.0))).on_hover_text("Anteil eines Prozessorkerns für das Auspacken der Bilder");
            }
        });
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.head(ui) {
            self.wizard = Some(Wizard::new());
        }
        if let Some(n) = self.note.clone() {
            dlgkit::error(ui, &n);
            if btn(ui, "Verstanden", 0.0, 0) {
                self.note = None;
            }
        }
        let cams = self.cfg.cameras.clone();
        if cams.is_empty() {
            ui.add_space(ui.available_height() * 0.28);
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::MachineCam, true);
                ui.label(RichText::new("Noch keine Kamera").size(17.0).color(TEXT));
                ui.add(egui::Label::new(RichText::new("Eine Kamera an 3D-Drucker, CNC-Maschine oder im Raum verbinden: über die Maschine, eine Stream-Adresse oder USB.").size(14.0).color(LABEL)).wrap());
                ui.add_space(6.0);
                if btn(ui, "Kamera hinzufügen", 180.0, 1) {
                    self.wizard = Some(Wizard::new());
                }
            });
            return;
        }
        let area = Rect::from_min_max(ui.cursor().min, pos2(ui.cursor().min.x + ui.available_width(), ui.max_rect().bottom()));
        if self.tiles && cams.len() > 1 {
            let cols = columns(cams.len(), area.width(), area.height());
            let rows = cams.len().div_ceil(cols);
            let w = (area.width() - GAP * (cols as f32 - 1.0)) / cols as f32;
            let h = ((area.height() - GAP * (rows as f32 - 1.0)) / rows as f32).max(110.0 + BAR);
            let h = h.min(w * 0.8 + BAR);
            egui::ScrollArea::vertical().id_salt("cam_tiles").auto_shrink([false, false]).show(ui, |ui| {
                let (all, _) = ui.allocate_exact_size(vec2(area.width(), rows as f32 * (h + GAP) - GAP), Sense::hover());
                for (k, c) in cams.iter().enumerate() {
                    let at = all.min + vec2((k % cols) as f32 * (w + GAP), (k / cols) as f32 * (h + GAP));
                    if let Some(d) = self.tile(ui, Rect::from_min_size(at, vec2(w, h)), c, false) {
                        self.act(&ctx, &c.id, d);
                    }
                }
            });
            return;
        }
        let main = cams.iter().find(|c| Some(&c.id) == self.main.as_ref()).unwrap_or(&cams[0]).clone();
        self.main = Some(main.id.clone());
        let others: Vec<&Cam> = cams.iter().filter(|c| c.id != main.id).collect();
        // the others beside it, or below it in a narrow window
        let beside = area.width() > 640.0;
        let strip = if others.is_empty() {
            0.0
        } else if beside {
            (area.width() * 0.24).clamp(170.0, 280.0)
        } else {
            (area.height() * 0.28).clamp(96.0, 160.0)
        };
        let numbers = if area.width() > 560.0 { 22.0 } else { 38.0 };
        let gap = if others.is_empty() { 0.0 } else { GAP };
        let big = if beside { Rect::from_min_max(area.min, pos2(area.right() - strip - gap, area.bottom() - numbers)) } else { Rect::from_min_max(area.min, pos2(area.right(), area.bottom() - numbers - strip - gap)) };
        if let Some(d) = self.tile(ui, big, &main, true) {
            self.act(&ctx, &main.id, d);
        }
        let line = Rect::from_min_size(big.left_bottom() + vec2(0.0, 4.0), vec2(big.width(), numbers - 4.0));
        self.numbers(&mut ui.new_child(egui::UiBuilder::new().max_rect(line)), &main.id);
        if !others.is_empty() {
            let r = if beside { Rect::from_min_max(pos2(area.right() - strip, area.top()), area.max) } else { Rect::from_min_max(pos2(area.left(), area.bottom() - strip), area.max) };
            let mut side = ui.new_child(egui::UiBuilder::new().max_rect(r));
            side.set_clip_rect(r.intersect(ui.clip_rect()));
            let sc = if beside { egui::ScrollArea::vertical() } else { egui::ScrollArea::horizontal() };
            sc.id_salt("cam_side").auto_shrink([false, false]).show(&mut side, |ui| {
                let size = if beside { vec2(strip, strip * 0.75 + BAR) } else { vec2((strip - BAR) * 4.0 / 3.0 + 40.0, strip) };
                let step = size + vec2(GAP, GAP);
                let n = others.len() as f32;
                let (all, _) = ui.allocate_exact_size(if beside { vec2(size.x, n * step.y - GAP) } else { vec2(n * step.x - GAP, size.y) }, Sense::hover());
                for (k, c) in others.iter().enumerate() {
                    let off = if beside { vec2(0.0, k as f32 * step.y) } else { vec2(k as f32 * step.x, 0.0) };
                    if let Some(d) = self.tile(ui, Rect::from_min_size(all.min + off, size), c, false) {
                        self.act(&ctx, &c.id, d);
                    }
                }
            });
        }
        ui.advance_cursor_after_rect(area);
    }

    /// Draws everything of the cameras and starts and stops their streams.
    pub fn show(&mut self, ctx: &egui::Context) {
        let mut problems = vec![];
        self.keys.retain(|k| match k.try_recv() {
            Ok(Err(e)) => {
                problems.push(e);
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            _ => false,
        });
        self.note = problems.pop().or(self.note.take());
        if !self.open && self.wizard.is_none() && self.remove.is_none() {
            // closed: hang up everywhere
            if let Some(h) = self.hub.as_mut().filter(|h| h.running() > 0) {
                h.sync(&[], 0);
            }
            self.tex.clear();
            return;
        }
        if self.open {
            if let Some(id) = self.full.clone() {
                self.full_screen(ctx, &id);
            } else {
                let room = ctx.screen_rect().size() - vec2(40.0, 120.0);
                let size = vec2(860.0, 600.0).min(room);
                self.open = Dlg::new("machine_cams", "Maschinenkameras").palette().resizable(size).show(ctx, |ui| self.body(ui));
            }
        }
        if let Some(mut w) = self.wizard.take() {
            match w.show(ctx, self.cfg.cameras.len()) {
                camwizard::End::Open => self.wizard = Some(w),
                camwizard::End::Cancel => {}
                camwizard::End::Save(cam, secret, changed) => {
                    self.keep(ctx, *cam, secret, changed);
                    self.open = true;
                }
            }
        }
        if let Some(id) = self.remove.clone() {
            let name = self.cfg.cameras.iter().find(|c| c.id == id).map(Cam::title).unwrap_or_default();
            let mut yes = false;
            let mut no = false;
            let open = Dlg::new("cam_remove", "Kamera entfernen").modal().width(380.0).show(ctx, |ui| {
                ui.add(egui::Label::new(RichText::new(format!("„{name}“ aus SolidWork entfernen? Das gespeicherte Passwort wird mit gelöscht. An der Kamera selbst ändert sich nichts.")).size(14.0).color(TEXT)).wrap());
                (yes, no) = dlgkit::ok_cancel(ui, "Entfernen", true);
            });
            if yes {
                self.drop_camera(ctx, &id);
            }
            if yes || no || !open {
                self.remove = None;
            }
        }
        if !self.fake.is_empty() {
            return;
        }
        let hidden = !self.open || ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let main = self.main.clone().filter(|_| !self.tiles || self.cfg.cameras.len() < 2);
        self.hub(ctx);
        let list = if hidden { vec![] } else { wanted(&self.cfg, &self.paused, main.as_deref(), self.full.as_deref()) };
        if let Some(h) = &mut self.hub {
            h.sync(&list, Config::MOST);
        }
        if !list.is_empty() {
            // the streams stop by themselves when nobody asks for them
            ctx.request_repaint_after(Duration::from_secs(5));
        }
    }
}

pub(super) fn limit_combo(ui: &mut egui::Ui, key: &str, n: &mut usize) {
    let names: Vec<String> = (1..=Config::MOST).map(|k| k.to_string()).collect();
    let list: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut k = n.clamp(&mut 1, &mut Config::MOST.clone()).saturating_sub(1);
    if combo(ui, key, 64.0, &mut k, &list, true, None) {
        *n = k + 1;
    }
}

impl App {
    /// Esc leaves the full screen of a camera before any tool sees the key.
    pub(super) fn cam_keys(&mut self, ctx: &egui::Context) {
        if self.cams.full.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.cams.leave_full(ctx);
        }
    }

    pub fn cams_toggle(&mut self) {
        self.cams.open = !self.cams.open;
    }

    pub(super) fn cams_window(&mut self, ctx: &egui::Context) {
        let before = self.cams.cfg.clone();
        self.cams.show(ctx);
        // at once, not only when SolidWork ends: other windows and a crash
        if before != self.cams.cfg && std::env::var_os("FREO_DEMO").is_none() && !cfg!(test) {
            self.save_prefs();
        }
    }

    pub(super) fn settings_cams(&mut self, ui: &mut egui::Ui) {
        let para = |ui: &mut egui::Ui, t: &str| {
            ui.add(egui::Label::new(RichText::new(t).size(13.0).color(LABEL)).wrap());
        };
        fieldset(ui, "Leistung und Netzwerk", |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                lbl(ui, "Kameras gleichzeitig, höchstens");
                limit_combo(ui, "set_cam_limit", &mut self.cams.cfg.max_streams);
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                lbl(ui, "Bilder je Sekunde in Kacheln");
                const RATES: [u32; 6] = [1, 2, 5, 10, 15, 0];
                let mut k = RATES.iter().position(|r| *r == self.cams.cfg.tile_fps).unwrap_or(2);
                if combo(ui, "set_cam_rate", 100.0, &mut k, &["1", "2", "5", "10", "15", "alle"], true, None) {
                    self.cams.cfg.tile_fps = RATES[k];
                }
            });
            para(ui, "Kameras laufen nur, solange das Fenster „Maschinenkameras“ offen und sichtbar ist. Das Hauptbild zeigt alle Bilder.");
        });
        ui.add_space(4.0);
        fieldset(ui, "Kameras", |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let ctx = ui.ctx().clone();
            let mut hit = None;
            for c in &self.cams.cfg.cameras {
                ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                    if dlgkit::tool(ui, Icon::EditDef, true, "Bearbeiten").clicked() {
                        hit = Some((c.id.clone(), Do::Edit));
                    }
                    if dlgkit::tool(ui, Icon::Delete, true, "Entfernen").clicked() {
                        hit = Some((c.id.clone(), Do::Remove));
                    }
                    let what = if c.method == Method::Api { crate::machcam::adapters::of(c.adapter).name() } else { c.method.name() };
                    ui.add(egui::Label::new(RichText::new(format!("{}  ({what})", c.title())).size(14.0).color(TEXT)).truncate());
                });
            }
            if self.cams.cfg.cameras.is_empty() {
                para(ui, "Noch keine Kamera eingerichtet.");
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if btn(ui, "Kamera hinzufügen …", 0.0, 0) {
                    self.cams.wizard = Some(Wizard::new());
                }
                if btn(ui, "Maschinenkameras öffnen", 0.0, 0) {
                    self.cams.open = true;
                }
            });
            if let Some((id, d)) = hit {
                self.cams.act(&ctx, &id, d);
            }
        });
        ui.add_space(4.0);
        fieldset(ui, "Datenschutz", |ui| {
            para(ui, "Bilder gehen direkt von der Kamera an diesen Rechner und werden nur im Arbeitsspeicher verarbeitet, nicht gespeichert und nicht weitergeschickt.");
            para(ui, "Passwörter, Zugangscodes und API-Schlüssel stehen im Schlüsselbund des Systems unter „SolidWork Maschinenkameras“. In settings.json stehen nur Adresse und Name der Kamera.");
        });
    }
}

impl App {
    /// `tiles`, `main`, `one`, `full`, `empty`: made-up states. `wizard<step>`: the setup.
    /// `url=<address>[,<address>…]`: real MJPEG streams.
    pub(super) fn cams_demo(&mut self, which: &str) {
        use crate::machcam::{AdapterId, Picture, Risk};
        let u = &mut self.cams;
        u.open = true;
        u.tiles = which.contains("tiles");
        if let Some(list) = which.strip_prefix("url=") {
            u.tiles = list.contains(',');
            for (k, a) in list.split(',').enumerate() {
                u.cfg.cameras.push(Cam { machine: format!("Maschine {}", k + 1), name: "Kamera".into(), address: a.into(), accepted: vec![Risk::Plain], ..Cam::new(AdapterId::Generic) });
            }
            return;
        }
        if which.contains("empty") {
            return;
        }
        let picture = |hue: u8| {
            let (w, h) = (320usize, 240usize);
            let rgba = (0..w * h)
                .flat_map(|i| {
                    let (x, y) = (i % w, i / w);
                    let part = (110..210).contains(&x) && (90..190).contains(&y);
                    let g = (40 + y / 3 + if x % 40 < 2 || y % 40 < 2 { 24 } else { 0 }) as u8;
                    if part { [hue, 150, 255 - hue, 255] } else { [g, g, g + 8, 255] }
                })
                .collect();
            Some(Arc::new(Picture { w, h, rgba }))
        };
        let live = |hue, format, size, rate| Status { live: true, picture: picture(hue), seq: 1, shown_at: Some(Instant::now() + Duration::from_secs(600)), format, size, rate, shown_rate: rate, bits: rate * 2.4e5, rtt: Some(Duration::from_millis(3)), work: Duration::from_millis(4), load: 0.06, label: "http://192.168.1.50/webcam/?action=stream".into(), ..Default::default() };
        let states = [
            ("Artillery M1 Pro", "Bauraum", AdapterId::ArtilleryM1Pro, live(230, "MJPEG", (640, 480), 15.0)),
            ("Bambu Lab P1S", "Kamera", AdapterId::Bambu, live(90, "JPEG", (1280, 720), 0.6)),
            ("CNC-Fräse", "Spindel", AdapterId::Generic, Status { fault: Some(Fault::Unreachable("192.168.1.60 ist erreichbar, aber auf Port 554 antwortet kein Dienst.".into())), retry: Some(Instant::now() + Duration::from_secs(8)), tries: 4, ..Default::default() }),
            ("Voron", "Düse", AdapterId::Moonraker, Status { fault: Some(Fault::NoStream("Moonraker ist erreichbar, kennt aber keine eingeschaltete Kamera. Die Kamera in Mainsail oder Fluidd unter Einstellungen ▸ Kameras anlegen, oder hier „Andere Kamera“ mit der Stream-Adresse wählen.".into())), ..Default::default() }),
        ];
        for (m, n, a, s) in states.into_iter().take(if which.contains("one") { 1 } else { 4 }) {
            let c = Cam { machine: m.into(), name: n.into(), ..Cam::new(a) };
            u.fake.insert(c.id.clone(), s);
            u.cfg.cameras.push(c);
        }
        if which.contains("bad") {
            u.main = u.cfg.cameras.last().map(|c| c.id.clone());
        }
        if which.contains("full") {
            u.full = u.cfg.cameras.first().map(|c| c.id.clone());
        }
        if let Some(k) = which.split_once("wizard").and_then(|w| w.1.chars().next()?.to_digit(10)) {
            let mut w = Wizard::new();
            if k > 0 {
                w.cam = Cam { method: Method::Rtsp, address: "rtsp://192.168.1.60:554/stream1".into(), user: "admin".into(), machine: "CNC-Fräse".into(), name: "Spindel".into(), ..Cam::new(AdapterId::Generic) };
            }
            w.step = k.min(4) as usize;
            u.wizard = Some(w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machcam::AdapterId;

    fn cfg(n: usize) -> Config {
        Config { cameras: (0..n).map(|k| Cam { id: k.to_string(), ..Cam::new(AdapterId::Generic) }).collect(), ..Default::default() }
    }
    fn ids(v: Vec<(&Cam, u32)>) -> Vec<(String, u32)> {
        v.into_iter().map(|(c, f)| (c.id.clone(), f)).collect()
    }

    #[test]
    fn the_main_picture_runs_first_and_the_limit_holds() {
        let c = cfg(6);
        let none = HashSet::new();
        let w = ids(wanted(&c, &none, Some("5"), None));
        assert_eq!(w, [("5".to_string(), 0), ("0".into(), 5), ("1".into(), 5), ("2".into(), 5)]);
        // a paused one makes room for the next
        let w = ids(wanted(&c, &HashSet::from(["0".to_string(), "5".to_string()]), Some("5"), None));
        assert_eq!(w.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["1", "2", "3", "4"]);
        assert_eq!(ids(wanted(&c, &none, Some("5"), Some("3"))), [("3".to_string(), 0)]);
        assert_eq!(wanted(&Config { max_streams: 0, ..cfg(3) }, &none, None, None).len(), 1);
    }

    #[test]
    fn tiles_use_the_room() {
        assert_eq!((columns(1, 800.0, 600.0), columns(2, 900.0, 400.0), columns(2, 360.0, 800.0)), (1, 2, 1));
        assert_eq!((columns(4, 900.0, 700.0), columns(9, 1200.0, 900.0)), (2, 3));
        assert_eq!(columns(0, 100.0, 100.0), 1);
    }

    #[test]
    fn messages_say_what_happens_next() {
        let mut s = Status { fault: Some(Fault::Unreachable("Weg.".into())), retry: Some(Instant::now() + Duration::from_secs(4)), tries: 3, ..Default::default() };
        let (st, head, t) = message(Some(&s), false, 4);
        assert_eq!((st, head.as_str()), (State::Unreachable, "Nicht erreichbar"));
        assert!(t.contains("Neuer Versuch in 4 s (3 von 7)"), "{t}");
        s.retry = None;
        assert!(message(Some(&s), false, 4).2.contains("nicht weiter"));
        s.fault = Some(Fault::Auth("Falsch.".into()));
        assert_eq!(message(Some(&s), false, 4).2, "Falsch.");
        assert_eq!(message(Some(&s), true, 4).1, "Angehalten");
        assert!(message(None, false, 2).2.contains("schon 2 Kameras"));
    }

    #[test]
    fn numbers_read_well() {
        let s = Status { format: "H.264", size: (1920, 1080), rate: 25.0, shown_rate: 5.0, bits: 4.25e6, rtt: Some(Duration::from_millis(3)), work: Duration::from_micros(300), ..Default::default() };
        assert_eq!(details(&s), "H.264 · 1920 × 1080 · 25 Bilder/s (gezeigt 5 Bilder/s) · 4,2 Mbit/s");
        assert_eq!(delay(&s), "Netzwerk 3 ms · Verarbeitung < 1 ms");
    }

    fn frame(app: &mut App, ctx: &egui::Context, size: egui::Vec2, events: Vec<egui::Event>) {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)), events, ..Default::default() };
        let _ = ctx.run(raw, |ctx| {
            app.cam_keys(ctx);
            dlgkit::begin_frame(ctx);
            app.cams.show(ctx);
        });
    }

    /// Every view and step draws in small and large windows, without a single connection.
    #[test]
    fn all_views_draw_in_every_size() {
        for size in [vec2(420.0, 360.0), vec2(1000.0, 640.0), vec2(2560.0, 1400.0)] {
            for view in ["tiles", "main", "bad", "one", "empty", "full", "wizard0", "wizard1", "wizard2", "wizard3", "wizard4"] {
                let (mut app, ctx) = (App::new(None), egui::Context::default());
                app.cams_demo(view);
                for _ in 0..3 {
                    frame(&mut app, &ctx, size, vec![]);
                }
                assert!(app.cams.open && app.cams.hub.as_ref().is_none_or(|h| h.running() == 0), "{view}");
            }
        }
    }

    #[test]
    fn esc_ends_the_full_screen_and_not_the_window() {
        let (mut app, ctx) = (App::new(None), egui::Context::default());
        app.cams_demo("full");
        let size = vec2(1000.0, 640.0);
        frame(&mut app, &ctx, size, vec![]);
        let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut app, &ctx, size, vec![esc]);
        assert!(app.cams.full.is_none() && app.cams.open);
    }

    #[test]
    fn a_narrow_window_puts_the_head_into_lines() {
        let w = [160.0, 130.0, 220.0, 220.0];
        assert_eq!(lines(&w, 8.0, 800.0), vec![0..4]);
        assert_eq!(lines(&w, 8.0, 460.0), vec![0..2, 2..4]);
        assert_eq!(lines(&w, 8.0, 100.0).len(), 4);
        assert!(lines(&[], 8.0, 100.0).is_empty());
    }

    #[test]
    fn a_removed_camera_and_its_password_are_gone() {
        let (mut app, ctx) = (App::new(None), egui::Context::default());
        let store = Arc::new(Memory::default());
        app.cams.hub = Some(Hub::new(store.clone(), Arc::new(|| {})));
        let c = Cam { name: "K".into(), ..Cam::new(AdapterId::Generic) };
        let id = c.id.clone();
        app.cams.keep(&ctx, c, crate::machcam::Secret { password: "Kq7-Lang9".into(), ..Default::default() }, true);
        assert!(app.cams.cfg.cameras[0].has_secret && store.get(&id).is_ok() && !app.cams.to_json().contains("Kq7"));
        app.cams.keys.drain(..).for_each(|k| k.recv().unwrap().unwrap());
        app.cams.drop_camera(&ctx, &id);
        app.cams.keys.drain(..).for_each(|k| k.recv().unwrap().unwrap());
        assert!(app.cams.cfg.cameras.is_empty() && store.get(&id).is_err());
    }
}
