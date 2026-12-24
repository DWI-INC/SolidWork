//! The dialogs of a session: start, join, invite, manage, locks and recovered work.

use super::super::dlgkit::{btn, check, combo, edit, error, field, footer, hline, lbl, lbl_bold, lbl_dim, tabs, Dlg};
use super::super::ribbon::theme::*;
use super::*;
use crate::collab::auth::Code;
use crate::collab::client;
use crate::collab::server::stamp;
use eframe::egui::{self, vec2, Color32, RichText, Sense, Stroke};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::channel;

#[derive(Default)]
pub struct Form {
    pub start: Option<Start>,
    pub join: Option<Join>,
    pub invite: Option<Invite>,
    pub manage: Option<Manage>,
    pub role: Option<Role>,
    pub grant: Option<Grant>,
    pub area: Option<Area>,
}

pub struct Start {
    name: String,
    password: String,
    approval: bool,
    max: f64,
    strict: bool,
    voice: bool,
    role: usize,
    checkpoint: usize,
    saved: Option<Receiver<Vec<Saved>>>,
    tab: usize,
    sel: Option<usize>,
}

pub struct Join {
    tab: usize,
    code: String,
    addr: String,
    password: String,
    sel: Option<String>,
    error: Option<String>,
    /// sessions at a typed address
    list: Option<Receiver<Result<(SocketAddr, Vec<Info>), String>>>,
    at: Option<(SocketAddr, Vec<Info>)>,
}

pub struct Invite {
    role: usize,
    minutes: usize,
    uses: usize,
    direct: bool,
    req: Option<u64>,
    code: Option<(String, String, u64)>,
    error: Option<String>,
}

pub struct Manage {
    tab: usize,
    stats: Option<Box<Stats>>,
    req: Option<u64>,
    lines: Vec<String>,
    lines_req: Option<u64>,
    lines_tab: usize,
    asked: Instant,
    password: String,
    info: String,
    acts: Vec<u64>,
}

pub fn row<R>(ui: &mut egui::Ui, label: &str, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(150.0, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(150.0);
            lbl(ui, label);
        });
        f(ui)
    })
    .inner
}

pub fn note(ui: &mut egui::Ui, t: &str) {
    ui.add(egui::Label::new(RichText::new(t).size(12.5).color(LABEL)).wrap());
}

/// Text that can be clicked, recognisable as such in every design.
pub fn link(ui: &mut egui::Ui, t: impl Into<RichText>) -> egui::Response {
    ui.add(egui::Link::new(t.into().color(Color32::from_rgb(20, 100, 210))))
}

/// A filled circle with initials.
pub fn avatar(ui: &mut egui::Ui, p: &Person, on: bool, size: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    paint_avatar(ui.painter(), r.center(), p, on, size);
    resp.on_hover_text(&p.name)
}

pub fn paint_avatar(q: &egui::Painter, at: egui::Pos2, p: &Person, on: bool, size: f32) {
    let c = overlay::rgb(p.color).gamma_multiply(if on { 1.0 } else { 0.4 });
    q.circle_filled(at, size * 0.5, c);
    q.text(at, egui::Align2::CENTER_CENTER, p.initials(), egui::FontId::proportional(size * 0.42), overlay::on(c));
}

pub fn colors(ui: &mut egui::Ui, cur: &mut [u8; 3]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for c in COLORS {
            let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
            ui.painter().circle_filled(r.center(), 7.5, overlay::rgb(c));
            if *cur == c {
                ui.painter().circle_stroke(r.center(), 9.5, Stroke::new(1.6_f32, TEXT));
            }
            if resp.clicked() {
                *cur = c;
            }
        }
    });
}

fn login_name() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
}

/// The sentence shown before somebody answers a call to the network.
const LOCAL: &str = "Alles läuft im eigenen Netzwerk, verschlüsselt und ohne Internet, Cloud oder Konto.";

impl App {
    pub fn collab_start_dialog(&mut self) {
        if self.collab.on() || self.collab.starting.is_some() {
            self.collab.show = true;
            return;
        }
        if self.collab.name.is_empty() {
            self.collab.name = if self.collab.prefs.name.is_empty() { login_name() } else { self.collab.prefs.name.clone() };
        }
        let name = if self.creo.home { String::new() } else { self.asm.as_ref().map_or(&self.data.name, |a| &a.data.name).clone() };
        self.collab.start_error = None;
        self.collab.form.start = Some(Start { name, password: String::new(), approval: true, max: 12.0, strict: true, voice: true, role: roles::default_roles().iter().filter(|r| r.id != roles::HOST).position(|r| r.id == "engineer").unwrap_or(0), checkpoint: 2, saved: None, tab: 0, sel: None });
    }

    pub fn collab_join_dialog(&mut self) {
        if self.collab.on() {
            self.collab.show = true;
            return;
        }
        if self.collab.name.is_empty() {
            self.collab.name = if self.collab.prefs.name.is_empty() { login_name() } else { self.collab.prefs.name.clone() };
        }
        self.collab.join_error = None;
        let mut j = Join { tab: 0, code: String::new(), addr: String::new(), password: String::new(), sel: None, error: None, list: None, at: None };
        if self.collab.browser.is_none() {
            match Browser::new(self.collab.wake()) {
                Ok(b) => self.collab.browser = Some(b),
                Err(e) => {
                    j.error = Some(format!("Die Suche im Netzwerk geht nicht ({e}). Mit Einladungscode oder Adresse klappt es trotzdem."));
                    j.tab = 1;
                }
            }
        }
        self.collab.form.join = Some(j);
    }

    pub fn collab_invite_dialog(&mut self) {
        self.collab.form.invite = Some(Invite { role: 0, minutes: 1, uses: 0, direct: true, req: None, code: None, error: None });
    }
    pub fn collab_manage_dialog(&mut self) {
        self.collab.form.manage = Some(Manage { tab: 0, stats: None, req: None, lines: vec![], lines_req: None, lines_tab: 0, asked: Instant::now(), password: String::new(), info: String::new(), acts: vec![] });
    }

