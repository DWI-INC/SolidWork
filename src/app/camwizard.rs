//! Setting up a camera in five steps: device, way of connecting, address and sign-in, test, name.
//! Nothing is contacted before the user has seen the address and agreed to its risks.

use super::dlgkit::{self, btn, chk, combo, lbl, lbl_bold, Dlg, CTL_H};
use super::icons::Icon;
use super::ribbon::theme::*;
use super::*;
use crate::machcam::adapters;
use crate::machcam::net::Cancel;
use crate::machcam::secret::Store;
use crate::machcam::stream::{test_machine, test_stream, Report};
use crate::machcam::url::{split_secrets, HIDDEN};
use crate::machcam::usb::{self, Device};
use crate::machcam::{consent, risks, short_print, AdapterId, Camera as Cam, Fault, Method, Risk, Secret, Support};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind};
use std::sync::mpsc;

const W: f32 = 600.0;
const STEPS: [&str; 5] = ["Gerät", "Verbindung", "Adresse", "Test", "Name"];
const GOOD: Color32 = Color32::from_rgb(30, 140, 60);
const BAD: Color32 = Color32::from_rgb(200, 40, 30);
const WARN: Color32 = Color32::from_rgb(176, 98, 0);

/// How the wizard stands after a frame.
pub enum End {
    Open,
    Cancel,
    /// the camera, its secret, and whether the secret has to be written
    Save(Box<Cam>, Secret, bool),
}

#[derive(Default)]
enum Test<T> {
    #[default]
    No,
    Runs(mpsc::Receiver<Result<T, Fault>>),
    Done(Result<T, Fault>),
    /// not worth trying
    Skipped,
}

impl<T> Test<T> {
    fn poll(&mut self) {
        if let Test::Runs(rx) = self {
            match rx.try_recv() {
                Ok(Err(Fault::Cancelled)) => *self = Test::No,
                Ok(r) => *self = Test::Done(r),
                Err(mpsc::TryRecvError::Disconnected) => *self = Test::Skipped,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
    fn runs(&self) -> bool {
        matches!(self, Test::Runs(_))
    }
}

pub struct Wizard {
    pub step: usize,
    pub cam: Cam,
    edit: bool,
    /// address when the consents of `cam` were given
    was: String,
    password: String,
    /// what the keychain has
    kept: Secret,
    loading: Option<mpsc::Receiver<Result<Secret, String>>>,
    forget: bool,
    error: Option<String>,
    devices: Test<Vec<Device>>,
    cancel: Cancel,
    machine: Test<String>,
    stream: Test<Report>,
    shot: Option<egui::TextureHandle>,
    /// orientation `shot` was made with
    shot_as: (u8, bool, bool),
}

impl Drop for Wizard {
    /// Leaving ends a running test.
    fn drop(&mut self) {
        self.cancel.stop();
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Self::new()
    }
}

/// A badge with how far something can be relied on.
fn badge(ui: &mut egui::Ui, right: egui::Pos2, s: Support) {
    let (bg, fg) = match s {
        Support::Verified => (Color32::from_rgb(218, 243, 222), Color32::from_rgb(24, 110, 46)),
        Support::Experimental => (Color32::from_rgb(255, 238, 204), Color32::from_rgb(140, 84, 0)),
        Support::Unavailable => (Color32::from_rgb(232, 234, 236), Color32::from_rgb(104, 110, 118)),
    };
    let w = dlgkit::tw(ui, s.name(), 12.0) + 14.0;
    let r = Rect::from_min_max(pos2(right.x - w, right.y - 9.0), pos2(right.x, right.y + 9.0));
    ui.painter().rect_filled(r, 9.0, bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, s.name(), FontId::proportional(12.0), fg);
}

/// A row to choose, with its badge.
fn row(ui: &mut egui::Ui, on: bool, text: &str, s: Support) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    ribbon::button_bg(ui, r, &resp, true, on);
    ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, text, dlgkit::font(), if s == Support::Unavailable { Color32::from_rgb(120, 126, 134) } else { TEXT });
    badge(ui, r.right_center() - vec2(10.0, 0.0), s);
    resp.clicked()
}

fn para(ui: &mut egui::Ui, t: &str, col: Color32) {
    ui.add(egui::Label::new(RichText::new(t).size(13.0).color(col)).wrap());
}

impl Wizard {
    pub fn new() -> Wizard {
        Wizard {
            step: 0,
            cam: Cam::new(AdapterId::ArtilleryM1Pro),
            edit: false,
            was: String::new(),
            password: String::new(),
            kept: Secret::default(),
            loading: None,
            forget: false,
            error: None,
            devices: Test::No,
            cancel: Cancel::default(),
            machine: Test::No,
            stream: Test::No,
            shot: None,
            shot_as: (0, false, false),
        }
    }