    fn collab_keep_name(&mut self) {
        self.collab.name = self.collab.name.trim().chars().take(60).collect();
        self.collab.prefs.name = self.collab.name.clone();
    }

    /// Asks before a session replaces what is open.
    fn collab_enter(&mut self, then: impl FnOnce(&mut App) + 'static) {
        self.discard_then(then);
    }

    /// Everything of the session that floats over the window.
    pub fn collab_windows(&mut self, ctx: &egui::Context) {
        self.collab_start_ui(ctx);
        self.collab_join_ui(ctx);
        self.collab_invite_ui(ctx);
        self.collab_manage_ui(ctx);
        self.collab_rights_ui(ctx);
        self.collab_lock_ui(ctx);
        self.collab_work_windows(ctx);
        self.collab_toasts(ctx);
    }

    fn collab_start_ui(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.collab.form.start.take() else { return };
        let mut go = None;
        let busy = self.collab.starting.is_some();
        let model = !self.creo.home;
        let open = Dlg::new("collab_start", "Zusammenarbeit starten").width(470.0).show(ctx, |ui| {
            tabs(ui, &mut f.tab, &["Offenes Projekt teilen", "Frühere Sitzung fortsetzen"], 2);
            ui.add_space(6.0);
            row(ui, "Dein Name", |ui| field(ui, &mut self.collab.name, 290.0, true));
            row(ui, "Deine Farbe", |ui| colors(ui, &mut self.collab.prefs.color));
            if f.tab == 0 {
                hline(ui);
                if !model {
                    note(ui, "Zuerst ein Teil oder eine Baugruppe öffnen. Geteilt wird, was gerade geöffnet ist, mit seiner Zeichnung.");
                }
                row(ui, "Name der Sitzung", |ui| field(ui, &mut f.name, 290.0, true));
                row(ui, "Passwort", |ui| ui.add_sized(vec2(290.0, 28.0), edit(&mut f.password).password(true).hint_text("leer: jeder kann anfragen")));
                let roles: Vec<String> = roles::default_roles().into_iter().filter(|r| r.id != roles::HOST).map(|r| r.name).collect();
                let names: Vec<&str> = roles.iter().map(String::as_str).collect();
                row(ui, "Rolle neuer Teilnehmer", |ui| combo(ui, "cs_role", 290.0, &mut f.role, &names, true, None));
                row(ui, "Höchstens", |ui| {
                    ui.add_sized(vec2(70.0, 28.0), egui::DragValue::new(&mut f.max).range(2.0..=40.0).fixed_decimals(0));
                    lbl(ui, "Teilnehmer");
                });
                row(ui, "Automatisch sichern", |ui| combo(ui, "cs_cp", 290.0, &mut f.checkpoint, &["nie", "alle 10 Minuten", "alle 30 Minuten", "jede Stunde"], true, None));
                check(ui, &mut f.approval, "Wer beitritt, wartet auf meine Zustimmung");
                if !f.approval && f.password.is_empty() {
                    error(ui, "Ohne Passwort und Zustimmung kommt jeder im Netzwerk herein.");
                }
                check(ui, &mut f.voice, "Sprache erlauben");
                check(ui, &mut f.strict, "Änderungen ablehnen, wenn ein KE dadurch fehlschlägt");
                check(ui, &mut self.collab.prefs.announce, "Im lokalen Netzwerk anzeigen");
                row(ui, "Port", |ui| {
                    ui.add_sized(vec2(70.0, 28.0), egui::DragValue::new(&mut self.collab.prefs.port).range(1024..=65535).speed(0.2)).on_hover_text("Nur ändern, wenn der Port schon belegt ist oder die Firewall einen anderen freigibt.");
                    if self.collab.prefs.port != PORT && link(ui, "zurücksetzen").clicked() {
                        self.collab.prefs.port = PORT;
                    }
                });
                note(ui, LOCAL);
                if cfg!(any(target_os = "macos", target_os = "windows")) {
                    note(ui, "Fragt das System beim ersten Mal, ob SolidWork eingehende Verbindungen annehmen darf, bitte erlauben: Sonst erreicht dich niemand.");
                }
            } else {
                hline(ui);
                if f.saved.is_none() {
                    let (tx, rx) = channel();
                    f.saved = Some(rx);
                    self.collab.saved.clear();
                    let _ = std::thread::Builder::new().name("collab-saved".into()).spawn(move || {
                        let l = crate::collab::home().map(|h| crate::collab::server::saved(&h.join("sessions"))).unwrap_or_default();
                        let _ = tx.send(l);
                    });
                }
                if let Some(l) = f.saved.as_ref().and_then(|r| r.try_recv().ok()) {
                    self.collab.saved = l;
                }
                egui::ScrollArea::vertical().max_height(220.0).min_scrolled_height(120.0).show(ui, |ui| {
                    if self.collab.saved.is_empty() {
                        lbl_dim(ui, "Auf diesem Rechner ist keine Sitzung gespeichert.");
                    }
                    for (i, s) in self.collab.saved.iter().enumerate() {
                        let t = format!("{}  ·  {}\nzuletzt {}{}", s.name, s.project, stamp(s.time), if s.ended { "" } else { "  ·  nicht beendet" });
                        if ui.selectable_label(f.sel == Some(i), RichText::new(t).size(13.0)).clicked() {
                            f.sel = Some(i);
                        }
                    }
                });
            }
            if let Some(e) = &self.collab.start_error {
                error(ui, e);
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    lbl(ui, "Die Sitzung wird vorbereitet …");
                });
            }
            let named = !self.collab.name.trim().is_empty() && !busy;
            let pass = f.password.is_empty() || f.password.chars().count() >= 6;
            if !pass {
                error(ui, "Das Passwort braucht mindestens sechs Zeichen.");
            }
            let hit = if f.tab == 0 {
                footer(ui, &[], &[("Starten", named && model && pass && !f.name.trim().is_empty()), ("Abbrechen", true)])
            } else {
                footer(ui, &[], &[("Fortsetzen", named && f.sel.is_some()), ("Abbrechen", true)])
            };
            go = hit;
        });
        match go {
            Some("Starten") => {
                self.collab_keep_name();
                let role = roles::default_roles().into_iter().filter(|r| r.id != roles::HOST).nth(f.role).map(|r| r.id).unwrap_or_else(|| roles::GUEST.into());
                let (name, pw) = (f.name.trim().to_string(), (!f.password.is_empty()).then(|| f.password.clone()));
                let (approval, max, strict, voice, cp) = (f.approval, f.max as usize, f.strict, f.voice, [0, 10, 30, 60][f.checkpoint.min(3)]);
                self.collab_host(&name, pw, move |s| {
                    (s.default_role, s.approval, s.max_people, s.strict, s.voice, s.checkpoint_min) = (role, approval, max, strict, voice, cp);
                });
                self.collab.form.start = Some(f);
                return;
            }
            Some("Fortsetzen") => {
                if let Some(d) = f.sel.and_then(|i| self.collab.saved.get(i)).map(|s| s.dir.clone()) {
                    self.collab_keep_name();
                    self.collab_enter(move |app| app.collab_resume(d));
                }
                self.collab.form.start = Some(f);
                return;
            }
            Some(_) => return,
            None => {}
        }
        if open && !self.collab.on() {
            self.collab.form.start = Some(f);
        }
    }

    fn collab_join_ui(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.collab.form.join.take() else {
            return;
        };
        if self.collab.on() {
            // the search ends as soon as one is in
            self.collab.browser = None;
            return;
        }
        let found = self.collab.browser.as_ref().map(|b| b.list()).unwrap_or_default();
        let cards = if f.tab == 3 { live::cards() } else { vec![] };
        let mut goal: Option<Goal> = None;
        let mut card = None;
        let mut hit = None;
        if let Some(r) = f.list.as_ref().and_then(|r| r.try_recv().ok()) {
            f.list = None;
            match r {
                Ok(l) if l.1.is_empty() => f.error = Some("An dieser Adresse läuft keine Sitzung.".into()),
                Ok(l) => {
                    f.sel = (l.1.len() == 1).then(|| l.1[0].id.clone());
                    f.at = Some(l);
                }
                Err(e) => f.error = Some(e),
            }
        }
        let open = Dlg::new("collab_join", "An Zusammenarbeit teilnehmen").width(490.0).show(ctx, |ui| {
            let before = f.tab;
            tabs(ui, &mut f.tab, &["Im Netzwerk", "Einladungscode", "Adresse", "Frühere"], 4);
            if before != f.tab {
                (f.error, f.sel) = (None, None);
            }
            ui.add_space(6.0);
            if f.tab != 3 {
                row(ui, "Dein Name", |ui| field(ui, &mut self.collab.name, 310.0, true));
                row(ui, "Deine Farbe", |ui| colors(ui, &mut self.collab.prefs.color));
                row(ui, "Team", |ui| ui.add_sized(vec2(310.0, 28.0), edit(&mut self.collab.prefs.team).hint_text("freiwillig")));
                hline(ui);
            }
            let mut need_pw = false;
            match f.tab {
                0 => {
                    egui::ScrollArea::vertical().max_height(180.0).min_scrolled_height(90.0).show(ui, |ui| {
                        if found.is_empty() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                lbl_dim(ui, "Suche nach Sitzungen im lokalen Netzwerk …");
                            });
                        }
                        for s in &found {
                            let t = format!("{}  ·  {}\n{}{}", s.name, s.project, s.addrs.first().map(|a| a.to_string()).unwrap_or_default(), if s.password { "  ·  mit Passwort" } else { "  ·  mit Zustimmung des Hosts" });
                            if ui.selectable_label(f.sel.as_ref() == Some(&s.id), RichText::new(t).size(13.0)).clicked() {
                                f.sel = Some(s.id.clone());
                            }
                        }
                    });
                    need_pw = found.iter().any(|s| Some(&s.id) == f.sel.as_ref() && s.password);
                }
                1 => {
                    row(ui, "Einladungscode", |ui| ui.add_sized(vec2(310.0, 28.0), edit(&mut f.code).hint_text("SW-… oder XXXX-XXXX-…")));
                    note(ui, "Der lange Code (SW-…) enthält auch die Adresse des Hosts. Beim kurzen wird der Host im Netzwerk gesucht oder unten angegeben.");
                    row(ui, "Adresse des Hosts", |ui| ui.add_sized(vec2(310.0, 28.0), edit(&mut f.addr).hint_text("nur beim kurzen Code, z. B. 192.168.1.20")));
                }
                2 => {
                    row(ui, "Adresse", |ui| {
                        if ui.add_sized(vec2(230.0, 28.0), edit(&mut f.addr).hint_text(format!("192.168.1.20 oder …:{PORT}"))).changed() {
                            f.at = None;
                        }
                        if btn(ui, "Suchen", 70.0, if f.addr.trim().is_empty() || f.list.is_some() { 2 } else { 0 }) {
                            f.error = None;
                            let (tx, rx) = channel();
                            let (a, wake) = (f.addr.clone(), self.collab.wake());
                            f.list = Some(rx);
                            let _ = std::thread::Builder::new().name("collab-list".into()).spawn(move || {
                                let r = resolve(&a).and_then(|a| client::list(a[0]).map(|l| (a[0], l)));
                                let _ = tx.send(r);
                                wake();
                            });
                        }
                    });
                    if f.list.is_some() {
                        ui.spinner();
                    }
                    if let Some((_, l)) = &f.at {
                        for s in l {
                            let t = format!("{}  ·  {}  ·  {} von {} Teilnehmern", s.name, s.project, s.people, s.max);
                            if ui.selectable_label(f.sel.as_ref() == Some(&s.id), RichText::new(t).size(13.0)).clicked() {
                                f.sel = Some(s.id.clone());
                            }
                            need_pw |= f.sel.as_ref() == Some(&s.id) && s.password;
                        }
                    }
                }
                _ => {
                    egui::ScrollArea::vertical().max_height(220.0).min_scrolled_height(120.0).show(ui, |ui| {
                        if cards.is_empty() {
                            lbl_dim(ui, "Du warst noch in keiner Sitzung.");
                        }
                        for c in &cards {
                            let key = format!("{}-{}", c.sid, c.me);
                            let t = format!("{}  ·  {}\nals {}, zuletzt {}", c.session, c.project, c.name, stamp(c.time));
                            if ui.selectable_label(f.sel.as_ref() == Some(&key), RichText::new(t).size(13.0)).clicked() {
                                f.sel = Some(key);
                            }
                        }
                    });
                    note(ui, "Du kommst als dieselbe Person zurück, mit deinen Rechten und nicht bestätigten Änderungen.");
                }
            }
            if need_pw {
                row(ui, "Passwort", |ui| ui.add_sized(vec2(310.0, 28.0), edit(&mut f.password).password(true)));
            }
            if let Some(e) = f.error.as_ref().or(self.collab.join_error.as_ref()) {
                error(ui, e);
            }
            let ready = match f.tab {
                1 => !f.code.trim().is_empty(),
                _ => f.sel.is_some() && (!need_pw || !f.password.is_empty()),
            } && (f.tab == 3 || !self.collab.name.trim().is_empty());
            hit = footer(ui, &[], &[("Beitreten", ready), ("Abbrechen", true)]);
            if hit == Some("Beitreten") {
                let login = if need_pw { Login::Password(f.password.clone()) } else { Login::Open };
                let base = Goal { addrs: vec![], print: None, session: f.sel.clone(), login, name: self.collab.name.trim().into(), color: Some(self.collab.prefs.color), team: self.collab.prefs.team.trim().into() };
                match f.tab {
                    0 => goal = found.iter().find(|s| Some(&s.id) == f.sel.as_ref()).map(|s| Goal { addrs: s.addrs.clone(), print: Some(s.print.clone()), ..base }),
                    1 => match Code::parse(&f.code) {
                        Ok(c) => {
                            let mut a: Vec<SocketAddr> = c.addrs();
                            let mut print = c.print.map(|p| p.to_vec());
                            let mut bad = None;
                            if a.is_empty() && !f.addr.trim().is_empty() {
                                match resolve(&f.addr) {
                                    Ok(l) => a = l,
                                    Err(e) => bad = Some(e),
                                }
                            }
                            if a.is_empty() && bad.is_none() {
                                // the short code does not say whose session it is: the only one there is
                                match &found[..] {
                                    [s] => (a, print) = (s.addrs.clone(), Some(s.print.clone())),
                                    [] => bad = Some("Kein Host gefunden. Bitte die Adresse angeben.".into()),
                                    _ => bad = Some("Im Netzwerk laufen mehrere Sitzungen. Bitte die Adresse des Hosts angeben.".into()),
                                }
                            }
                            f.error = bad;
                            if f.error.is_none() {
                                goal = Some(Goal { addrs: a, print, session: None, login: Login::Invite { id: c.id, secret: c.secret }, ..base });
                            }
                        }
                        Err(e) => f.error = Some(e),
                    },
                    2 => goal = f.at.as_ref().map(|(a, _)| Goal { addrs: vec![*a], ..base }),
                    _ => card = cards.iter().find(|c| Some(format!("{}-{}", c.sid, c.me)) == f.sel).cloned(),
                }
            }
        });
        if let Some(c) = card {
            self.collab_enter(move |app| app.collab_rejoin(&c));
        } else if let Some(g) = goal {
            self.collab_keep_name();
            self.collab_enter(move |app| app.collab_join(g));
        } else if !open || hit == Some("Abbrechen") {
            self.collab.browser = None;
            return;
        }
        self.collab.form.join = Some(f);
    }

    fn collab_invite_ui(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.collab.form.invite.take() else { return };
        let Some(l) = &mut self.collab.live else { return };
        let mine = l.person(&l.me).and_then(|p| roles::one::<Role>(&l.rep.view, "role", &p.role)).map_or(0, |r| r.rank);
        let list: Vec<Role> = l.lists.roles.iter().filter(|r| r.id != roles::HOST && r.rank < mine).cloned().collect();
        if f.role >= list.len() {
            f.role = 0;
        }
        if f.req.is_none() && f.code.is_none() && f.error.is_none() && f.role == 0 {
            let d = l.session().map(|s| s.default_role).unwrap_or_default();
            f.role = list.iter().position(|r| r.id == d).unwrap_or(0);
        }
        if let Some(r) = f.req.and_then(|r| l.replies.remove(&r)) {
            f.req = None;
            match r {
                Reply::Invite { short, long, until } => f.code = Some((short, long, until)),
                Reply::Error(e) => f.error = Some(e),
                _ => {}
            }
        }
        let mut copy = None;
        let mut hit = None;
        let mut make = false;
        let open = Dlg::new("collab_invite", "Teilnehmer einladen").width(460.0).show(ctx, |ui| {
            let names: Vec<&str> = list.iter().map(|r| r.name.as_str()).collect();
            row(ui, "Rolle", |ui| combo(ui, "ci_role", 280.0, &mut f.role, &names, true, None));
            row(ui, "Gültig", |ui| combo(ui, "ci_min", 280.0, &mut f.minutes, &["10 Minuten", "1 Stunde", "8 Stunden", "7 Tage"], true, None));
            row(ui, "Für", |ui| combo(ui, "ci_uses", 280.0, &mut f.uses, &["eine Person", "5 Personen", "beliebig viele"], true, None));
            check(ui, &mut f.direct, "Ohne Rückfrage einlassen");
            if let Some((short, long, until)) = &f.code {
                hline(ui);
                ui.horizontal(|ui| {
                    qr(ui, long, 168.0);
                    ui.vertical(|ui| {
                        lbl(ui, "Kurzer Code");
                        lbl_bold(ui, short);
                        if btn(ui, "Kurzen Code kopieren", 0.0, 0) {
                            copy = Some(short.clone());
                        }
                        ui.add_space(4.0);
                        lbl(ui, "Langer Code mit Adresse des Hosts");
                        if btn(ui, "Langen Code kopieren", 0.0, 0) {
                            copy = Some(long.clone());
                        }
                        note(ui, &format!("Gültig bis {}", stamp(*until)));
                    });
                });
            }
            if let Some(e) = &f.error {
                error(ui, e);
            }
            hit = footer(ui, &[], &[(if f.code.is_some() { "Neuer Code" } else { "Code erstellen" }, f.req.is_none() && !list.is_empty()), ("Schließen", true)]);
            make = matches!(hit, Some("Neuer Code" | "Code erstellen"));
        });
        if make {
            f.error = None;
            f.code = None;
            let cmd = Admin::Invite { role: list[f.role].id.clone(), minutes: [10, 60, 480, 10080][f.minutes.min(3)], uses: [1, 5, u32::MAX][f.uses.min(2)], direct: f.direct };
            f.req = Some(l.ask(|req| Up::Admin { req, cmd }));
        }
        if let Some(c) = copy {
            ctx.copy_text(c);
            self.say("Code kopiert.", MsgKind::Success);
        }
        if open && hit != Some("Schließen") {
            self.collab.form.invite = Some(f);
        }
    }

    fn collab_manage_ui(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.collab.form.manage.take() else { return };
        let Some(mut l) = self.collab.live.take() else { return };
        let boss = l.may(roles::Perm::ManageSession, None);
        for r in std::mem::take(&mut f.acts) {
            match l.replies.remove(&r) {
                Some(Reply::Ok(t)) if !t.is_empty() => f.info = t,
                Some(Reply::Error(e)) => f.info = e,
                Some(_) => {}
                None => f.acts.push(r),
            }
        }
        if let Some(Reply::Stats(s)) = f.req.and_then(|r| l.replies.remove(&r)) {
            (f.stats, f.req) = (Some(s), None);
        }
        if let Some(Reply::Lines(t)) = f.lines_req.and_then(|r| l.replies.remove(&r)) {
            (f.lines, f.lines_req) = (t, None);
        }
        if boss && l.online() && f.req.is_none() && (f.stats.is_none() || f.asked.elapsed() > Duration::from_secs(2)) {
            f.asked = Instant::now();
            f.req = Some(l.ask(|req| Up::Admin { req, cmd: Admin::Stats }));
        }
        let mut cmd = None;
        let mut end = false;
        let mut give: Option<Uid> = None;
        let mut set: Option<Session> = None;
        let open = Dlg::new("collab_manage", "Sitzung verwalten").width(560.0).show(ctx, |ui| {
            tabs(ui, &mut f.tab, &["Übersicht", "Einstellungen", "Protokoll"], if boss { 3 } else { 1 });
            ui.add_space(6.0);
            let Some(s) = l.session() else { return };
            match f.tab {
                0 => {
                    row(ui, "Sitzung", |ui| lbl(ui, &s.name));
                    row(ui, "Host", |ui| lbl(ui, &l.name_of(&s.host)));
                    row(ui, "Stand", |ui| lbl(ui, &format!("Revision {} (Eintrag {})", l.rep.rev, l.rep.seq)));
                    if !l.print.is_empty() {
                        let t: String = l.print.iter().take(8).map(|b| format!("{b:02X}")).collect::<Vec<_>>().chunks(2).map(|c| c.concat()).collect::<Vec<_>>().join(" ");
                        row(ui, "Fingerabdruck", |ui| lbl(ui, &t).on_hover_text("Muss bei allen Teilnehmern gleich sein. Ein anderer Wert heißt, dass jemand dazwischen sitzt."));
                    }
                    if let Some(x) = &f.stats {
                        let mb = |b: u64| if b >= 1_000_000_000 { format!("{:.1} GB", b as f64 / 1e9) } else { format!("{:.1} MB", b as f64 / 1e6) }.replace('.', ",");
                        row(ui, "Läuft seit", |ui| lbl(ui, &format!("{} h {:02} min", x.uptime_s / 3600, x.uptime_s / 60 % 60)));
                        row(ui, "Rechner des Hosts", |ui| lbl(ui, &format!("{:.0} % Prozessor, {} Speicher", x.cpu_percent, x.memory_bytes.map_or("?".into(), mb))));
                        row(ui, "Netzwerk", |ui| lbl(ui, &format!("{}/s empfangen, {}/s gesendet", mb(x.in_bytes_s), mb(x.out_bytes_s))));
                        row(ui, "Gespeichert", |ui| lbl(ui, &format!("Protokoll {}, Dateien {}{}", mb(x.journal_bytes), mb(x.blob_bytes), x.free_bytes.map_or(String::new(), |b| format!(", frei {}", mb(b))))));
                        row(ui, "Änderungen", |ui| lbl(ui, &format!("{} in Arbeit, {} abgelehnt, davon {} Konflikte", x.pending, x.rejected, x.conflicts)));
                        row(ui, "Letzte Sicherung", |ui| lbl(ui, &x.last_backup.map_or("noch keine".into(), stamp)));
                        for r in &x.recovered {
                            note(ui, r);
                        }
                        hline(ui);
                        egui::Grid::new("collab_links").num_columns(5).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
                            for h in ["Teilnehmer", "Adresse", "Antwortzeit", "Empfangen", "Gesendet"] {
                                lbl_dim(ui, h);
                            }
                            ui.end_row();
                            for (u, a, rtt, i, o) in &x.links {
                                lbl(ui, &l.name_of(u));
                                lbl(ui, a);
                                lbl(ui, &format!("{rtt} ms"));
                                lbl(ui, &mb(*i));
                                lbl(ui, &mb(*o));
                                ui.end_row();
                            }
                        });
                    }
                }
                1 => {
                    let mut n = s.clone();
                    check(ui, &mut n.paused, "Bearbeitung anhalten (alle können nur noch ansehen und reden)");
                    check(ui, &mut n.chat, "Chat erlaubt");
                    check(ui, &mut n.voice, "Sprache erlaubt");
                    check(ui, &mut n.strict, "Änderungen ablehnen, wenn ein KE dadurch fehlschlägt");
                    check(ui, &mut n.approval, "Neue Teilnehmer brauchen eine Zustimmung");
                    row(ui, "Höchstens", |ui| {
                        ui.add_sized(vec2(70.0, 28.0), egui::DragValue::new(&mut n.max_people).range(2..=40));
                        lbl(ui, "Teilnehmer");
                    });
                    row(ui, "Automatisch sichern", |ui| {
                        ui.add_sized(vec2(70.0, 28.0), egui::DragValue::new(&mut n.checkpoint_min).range(0..=600));
                        lbl(ui, "Minuten (0: nie)");
                    });
                    if n != s {
                        set = Some(n);
                    }
                    hline(ui);
                    row(ui, "Neues Passwort", |ui| {
                        ui.add_sized(vec2(200.0, 28.0), edit(&mut f.password).password(true));
                        if btn(ui, "Setzen", 0.0, if f.password.chars().count() < 6 { 2 } else { 0 }) {
                            cmd = Some(Admin::Password(Some(std::mem::take(&mut f.password))));
                        }
                        if btn(ui, "Entfernen", 0.0, 0) {
                            cmd = Some(Admin::Password(None));
                        }
                    });
                    hline(ui);
                    lbl(ui, "Host übergeben an");
                    ui.horizontal_wrapped(|ui| {
                        let mut any = false;
                        for p in l.peers.iter().filter(|p| p.online && p.user != s.host) {
                            any = true;
                            if btn(ui, &l.name_of(&p.user), 0.0, 0) {
                                give = Some(p.user.clone());
                            }
                        }
                        if !any {
                            lbl_dim(ui, "Dafür muss ein anderer Teilnehmer verbunden sein.");
                        }
                    });
                }
                _ => {
                    let was = f.lines_tab;
                    ui.horizontal(|ui| {
                        for (i, t) in ["Ablauf", "Verwaltung und Zugriffe"].into_iter().enumerate() {
                            if super::super::dlgkit::choice(ui, f.lines_tab == i, t).clicked() {
                                f.lines_tab = i;
                            }
                        }
                    });
                    if was != f.lines_tab || (f.lines.is_empty() && f.lines_req.is_none()) {
                        let c = if f.lines_tab == 0 { Admin::Log } else { Admin::Audit };
                        f.lines_req = Some(l.ask(|req| Up::Admin { req, cmd: c }));
                    }
                    egui::ScrollArea::vertical().max_height(300.0).stick_to_bottom(true).show(ui, |ui| {
                        for t in &f.lines {
                            ui.add(egui::Label::new(RichText::new(t).size(12.0).monospace()).wrap());
                        }
                    });
                }
            }
            if !f.info.is_empty() {
                note(ui, &f.info);
            }
            let left: &[(&str, bool)] = if boss { &[("Sicherung anlegen", true), ("Sitzung beenden", true)] } else { &[] };
            match footer(ui, left, &[("Schließen", true)]) {
                Some("Sicherung anlegen") => cmd = Some(Admin::Backup),
                Some("Sitzung beenden") => end = true,
                Some("Schließen") => f.tab = usize::MAX,
                _ => {}
            }
        });
        if let Some(n) = set {
            l.put_one("Sitzung eingestellt", SESSION.into(), &n);
        }
        if let Some(c) = cmd {
            f.acts.push(l.ask(|req| Up::Admin { req, cmd: c }));
        }
        let to = give.map(|u| (l.name_of(&u), u));
        self.collab.live = Some(l);
        if let Some((n, user)) = to {
            self.ask("Host übergeben", format!("{n} hostet die Sitzung danach auf dem eigenen Rechner. Alle verbinden sich von selbst neu."), &["Übergeben", "Abbrechen"], move |app| {
                if let Some(l) = &mut app.collab.live {
                    l.ask(|req| Up::Admin { req, cmd: Admin::HandOver { user } });
                }
            });
        }
        if end {
            self.collab_ask_end(false);
        }
        if open && f.tab != usize::MAX {
            self.collab.form.manage = Some(f);
        }
    }

    /// Before leaving or ending.
    pub fn collab_ask_end(&mut self, close: bool) {
        let Some(l) = &self.collab.live else { return };
        let n = l.pending();
        let open = if n > 0 { format!("\n\n{n} Änderungen hat der Host noch nicht bestätigt. Sie bleiben auf diesem Rechner als Entwurf.") } else { String::new() };
        if l.is_host() {
            let others = l.peers.iter().filter(|p| p.online && p.user != l.me).count();
            self.ask("Sitzung beenden", format!("Für {others} weitere Teilnehmer endet die Sitzung auch. Alles Bestätigte ist gespeichert; die Sitzung lässt sich später fortsetzen.{open}"), &["Beenden", "Abbrechen"], move |app| app.collab_end(true, close));
        } else {
            self.ask("Sitzung verlassen", format!("Das Projekt bleibt hier als eigene Kopie geöffnet. Du kannst später zurückkommen.{open}"), &["Verlassen", "Abbrechen"], move |app| app.collab_end(false, close));
        }
    }

    fn collab_end(&mut self, end: bool, close: bool) {
        self.collab_leave(end);
        if let (true, Some(c)) = (close, &self.collab.ctx) {
            // asked by closing the window: now for real, with the question about unsaved work
            c.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Roles, exceptions and areas.
    fn collab_rights_ui(&mut self, ctx: &egui::Context) {
        let Some(l) = &mut self.collab.live else { return };
        if let Some(mut r) = self.collab.form.role.take() {
            let mut hit = None;
            let open = Dlg::new("collab_role", "Rolle").width(470.0).show(ctx, |ui| {
                row(ui, "Name", |ui| field(ui, &mut r.name, 290.0, true));
                row(ui, "Rang", |ui| ui.add(egui::DragValue::new(&mut r.rank).range(0..=89)).on_hover_text("Niemand ändert die Rolle von jemandem mit gleichem oder höherem Rang."));
                check(ui, &mut r.assigned_only, "Modell nur im zugewiesenen Bereich ändern");
                hline(ui);
                perm_list(ui, &mut r.perms);
                hit = footer(ui, &[], &[("OK", !r.name.trim().is_empty()), ("Abbrechen", true)]);
            });
            if hit == Some("OK") {
                l.put_one("Rolle geändert", format!("m/role/{}", r.id), &r);
            } else if open && hit.is_none() {
                self.collab.form.role = Some(r);
            }
        }
        if let Some(mut g) = self.collab.form.grant.take() {
            let mut hit = None;
            let who = g.who.strip_prefix("role:").and_then(|r| l.lists.roles.iter().find(|x| x.id == r)).map_or_else(|| l.name_of(&g.who), |r| format!("Rolle {}", r.name));
            let open = Dlg::new("collab_grant", format!("Rechte: {who}")).width(470.0).show(ctx, |ui| {
                row(ui, "Bereich", |ui| scope_pick(ui, l, "grant", &mut g.scope));
                note(ui, "Ausnahmen gehen der Rolle vor; die für den engeren Bereich gewinnt.");
                hline(ui);
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for p in roles::Perm::ALL {
                        let mut cur = if g.deny.contains(p) { 2 } else { g.allow.contains(p) as usize };
                        row(ui, p.label(), |ui| {
                            if combo(ui, &format!("g{p:?}"), 170.0, &mut cur, &["wie die Rolle", "erlaubt", "verboten"], true, None) {
                                g.allow.retain(|x| x != p);
                                g.deny.retain(|x| x != p);
                                match cur {
                                    1 => g.allow.push(*p),
                                    2 => g.deny.push(*p),
                                    _ => {}
                                }
                            }
                        });
                    }
                });
                hit = footer(ui, &[("Ausnahme löschen", true)], &[("OK", true), ("Abbrechen", true)]);
            });
            match hit {
                Some("OK") => {
                    l.put_one("Rechte geändert", format!("m/grant/{}", g.id), &g);
                }
                Some("Ausnahme löschen") => {
                    if l.rep.view.get(&format!("m/grant/{}", g.id)).is_some() {
                        l.put("Ausnahme gelöscht", vec![(format!("m/grant/{}", g.id), None)]);
                    }
                }
                Some(_) => {}
                None if open => self.collab.form.grant = Some(g),
                None => {}
            }
        }
        if let Some(mut a) = self.collab.form.area.take() {
            let mut hit = None;
            let sel: Vec<Key> = self.tree_selection.iter().filter_map(|id| l.root().map(|r| format!("d/{r}/c/{id}"))).filter(|k| l.rep.view.get(k).is_some()).collect();
            let open = Dlg::new("collab_area", "Bereich").width(430.0).show(ctx, |ui| {
                row(ui, "Name", |ui| field(ui, &mut a.name, 250.0, true));
                note(ui, "Ein Bereich fasst Komponenten zusammen, zum Beispiel „Linker Flügel“, um sie gemeinsam zuzuweisen, zu prüfen oder freizugeben.");
                let mut out = None;
                for (i, m) in a.members.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if btn(ui, "✕", 28.0, 0) {
                            out = Some(i);
                        }
                        lbl(ui, &scope_label(l, m));
                    });
                }
                if let Some(i) = out {
                    a.members.remove(i);
                }
                let new = sel.iter().filter(|k| !a.members.contains(k)).count();
                if btn(ui, &format!("{new} im Baum gewählte Komponenten aufnehmen"), 0.0, if new == 0 { 2 } else { 0 }) {
                    a.members.extend(sel.iter().filter(|k| !a.members.contains(k)).cloned().collect::<Vec<_>>());
                }
                hit = footer(ui, &[("Bereich löschen", true)], &[("OK", !a.name.trim().is_empty() && !a.members.is_empty()), ("Abbrechen", true)]);
            });
            match hit {
                Some("OK") => {
                    l.put_one("Bereich geändert", format!("m/area/{}", a.id), &a);
                }
                Some("Bereich löschen") => {
                    if l.rep.view.get(&format!("m/area/{}", a.id)).is_some() {
                        l.put("Bereich gelöscht", vec![(format!("m/area/{}", a.id), None)]);
                    }
                }
                Some(_) => {}
                None if open => self.collab.form.area = Some(a),
                None => {}
            }
        }
    }

    /// Somebody else has what one wants to edit.
    fn collab_lock_ui(&mut self, ctx: &egui::Context) {
        if let Some((key, by)) = self.collab.locked.clone() {
            let Some(l) = &self.collab.live else {
                self.collab.locked = None;
                return;
            };
            let (who, what) = (l.name_of(&by), crate::collab::project::label(&l.rep.view, &key));
            let boss = l.may(roles::Perm::ManageSession, None);
            let mut hit = None;
            let open = Dlg::new("collab_locked", "Wird gerade bearbeitet").width(400.0).show(ctx, |ui| {
                note(ui, &format!("{who} bearbeitet „{what}“. Du kannst zusehen, eine Anfrage schicken oder später weitermachen."));
                let left: &[(&str, bool)] = if boss { &[("Sperre aufheben", true)] } else { &[] };
                hit = footer(ui, left, &[("Anfragen", true), ("Zusehen", true), ("Schließen", true)]);
            });
            match hit {
                Some("Anfragen") => {
                    l.client.send(Up::AskLock { key });
                    self.say(format!("Anfrage an {who} geschickt."), MsgKind::Info);
                }
                Some("Sperre aufheben") => l.client.send(Up::MoveLock { key, to: String::new() }),
                Some("Zusehen") => self.collab_act(Act::Follow(by)),
                _ => {}
            }
            if hit.is_some() || !open {
                self.collab.locked = None;
            }
        }
        if let Some((key, text, by)) = self.collab.lock_lost.take() {
            // the editor of something another person got first: what was entered cannot be saved
            let still = self.collab.live.as_ref().is_some_and(|l| l.rep.view.get(&key).is_some());
            if self.editor.as_ref().is_some_and(|e| !e.is_new && key.ends_with(&format!("/f/{}", e.feature.id))) || self.place_editor().is_some_and(|c| key.ends_with(&format!("/c/{}", c.comp.id))) {
                self.say(format!("{text} Die begonnene Bearbeitung lässt sich erst danach übernehmen."), MsgKind::Warning);
            }
            if let Some(by) = by.filter(|_| still) {
                self.collab.locked = Some((key, by));
            }
        }
    }

    /// Notices in the lower right corner; those with a button stay longer.
    fn collab_toasts(&mut self, ctx: &egui::Context) {
        let Some(l) = &mut self.collab.live else { return };
        let long = |t: &Toast| if t.act.is_some() { 20.0 } else if t.kind == MsgKind::Error { 12.0 } else { 6.0 };
        let on: Vec<usize> = (0..l.toasts.len()).filter(|i| l.toasts[*i].at.elapsed().as_secs_f32() < long(&l.toasts[*i])).collect();
        if on.is_empty() {
            return;
        }
        let (mut go, mut close) = (None, None);
        let side = if self.collab.show { self.collab.side_w } else { 0.0 };
        egui::Area::new(egui::Id::new("collab_toasts")).order(egui::Order::Foreground).anchor(egui::Align2::RIGHT_BOTTOM, vec2(-14.0 - side, -56.0)).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for i in on.into_iter().rev().take(4).rev() {
                let t = &l.toasts[i];
                let c = match t.kind {
                    MsgKind::Error => Color32::from_rgb(200, 36, 28),
                    MsgKind::Warning => Color32::from_rgb(200, 130, 0),
                    MsgKind::Success => Color32::from_rgb(20, 130, 50),
                    _ => Color32::from_rgb(40, 110, 200),
                };
                super::super::dlgkit::frame(ctx).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(4.0, 26.0), Sense::hover());
                        ui.painter().rect_filled(r, 2.0, c);
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(RichText::new(&t.text).size(13.0).color(TEXT)).wrap());
                            ui.horizontal(|ui| {
                                if let Some(a) = &t.act {
                                    let b = match a {
                                        Act::Follow(_) => "Folgen",
                                        Act::Talk(_) => "Annehmen",
                                        Act::HandLock(..) => "Abgeben",
                                        _ => "Anzeigen",
                                    };
                                    if btn(ui, b, 0.0, 1) {
                                        go = Some((i, a.clone()));
                                    }
                                    if btn(ui, "Schließen", 0.0, 0) {
                                        close = Some(i);
                                    }
                                }
                            });
                        });
                    });
                });
            }
        });
        ctx.request_repaint_after(Duration::from_millis(500));
        if let Some(i) = close.or(go.as_ref().map(|g| g.0)) {
            l.toasts.remove(i);
        }
        if let Some((_, a)) = go {
            self.collab_act(a);
        }
    }
}

fn perm_list(ui: &mut egui::Ui, l: &mut Vec<roles::Perm>) {
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        ui.columns(2, |c| {
            for (i, p) in roles::Perm::ALL.iter().enumerate() {
                let mut on = l.contains(p);
                if check(&mut c[i * 2 / roles::Perm::ALL.len()], &mut on, p.label()).changed() {
                    l.retain(|x| x != p);
                    if on {
                        l.push(*p);
                    }
                }
            }
        });
    });
}

/// What can be assigned, reviewed or frozen: the project, its areas, components and parts.
pub fn scopes(l: &Live) -> Vec<(String, String)> {
    let v = &l.rep.view;
    let mut out = vec![(roles::ALL.to_string(), "ganzes Projekt".to_string())];
    out.extend(l.lists.areas.iter().map(|a| (roles::area_scope(&a.id), format!("Bereich {}", a.name))));
    for (d, h) in crate::collab::project::docs(v) {
        out.push((format!("D/{d}"), format!("{} {}", match h["kind"].as_str() { Some("asm") => "Baugruppe", Some("drawing") => "Zeichnung", _ => "Teil" }, h["name"].as_str().unwrap_or_default())));
    }
    if let Some(r) = l.root() {
        let g = format!("d/{r}/c/");
        out.extend(v.ordered(&g).into_iter().map(|(k, _)| (k.clone(), scope_label(l, k))));
    }
    out
}