    /// Changes a saved camera; its password is read in the background.
    pub fn edit(cam: Cam, store: Arc<dyn Store>, ctx: &egui::Context) -> Wizard {
        let mut w = Wizard::new();
        (w.step, w.edit, w.was) = (2, true, cam.address.clone());
        if cam.has_secret {
            let (tx, rx) = mpsc::channel();
            let (id, ctx) = (cam.id.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(store.get(&id));
                ctx.request_repaint();
            });
            w.loading = Some(rx);
        }
        w.cam = cam;
        w
    }

    /// The secret as it stands: what was typed, or else what was saved.
    fn secret(&self) -> Secret {
        let password = if !self.password.is_empty() {
            self.password.clone()
        } else if self.forget {
            String::new()
        } else {
            self.kept.password.clone()
        };
        let query = self.kept.query.iter().filter(|(k, _)| self.cam.address.contains(&format!("{k}={HIDDEN}"))).map(|(k, v)| (k.clone(), v.clone())).collect();
        Secret { password, query }
    }

    fn choose(&mut self, a: AdapterId) {
        if self.cam.adapter != a {
            let old = std::mem::take(&mut self.cam);
            self.cam = Cam { id: old.id, machine: old.machine, name: old.name, max_fps: old.max_fps, ..Cam::new(a) };
            self.password.clear();
            self.kept = Secret::default();
            self.forget = true;
            self.untest();
        }
    }

    fn untest(&mut self) {
        self.cancel.stop();
        self.cancel = Cancel::default();
        self.machine = Test::No;
        self.stream = Test::No;
        self.shot = None;
    }

    /// Takes over the third step; false with a reason when something is missing.
    fn settle(&mut self) -> bool {
        if self.cam.adapter != AdapterId::Usb {
            let t = split_secrets(&self.cam.address);
            self.cam.address = t.address;
            if let Some(u) = t.user.filter(|_| adapters::of(self.cam.adapter).fields(&self.cam).user.is_some()) {
                self.cam.user = u;
            }
            if let Some(p) = t.password {
                self.password = p;
            }
            self.kept.query.extend(t.query);
        }
        if self.cam.address != self.was {
            // what was agreed to belongs to the old address
            self.cam.cert.clear();
            self.cam.other_host.clear();
            self.was = self.cam.address.clone();
        }
        let s = self.secret();
        if self.cam.adapter != AdapterId::Usb && self.cam.address.is_empty() {
            self.error = Some("Die Adresse fehlt.".into());
        } else if let Err(f) = adapters::of(self.cam.adapter).check(&self.cam, &s) {
            self.error = Some(f.scrub(&s).text());
        } else if consent(&self.cam, &s).is_err() {
            self.error = Some("Bitte zuerst die Hinweise bestätigen.".into());
        } else {
            self.error = None;
        }
        self.error.is_none()
    }