pub fn scope_pick(ui: &mut egui::Ui, l: &Live, id: &str, cur: &mut String) -> bool {
    let list = scopes(l);
    let mut hit = false;
    super::super::dlgkit::list(("collab_scope", id)).width(260.0).selected_text(scope_label(l, cur)).show_ui(ui, |ui| {
        for (k, t) in &list {
            if ui.selectable_label(k == cur, t).clicked() {
                *cur = k.clone();
                hit = true;
            }
        }
    });
    hit
}

/// Addresses from what somebody typed; the port may be missing.
pub fn resolve(s: &str) -> Result<Vec<SocketAddr>, String> {
    let s = s.trim();
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(vec![a]);
    }
    if let Ok(a) = s.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        return Ok(vec![SocketAddr::new(a, PORT)]);
    }
    let with = if s.contains(':') { s.to_string() } else { format!("{s}:{PORT}") };
    let l: Vec<SocketAddr> = with.to_socket_addrs().map_err(|_| format!("Die Adresse „{s}“ ist nicht bekannt."))?.collect();
    if l.is_empty() {
        return Err(format!("Die Adresse „{s}“ ist nicht bekannt."));
    }
    Ok(l)
}

/// The invitation to photograph.
fn qr(ui: &mut egui::Ui, text: &str, size: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().rect_filled(r, 0.0, Color32::WHITE);
    let Ok(q) = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Low) else { return };
    let n = q.size();
    let s = (size / (n + 4) as f32).floor().max(1.0);
    let o = r.center() - vec2(1.0, 1.0) * (s * n as f32 * 0.5);
    for y in 0..n {
        for x in 0..n {
            if q.get_module(x, y) {
                ui.painter().rect_filled(egui::Rect::from_min_size(o + vec2(x as f32, y as f32) * s, vec2(s, s)), 0.0, Color32::BLACK);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_with_and_without_port() {
        assert_eq!(resolve("192.168.1.20").unwrap()[0].to_string(), format!("192.168.1.20:{PORT}"));
        assert_eq!(resolve(" 192.168.1.20:5000 ").unwrap()[0].to_string(), "192.168.1.20:5000");
        assert_eq!(resolve("::1").unwrap()[0].to_string(), format!("[::1]:{PORT}"));
        assert!(resolve("nicht vorhanden!").is_err());
    }
}