    fn test(&mut self, ctx: &egui::Context, machine: bool, stream: bool) {
        self.cancel.stop();
        self.cancel = Cancel::default();
        let (mtx, mrx) = mpsc::channel();
        let (stx, srx) = mpsc::channel();
        if machine {
            self.machine = Test::Runs(mrx);
        }
        if stream {
            self.stream = Test::Runs(srx);
            self.shot = None;
        }
        // turned in the last step, so that the picture there shows what is chosen
        let cam = Cam { turn: 0, flip_h: false, flip_v: false, ..self.cam.clone() };
        let (secret, cancel, ctx) = (self.secret(), self.cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut there = true;
            if machine {
                let r = test_machine(&cam, &secret, &cancel);
                there = !matches!(r, Err(Fault::Unreachable(_) | Fault::Timeout(_)));
                let _ = mtx.send(if cancel.stopped() { Err(Fault::Cancelled) } else { r });
                ctx.request_repaint();
            }
            if stream && there {
                let r = test_stream(&cam, &secret, &cancel);
                let _ = stx.send(if cancel.stopped() { Err(Fault::Cancelled) } else { r });
            }
            drop(stx);
            ctx.request_repaint();
        });
    }

    fn works(&self) -> bool {
        matches!(self.stream, Test::Done(Ok(_)))
    }

    fn poll(&mut self) {
        self.machine.poll();
        self.stream.poll();
        self.devices.poll();
        if let Some(r) = self.loading.as_ref().and_then(|l| l.try_recv().ok()) {
            self.loading = None;
            match r {
                Ok(s) => self.kept = s,
                Err(e) => self.error = Some(format!("Das gespeicherte Passwort ist nicht lesbar ({e}). Bitte neu eintragen.")),
            }
        }
    }

    /// Draws the wizard; `count` cameras exist already.
    pub fn show(&mut self, ctx: &egui::Context, count: usize) -> End {
        self.poll();
        let mut end = End::Open;
        let title = if self.edit { "Kamera bearbeiten" } else { "Kamera hinzufügen" };
        let open = Dlg::new("cam_wizard", title).top().width(W).show(ctx, |ui| {
            self.steps(ui);
            ui.add_space(4.0);
            let room = (ctx.screen_rect().height() - 220.0).clamp(160.0, 400.0);
            egui::ScrollArea::vertical().id_salt(("cam_wizard", self.step)).max_height(room).min_scrolled_height(room).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(W - 14.0);
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                match self.step {
                    0 => self.device(ui),
                    1 => self.method(ui),
                    2 => self.address(ui),
                    3 => self.tests(ui),
                    _ => self.name(ui),
                }
            });
            if let Some(e) = &self.error {
                dlgkit::error(ui, e);
            }
            let last = self.step == 4;
            let dead = self.step == 1 && self.support() == Support::Unavailable;
            // a machine that is switched off can still be set up
            let next = if last {
                "Speichern"
            } else if self.step == 3 && !self.works() {
                "Ohne Bild weiter"
            } else {
                "Weiter"
            };
            let ok = !dead && self.loading.is_none() && !(self.step == 3 && (self.machine.runs() || self.stream.runs()));
            match dlgkit::footer(ui, &[("Zurück", self.step > 0)], &[(next, ok), ("Abbrechen", true)]) {
                Some("Zurück") => {
                    self.error = None;
                    if self.step == 3 {
                        self.untest();
                    }
                    self.step -= 1;
                }
                Some("Abbrechen") => end = End::Cancel,
                Some("Speichern") => end = self.save(),
                Some(_) => self.next(ctx, count),
                None => {}
            }
        });
        if !open {
            return End::Cancel;
        }
        end
    }

    fn support(&self) -> Support {
        adapters::of(self.cam.adapter).methods().iter().find(|m| m.0 == self.cam.method).map(|m| m.1).unwrap_or(Support::Unavailable)
    }

    fn next(&mut self, ctx: &egui::Context, count: usize) {
        self.error = None;
        match self.step {
            2 => {
                if !self.settle() {
                    return;
                }
                self.test(ctx, true, true);
            }
            3 => {
                if self.cam.machine.is_empty() {
                    self.cam.machine = match self.cam.adapter {
                        AdapterId::Bambu if !self.cam.model.starts_with("Anderes") && !self.cam.model.is_empty() => format!("Bambu Lab {}", self.cam.model),
                        AdapterId::ArtilleryM1Pro => "Artillery M1 Pro".into(),
                        AdapterId::OctoPrint => "OctoPrint".into(),
                        _ => format!("Maschine {}", count + 1),
                    };
                }
                if self.cam.name.is_empty() {
                    self.cam.name = if self.cam.pick.is_empty() { "Kamera".into() } else { self.cam.pick.clone() };
                }
            }
            _ => {}
        }
        self.step += 1;
    }

    fn save(&mut self) -> End {
        if self.cam.title().is_empty() {
            self.error = Some("Bitte einen Namen eintragen.".into());
            return End::Open;
        }
        let s = self.secret();
        let need = risks(&self.cam, &s);
        self.cam.accepted.retain(|r| need.contains(r));
        (self.cam.machine, self.cam.name) = (self.cam.machine.trim().into(), self.cam.name.trim().into());
        if self.works() {
            self.cam.tested = crate::model::drawing::today();
        }
        // the edited one may have lost its old entry with another device
        let changed = !self.edit || s != self.kept || !self.password.is_empty() || self.forget;
        End::Save(Box::new(self.cam.clone()), s, changed)
    }

    fn steps(&self, ui: &mut egui::Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(W, 30.0), Sense::hover());
        let w = W / STEPS.len() as f32;
        for (k, t) in STEPS.iter().enumerate() {
            let c = pos2(r.left() + w * k as f32 + 12.0, r.center().y);
            let (on, done) = (k == self.step, k < self.step);
            let p = ui.painter();
            let col = if on || done { SEL_BORDER } else { Color32::from_rgb(190, 196, 202) };
            if on {
                p.circle_filled(c, 11.0, col);
            } else {
                p.circle(c, 10.5, Color32::WHITE, Stroke::new(1.2_f32, col));
            }
            p.text(c, Align2::CENTER_CENTER, (k + 1).to_string(), FontId::proportional(13.0), if on { Color32::WHITE } else { col });
            p.text(c + vec2(18.0, 0.0), Align2::LEFT_CENTER, *t, dlgkit::font(), if on { TEXT } else { Color32::from_rgb(120, 126, 134) });
        }
    }

    fn device(&mut self, ui: &mut egui::Ui) {
        lbl_bold(ui, "Was soll verbunden werden?");
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for a in adapters::ALL {
                let d = adapters::of(a);
                if row(ui, a == self.cam.adapter, d.name(), d.support()) {
                    self.choose(a);
                }
            }
        });
        ui.add_space(4.0);
        para(ui, adapters::of(self.cam.adapter).basis(), LABEL);
        para(ui, "SolidWork sucht nicht selbst im Netzwerk nach Geräten: verbunden wird nur, was hier eingetragen ist.", LABEL);
    }

    fn method(&mut self, ui: &mut egui::Ui) {
        lbl_bold(ui, "Wie kommt das Bild zu SolidWork?");
        let list = adapters::of(self.cam.adapter).methods();
        if !list.iter().any(|m| m.0 == self.cam.method) {
            self.cam.method = list[0].0;
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (m, s) in list {
                if row(ui, *m == self.cam.method, m.name(), *s) && self.cam.method != *m {
                    self.cam.method = *m;
                    self.untest();
                }
            }
        });
        ui.add_space(4.0);
        let t = match self.cam.method {
            Method::Api if self.cam.adapter == AdapterId::Bambu => "Das Modell entscheidet: A1- und P1-Reihe senden Einzelbilder (etwa eines pro Sekunde), X1-, P2- und H2-Reihe ein Video. Alles läuft verschlüsselt und nur im lokalen Netzwerk, ohne Bambu-Cloud.",
            Method::Api => "SolidWork fragt die Maschine, wo ihr Kamerabild liegt. Verändert oder gesteuert wird an der Maschine nichts.",
            Method::Mjpeg => "Der übliche Weg für ustreamer, mjpg-streamer, crowsnest, viele IP-Kameras und Handy-Kamera-Apps. Mit https:// auch verschlüsselt.",
            Method::Snapshot => "SolidWork holt immer wieder ein einzelnes JPEG- oder PNG-Bild, höchstens zwei pro Sekunde. Für Geräte ohne Livestream.",
            Method::Rtsp => "Für IP-Kameras und Dienste wie MediaMTX. Mit rtsps:// verschlüsselt. Das Video entpackt auf dem Mac das System, unter Windows und Linux ein installiertes ffmpeg.",
            Method::BambuImage => "Nur für A1, A1 mini, A2L, P1P und P1S.",
            Method::BambuRtsp => "Für X1, X1C, X1E, P2S und die H2-Reihe. Am Drucker muss „LAN Only Liveview“ eingeschaltet sein.",
            Method::Usb => "Eine Webcam oder UVC-Kamera am USB-Anschluss dieses Rechners. Das System fragt beim ersten Mal nach der Erlaubnis.",
            Method::WebRtc => adapters::WEBRTC,
        };
        para(ui, t, LABEL);
    }

    fn address(&mut self, ui: &mut egui::Ui) {
        let f = adapters::of(self.cam.adapter).fields(&self.cam);
        let w = W - 20.0;
        if self.cam.adapter == AdapterId::Usb {
            self.usb(ui, w);
        }
        if !f.models.is_empty() && self.cam.method == Method::Api {
            lbl(ui, "Modell");
            let mut list = vec!["Bitte wählen"];
            list.extend(f.models);
            let mut k = f.models.iter().position(|m| *m == self.cam.model).map_or(0, |k| k + 1);
            if combo(ui, "cam_model", w, &mut k, &list, true, Some(Icon::PrPrinter)) {
                self.cam.model = if k == 0 { String::new() } else { f.models[k - 1].to_string() };
            }
        }
        if let Some((label, hint)) = f.address {
            lbl(ui, label);
            ui.add_sized(vec2(w, CTL_H), dlgkit::edit(&mut self.cam.address).hint_text(hint));
        }
        if let Some(l) = f.user {
            lbl(ui, l);
            dlgkit::field(ui, &mut self.cam.user, w, true);
        }
        if let Some(l) = f.secret {
            lbl(ui, l);
            let has = !self.kept.password.is_empty() && !self.forget;
            let hint = if self.loading.is_some() {
                "Wird aus dem Schlüsselbund gelesen …"
            } else if has {
                "Gespeichert – zum Ändern neu eintragen"
            } else {
                ""
            };
            ui.add_sized(vec2(w, CTL_H), dlgkit::edit(&mut self.password).password(true).hint_text(hint));
            if has && self.password.is_empty() && !f.secret_needed && btn(ui, "Gespeichertes Passwort vergessen", 0.0, 0) {
                self.forget = true;
            }
            para(ui, "Wird im Schlüsselbund des Systems gespeichert, nicht in den SolidWork-Einstellungen.", LABEL);
        }
        // the risks of what is typed so far
        let t = split_secrets(&self.cam.address);
        let mut now = Cam { address: t.address, ..self.cam.clone() };
        if let (Some(u), true) = (t.user, f.user.is_some()) {
            now.user = u;
        }
        let mut s = self.secret();
        if let Some(p) = t.password {
            s.password = p;
        }
        let open = if self.cam.adapter == AdapterId::Usb || now.address.is_empty() || self.loading.is_some() { vec![] } else { risks(&now, &s) };
        for r in open {
            egui::Frame::NONE.fill(Color32::from_rgb(255, 246, 226)).stroke(Stroke::new(1.0_f32, Color32::from_rgb(232, 196, 120))).inner_margin(8.0).show(ui, |ui| {
                ui.set_width(w - 18.0);
                para(ui, r.text(), WARN);
                if r == Risk::Plain && self.cam.adapter == AdapterId::Generic {
                    let other = if self.cam.method == Method::Rtsp { "rtsps://" } else { "https://" };
                    para(ui, &format!("Bietet das Gerät {other} an, besser diese Adresse eintragen."), WARN);
                }
                let mut on = self.cam.accepted.contains(&r);
                let label = if r == Risk::Plain { "Unverschlüsselt verbinden, ich vertraue diesem Netzwerk" } else { "Trotzdem mit diesem Zugang verbinden" };
                if chk(ui, &mut on, label, true) {
                    self.cam.accepted.retain(|x| *x != r);
                    if on {
                        self.cam.accepted.push(r);
                    }
                    self.error = None;
                }
            });
        }
    }

    fn usb(&mut self, ui: &mut egui::Ui, w: f32) {
        if matches!(self.devices, Test::No) {
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(usb::list());
                ctx.request_repaint();
            });
            self.devices = Test::Runs(rx);
        }
        let mut again = false;
        lbl(ui, "Kamera");
        match &self.devices {
            Test::Done(Ok(list)) => {
                if list.iter().all(|d| d.id != self.cam.address) && !self.edit {
                    self.cam.address = list.first().map(|d| d.id.clone()).unwrap_or_default();
                }
                let mut names: Vec<&str> = list.iter().map(|d| d.name.as_str()).collect();
                let mut k = list.iter().position(|d| d.id == self.cam.address);
                if k.is_none() {
                    names.push(if list.is_empty() { "Keine USB-Kamera angeschlossen" } else { "Nicht angeschlossen" });
                }
                ui.horizontal(|ui| {
                    let mut sel = k.unwrap_or(names.len() - 1);
                    if combo(ui, "cam_usb", w - 160.0, &mut sel, &names, !list.is_empty(), Some(Icon::MachineCam)) && sel < list.len() {
                        self.cam.address = list[sel].id.clone();
                        (self.cam.width, self.cam.height, self.cam.rate) = (0, 0, 0);
                        k = Some(sel);
                    }
                    again = btn(ui, "Neu suchen", 150.0, 0);
                });
                let modes = k.and_then(|k| list.get(k)).map(|d| d.modes.clone()).unwrap_or_default();
                if !modes.is_empty() {
                    let mut size = vec!["Vorgabe der Kamera".to_string()];
                    size.extend(modes.iter().map(|m| format!("{} × {}  (bis {} Bilder/s)", m.w, m.h, m.fps)));
                    let mut k = modes.iter().position(|m| (m.w, m.h) == (self.cam.width, self.cam.height)).map_or(0, |k| k + 1);
                    lbl(ui, "Auflösung");
                    if combo(ui, "cam_usb_size", w, &mut k, &size.iter().map(String::as_str).collect::<Vec<_>>(), true, None) {
                        (self.cam.width, self.cam.height) = if k == 0 { (0, 0) } else { (modes[k - 1].w, modes[k - 1].h) };
                        self.cam.rate = 0;
                    }
                    if k > 0 {
                        let rates: Vec<u32> = [0, 5, 10, 15, 24, 25, 30, 60].into_iter().filter(|r| *r == 0 || *r <= modes[k - 1].fps).collect();
                        let names: Vec<String> = rates.iter().map(|r| if *r == 0 { "So viele wie möglich".into() } else { format!("{r} Bilder/s") }).collect();
                        let mut k = rates.iter().position(|r| *r == self.cam.rate).unwrap_or(0);
                        lbl(ui, "Bildrate");
                        if combo(ui, "cam_usb_rate", w, &mut k, &names.iter().map(String::as_str).collect::<Vec<_>>(), true, None) {
                            self.cam.rate = rates[k];
                        }
                    }
                }
            }
            Test::Done(Err(f)) => {
                para(ui, &f.text(), BAD);
                again = btn(ui, "Neu suchen", 150.0, 0);
            }
            _ => {
                ui.spinner();
            }
        }
        if again {
            self.devices = Test::No;
        }
    }

    /// The result of one test with what the user can do about it. Returns what they agreed to.
    fn result<T>(ui: &mut egui::Ui, t: &Test<T>, good: impl Fn(&T) -> String) -> Option<Fault> {
        match t {
            Test::No => para(ui, "Noch nicht geprüft.", LABEL),
            Test::Skipped => para(ui, "Nicht geprüft, weil die Maschine nicht antwortet.", LABEL),
            Test::Runs(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    para(ui, "Wird geprüft …", LABEL);
                });
            }
            Test::Done(Ok(v)) => para(ui, &format!("✔ {}", good(v)), GOOD),
            Test::Done(Err(f)) => {
                para(ui, &format!("{}: {}", f.state().name(), f.text()), BAD);
                let agree = match f {
                    Fault::Cert { .. } => "Fingerabdruck geprüft, diesem Gerät vertrauen",
                    Fault::OtherHost(_) => "Diesen Rechner als Kamera zulassen",
                    _ => return None,
                };
                if btn(ui, agree, 0.0, 0) {
                    return Some(f.clone());
                }
            }
        }
        None
    }

    fn tests(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let busy = self.machine.runs() || self.stream.runs();
        let (mut m, mut s) = (false, false);
        let mut agreed = None;
        ui.horizontal(|ui| {
            lbl_bold(ui, if self.cam.adapter == AdapterId::Generic { "Gerät" } else { "Maschine" });
            m = btn(ui, "Verbindung testen", 160.0, if busy { 2 } else { 0 });
        });
        agreed = agreed.or(Self::result(ui, &self.machine, |t| t.clone()));
        ui.add_space(6.0);
        dlgkit::hline(ui);
        ui.horizontal(|ui| {
            lbl_bold(ui, "Kamerabild");
            s = btn(ui, "Livestream testen", 160.0, if busy { 2 } else { 0 });
        });
        agreed = agreed.or(Self::result(ui, &self.stream, |r| r.text.clone()));
        match agreed {
            Some(Fault::Cert { sha256, .. }) => {
                self.cam.cert = sha256;
                (m, s) = (true, true);
            }
            Some(Fault::OtherHost(h)) => {
                self.cam.other_host = h;
                s = true;
            }
            _ => {}
        }
        if let Test::Done(Ok(r)) = &self.stream {
            if r.cameras.len() > 1 {
                let list: Vec<&str> = r.cameras.iter().map(String::as_str).collect();
                let mut k = list.iter().position(|n| *n == self.cam.pick).unwrap_or(0);
                lbl(ui, "Kamera der Maschine");
                if combo(ui, "cam_pick", 320.0, &mut k, &list, true, Some(Icon::MachineCam)) {
                    self.cam.pick = r.cameras[k].clone();
                    s = true;
                }
            }
        }
        if (m || s) && !busy {
            self.test(&ctx, m, s);
        }
        self.preview(ui, 210.0);
        if !self.cam.cert.is_empty() {
            para(ui, &format!("Vertrautes Zertifikat (SHA-256): {}", short_print(&self.cam.cert)), LABEL);
        }
    }

    /// The picture of the test, turned as chosen.
    fn preview(&mut self, ui: &mut egui::Ui, h: f32) {
        let Test::Done(Ok(r)) = &self.stream else { return };
        let want = (self.cam.turn, self.cam.flip_h, self.cam.flip_v);
        if self.shot.is_none() || self.shot_as != want {
            let p = r.picture.clone().shrunk(960).oriented(want.0, want.1, want.2);
            let img = egui::ColorImage::from_rgba_unmultiplied([p.w, p.h], &p.rgba);
            self.shot = Some(ui.ctx().load_texture("kamera-test", img, egui::TextureOptions::LINEAR));
            self.shot_as = want;
        }
        if let Some(t) = &self.shot {
            let s = t.size_vec2();
            let k = (h / s.y).min((W - 20.0) / s.x);
            let (r, _) = ui.allocate_exact_size(s * k, Sense::hover());
            egui::Image::new(t).paint_at(ui, r);
            ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0_f32, dlgkit::LINE), StrokeKind::Inside);
        }
    }

    fn name(&mut self, ui: &mut egui::Ui) {
        let half = (W - 32.0) * 0.5;
        ui.horizontal(|ui| {
            for (l, t) in [("Maschine", &mut self.cam.machine), ("Kamera", &mut self.cam.name)] {
                ui.vertical(|ui| {
                    ui.set_width(half);
                    lbl(ui, l);
                    dlgkit::field(ui, t, half, true);
                });
            }
        });
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(half);
                lbl(ui, "Bilder je Sekunde, höchstens");
                const RATES: [u32; 7] = [0, 1, 2, 5, 10, 15, 25];
                let mut k = RATES.iter().position(|r| *r == self.cam.max_fps).unwrap_or(0);
                if combo(ui, "cam_fps", half, &mut k, &["Alle, die die Kamera sendet", "1", "2", "5", "10", "15", "25"], true, None) {
                    self.cam.max_fps = RATES[k];
                }
            });
            ui.vertical(|ui| {
                ui.set_width(half);
                lbl(ui, "Bild drehen");
                let mut k = (self.cam.turn % 4) as usize;
                if combo(ui, "cam_turn", half, &mut k, &["Nicht drehen", "90° nach rechts", "180°", "90° nach links"], true, None) {
                    self.cam.turn = k as u8;
                }
            });
        });
        ui.horizontal(|ui| {
            chk(ui, &mut self.cam.flip_h, "Links und rechts tauschen", true);
            chk(ui, &mut self.cam.flip_v, "Oben und unten tauschen", true);
        });
        if self.cam.adapter != AdapterId::Usb {
            para(ui, "Die Auflösung stellt man bei Netzwerkkameras am Gerät ein; viele bieten dafür eine zweite Adresse mit kleinerem Bild.", LABEL);
        }
        if !self.works() {
            para(ui, "Das Kamerabild wurde nicht erfolgreich geprüft. Die Kamera wird trotzdem gespeichert, SolidWork versucht es beim Öffnen des Fensters erneut.", WARN);
        }
        self.preview(ui, 170.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generic(address: &str) -> Wizard {
        let mut w = Wizard::new();
        w.choose(AdapterId::Generic);
        w.cam.address = address.into();
        w
    }

    #[test]
    fn secrets_leave_the_address_before_anything_is_saved() {
        let mut w = generic("https://ich:Kq7-Lang9@10.0.0.5/v?pwd=T0ken");
        assert!(w.settle(), "{:?}", w.error);
        assert_eq!((w.cam.address.as_str(), w.cam.user.as_str()), ("https://10.0.0.5/v?pwd={geheim}", "ich"));
        w.cam.name = "K".into();
        let End::Save(c, s, true) = w.save() else { panic!() };
        assert_eq!((s.password.as_str(), s.query["pwd"].as_str()), ("Kq7-Lang9", "T0ken"));
        let json = serde_json::to_string(&*c).unwrap();
        assert!(!json.contains("Kq7") && !json.contains("T0ken"));
    }

    #[test]
    fn risks_have_to_be_confirmed_and_belong_to_the_address() {
        let mut w = generic("http://10.0.0.5/v");
        assert!(!w.settle() && w.error.is_some());
        w.cam.accepted = vec![Risk::Plain];
        assert!(w.settle());
        w.cam.cert = "ab".into();
        w.cam.address = "https://10.0.0.6/v".into();
        assert!(w.settle() && w.cam.cert.is_empty());
        // agreed to, but no longer needed
        w.cam.name = "K".into();
        let End::Save(c, ..) = w.save() else { panic!() };
        assert!(c.accepted.is_empty());
    }

    #[test]
    fn a_saved_password_stays_unless_changed_or_forgotten() {
        let mut w = generic("https://10.0.0.5/v");
        (w.edit, w.forget) = (true, false);
        w.kept.password = "alt-Alt1".into();
        w.cam.name = "K".into();
        assert!(matches!(w.save(), End::Save(_, s, false) if s.password == "alt-Alt1"));
        w.password = "neu-Neu2".into();
        assert!(matches!(w.save(), End::Save(_, s, true) if s.password == "neu-Neu2"));
        w.password.clear();
        w.forget = true;
        assert!(matches!(w.save(), End::Save(_, s, true) if s.is_empty()));
        // another device never gets the password of the old one
        w.forget = false;
        w.choose(AdapterId::Moonraker);
        assert!(w.secret().is_empty());
    }
}
