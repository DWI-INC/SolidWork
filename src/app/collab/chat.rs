//! Conversations: messages with references to geometry, threads, mentions, search.

use super::super::dlgkit::{btn, check, edit, lbl_bold, lbl_dim};
use super::super::ribbon::theme::*;
use super::dlg::{paint_avatar, link};
use super::*;
use eframe::egui::{self, vec2, Color32, RichText, Sense};

#[derive(Default)]
pub struct ChatUi {
    pub chan: String,
    text: String,
    links: Vec<Link>,
    reply: Option<Uid>,
    edit: Option<Uid>,
    find: String,
    pinned: bool,
    typed: Option<Instant>,
    group: Option<(String, Vec<Uid>)>,
    pub focus: bool,
}

const SIGNS: [&str; 6] = ["👍", "✔", "❗", "❓", "👀", "🎉"];

/// People and roles named with @ in a text.
pub fn mentions(text: &str, people: &[Person], roles: &[Role]) -> Vec<String> {
    let low = text.to_lowercase();
    let mut names: Vec<(String, String)> = people.iter().map(|p| (p.name.to_lowercase(), p.id.clone())).chain(roles.iter().map(|r| (r.name.to_lowercase(), format!("role:{}", r.id)))).collect();
    // the longest name first: "@Anna Berg" is not "@Anna"
    names.sort_by_key(|n| std::cmp::Reverse(n.0.len()));
    let mut out: Vec<String> = vec![];
    for (i, _) in low.match_indices('@') {
        let rest = &low[i + 1..];
        let hit = names.iter().find(|(n, _)| !n.is_empty() && rest.starts_with(n.as_str()) && rest[n.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric()));
        if let Some((_, id)) = hit {
            if !out.contains(id) {
                out.push(id.clone());
            }
        }
    }
    out
}

pub fn clock(ms: u64) -> String {
    let s = crate::collab::server::stamp(ms);
    let today = crate::collab::server::stamp(now_ms());
    if s.get(..10) == today.get(..10) {
        s.get(11..16).unwrap_or_default().into()
    } else {
        s.get(..16).unwrap_or_default().into()
    }
}

/// How a conversation is called for `me`.
pub fn chan_name(l: &Live, c: &Channel) -> String {
    match c.kind {
        ChanKind::Direct => c.members.iter().find(|m| **m != l.me).map(|m| l.name_of(m)).unwrap_or_else(|| c.name.clone()),
        _ => c.name.clone(),
    }
}

impl App {
    /// Opens (and creates) the conversation about something.
    pub fn collab_chat_about(&mut self, kind: ChanKind, id: &str, name: &str) {
        let Some(l) = &mut self.collab.live else { return };
        let word = match kind {
            ChanKind::Task => "task",
            ChanKind::Note => "note",
            ChanKind::Review => "review",
            _ => "comp",
        };
        let c = about_id(word, id);
        if !l.lists.chans.iter().any(|x| x.id == c) {
            let n = Channel { id: c.clone(), name: name.chars().take(80).collect(), kind, members: vec![], about: Some(id.into()), pinned: vec![], voice: false };
            l.put_one("Gespräch begonnen", format!("m/chan/{c}"), &n);
        }
        (self.collab.chat.chan, self.collab.chat.focus) = (c, true);
        self.collab.show = true;
        self.collab.page = Page::Chat;
    }

    pub fn collab_chat_with(&mut self, user: &str) {
        let Some(l) = &mut self.collab.live else { return };
        let c = direct_id(&l.me, user);
        if !l.lists.chans.iter().any(|x| x.id == c) {
            let n = Channel { id: c.clone(), name: "Direktnachricht".into(), kind: ChanKind::Direct, members: vec![l.me.clone(), user.into()], about: None, pinned: vec![], voice: true };
            l.put_one("Gespräch begonnen", format!("m/chan/{c}"), &n);
        }
        (self.collab.chat.chan, self.collab.chat.focus) = (c, true);
        self.collab.show = true;
        self.collab.page = Page::Chat;
    }

    /// Attaches what is selected to the message being written.
    pub fn collab_attach(&mut self, l: Vec<Link>) {
        self.collab.chat.links.extend(l);
        self.collab.chat.links.truncate(12);
        self.collab.chat.focus = true;
        self.collab.show = true;
        self.collab.page = Page::Chat;
    }

    pub(super) fn collab_chat_page(&mut self, ui: &mut egui::Ui) {
        let Some(mut l) = self.collab.live.take() else { return };
        let mut f = std::mem::take(&mut self.collab.chat);
        if f.chan.is_empty() {
            f.chan = GLOBAL.into();
        }
        let me = l.me.clone();
        let mut goto: Option<Link> = None;
        let mut selected = false;
        let mut file = false;
        let mut picture = false;
        // ---- which conversation ----
        ui.horizontal(|ui| {
            let cur = l.lists.chans.iter().find(|c| c.id == f.chan).map_or("Alle".into(), |c| chan_name(&l, c));
            super::super::dlgkit::list("collab_chan").width((ui.available_width() - 74.0).max(80.0)).selected_text(cur).show_ui(ui, |ui| {
                for c in &l.lists.chans {
                    let n = l.unread(&c.id);
                    let t = if n > 0 { format!("{}  ({n})", chan_name(&l, c)) } else { chan_name(&l, c) };
                    if ui.selectable_label(c.id == f.chan, format!("{t}   · {}", c.kind.label())).clicked() {
                        f.chan = c.id.clone();
                        (f.reply, f.edit) = (None, None);
                    }
                }
            });
            if btn(ui, "Neu …", 0.0, 0) {
                f.group = Some((String::new(), vec![me.clone()]));
            }
        });
        if let Some((name, who)) = &mut f.group {
            let mut done = None;
            egui::Frame::NONE.fill(Color32::from_rgb(240, 241, 242)).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(edit(name).hint_text("Name der Gruppe").desired_width(f32::INFINITY));
                let mut teams: Vec<String> = l.people().into_iter().map(|p| p.team).filter(|t| !t.is_empty()).collect();
                teams.sort();
                teams.dedup();
                ui.horizontal_wrapped(|ui| {
                    for t in teams {
                        if link(ui, format!("Team {t}")).clicked() {
                            *who = l.people().into_iter().filter(|p| p.team == t && p.state == PersonState::Member || p.id == me).map(|p| p.id).collect();
                            *name = t;
                        }
                    }
                });
                for p in l.people().iter().filter(|p| p.id != me && p.state == PersonState::Member) {
                    let mut on = who.contains(&p.id);
                    if check(ui, &mut on, p.name.as_str()).changed() {
                        who.retain(|x| *x != p.id);
                        if on {
                            who.push(p.id.clone());
                        }
                    }
                }
                ui.horizontal(|ui| {
                    if btn(ui, "Anlegen", 0.0, if who.len() < 2 || (who.len() > 2 && name.trim().is_empty()) { 2 } else { 1 }) {
                        done = Some(true);
                    }
                    if btn(ui, "Abbrechen", 0.0, 0) {
                        done = Some(false);
                    }
                });
            });
            if done == Some(true) {
                let c = if who.len() == 2 {
                    Channel { id: direct_id(&who[0], &who[1]), name: "Direktnachricht".into(), kind: ChanKind::Direct, members: who.clone(), about: None, pinned: vec![], voice: true }
                } else {
                    Channel { id: new_uid(), name: name.trim().into(), kind: ChanKind::Group, members: who.clone(), about: None, pinned: vec![], voice: true }
                };
                if !l.lists.chans.iter().any(|x| x.id == c.id) {
                    l.put_one("Gespräch begonnen", format!("m/chan/{}", c.id), &c);
                }
                f.chan = c.id;
            }
            if done.is_some() {
                f.group = None;
            }
        }
        ui.horizontal(|ui| {
            ui.add(edit(&mut f.find).hint_text("In allen Gesprächen suchen").desired_width((ui.available_width() - 124.0).max(60.0)));
            check(ui, &mut f.pinned, "Angeheftet");
        });
        let q = &mut self.collab.prefs.quiet;
        let mut quiet = q.contains(&f.chan);
        if check(ui, &mut quiet, "Keine Hinweise aus diesem Gespräch").changed() {
            q.retain(|c| *c != f.chan);
            if quiet {
                q.push(f.chan.clone());
            }
        }
        // ---- the messages ----
        let chan = l.lists.chans.iter().find(|c| c.id == f.chan).cloned();
        let q = f.find.trim().to_lowercase();
        let pins = chan.as_ref().map(|c| c.pinned.clone()).unwrap_or_default();
        let list: Vec<&Message> = if q.is_empty() {
            l.lists.msgs.get(&f.chan).map(|m| m.iter().filter(|m| !f.pinned || pins.contains(&m.id)).collect()).unwrap_or_default()
        } else {
            l.lists.msgs.values().flatten().filter(|m| !m.deleted && (m.text.to_lowercase().contains(&q) || m.links.iter().any(|k| k.label.to_lowercase().contains(&q)))).collect()
        };
        let mut write: Vec<(&str, Message)> = vec![];
        let mut pin = None;
        let mut jump = None;
        let foot = 96.0 + 24.0 * f.links.len() as f32 + if f.reply.is_some() || f.edit.is_some() { 22.0 } else { 0.0 };
        let first = list.len().saturating_sub(400);
        egui::ScrollArea::vertical().id_salt(("chat", &f.chan)).max_height((ui.available_height() - foot).max(60.0)).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            if list.is_empty() {
                lbl_dim(ui, if q.is_empty() { "Noch keine Nachrichten." } else { "Nichts gefunden." });
            }
            if first > 0 {
                lbl_dim(ui, &format!("{first} ältere Nachrichten: über die Suche erreichbar."));
            }
            let mut last = String::new();
            for m in list.iter().skip(first) {
                if m.system {
                    ui.add(egui::Label::new(RichText::new(format!("{}  {}", clock(m.time), m.text)).size(12.0).italics().color(LABEL)).wrap());
                    last.clear();
                    continue;
                }
                let p = l.person(&m.by);
                let r = ui.horizontal_top(|ui| {
                    ui.add_space(if m.reply.is_some() && q.is_empty() { 18.0 } else { 0.0 });
                    let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    if last != m.by {
                        if let Some(p) = &p {
                            paint_avatar(ui.painter(), r.center(), p, true, 22.0);
                        }
                    }
                    ui.vertical(|ui| {
                        if last != m.by || !q.is_empty() {
                            ui.horizontal(|ui| {
                                lbl_bold(ui, &l.name_of(&m.by));
                                ui.label(RichText::new(clock(m.time)).size(11.0).color(LABEL));
                                if !q.is_empty() && link(ui, RichText::new("öffnen").size(11.0)).clicked() {
                                    jump = Some(m.chan.clone());
                                }
                            });
                        }
                        if let Some(r) = m.reply.as_ref().and_then(|r| l.lists.msgs.get(&m.chan)?.iter().find(|x| x.id == *r)) {
                            ui.label(RichText::new(format!("↪ {}: {}", l.name_of(&r.by), r.text.chars().take(50).collect::<String>())).size(11.0).color(LABEL));
                        }
                        let called = m.mentions.contains(&me);
                        let t = if m.deleted { RichText::new("Nachricht gelöscht").italics().color(LABEL) } else { RichText::new(&m.text).color(if called { Color32::from_rgb(20, 100, 210) } else { TEXT }) };
                        ui.add(egui::Label::new(t.size(13.0)).wrap().selectable(true));
                        for k in &m.links {
                            let fresh = freshness(&l.rep.view, k);
                            let t = match fresh {
                                Fresh::Current => format!("⌖ {}", k.label),
                                Fresh::Changed => format!("⌖ {}  (inzwischen geändert)", k.label),
                                Fresh::Gone => format!("⌖ {}  (gibt es nicht mehr)", k.label),
                            };
                            if ui.add_enabled(fresh != Fresh::Gone, egui::Link::new(RichText::new(t).size(12.5).color(Color32::from_rgb(20, 100, 210)))).clicked() {
                                goto = Some(k.clone());
                            }
                        }
                        let mut extra = String::new();
                        if m.edited.is_some() && !m.deleted {
                            extra.push_str("bearbeitet  ");
                        }
                        if pins.contains(&m.id) {
                            extra.push_str("angeheftet  ");
                        }
                        for (s, who) in &m.reactions {
                            extra.push_str(&format!("{s} {}  ", who.len()));
                        }
                        if !extra.is_empty() {
                            ui.label(RichText::new(extra).size(11.5).color(LABEL));
                        }
                    });
                });
                last = m.by.clone();
                let r = ui.interact(r.response.rect, ui.id().with(&m.id), Sense::click());
                if !m.deleted {
                    r.context_menu(|ui| {
                        super::super::ribbon::menu_spacing(ui);
                        let item = |ui: &mut egui::Ui, t: &str| {
                            let c = super::super::ribbon::menu_row(ui, None, t, "", true, false).clicked();
                            if c {
                                ui.close_menu();
                            }
                            c
                        };
                        if item(ui, "Antworten") {
                            f.reply = Some(m.reply.clone().unwrap_or_else(|| m.id.clone()));
                            f.focus = true;
                        }
                        if item(ui, "Text kopieren") {
                            ui.ctx().copy_text(m.text.clone());
                        }
                        if item(ui, if pins.contains(&m.id) { "Nicht mehr anheften" } else { "Anheften" }) {
                            pin = Some(m.id.clone());
                        }
                        ui.horizontal(|ui| {
                            for s in SIGNS {
                                if ui.button(s).clicked() {
                                    let mut n = (*m).clone();
                                    let who = n.reactions.entry(s.into()).or_default();
                                    if who.contains(&me) {
                                        who.retain(|x| *x != me);
                                    } else {
                                        who.push(me.clone());
                                    }
                                    n.reactions.retain(|_, w| !w.is_empty());
                                    write.push(("Reaktion", n));
                                    ui.close_menu();
                                }
                            }
                        });
                        if m.by == me {
                            if item(ui, "Bearbeiten") {
                                (f.edit, f.text, f.links) = (Some(m.id.clone()), m.text.clone(), m.links.clone());
                                f.focus = true;
                            }
                            if item(ui, "Löschen") {
                                write.push(("Nachricht gelöscht", Message { deleted: true, text: String::new(), links: vec![], ..(*m).clone() }));
                            }
                        }
                    });
                }
            }
        });
        // ---- read, typing ----
        if q.is_empty() {
            if let Some(t) = l.lists.msgs.get(&f.chan).and_then(|m| m.last()).map(|m| m.time) {
                if l.seen.get(&f.chan) != Some(&t) {
                    l.seen.insert(f.chan.clone(), t);
                    l.save_seen();
                }
            }
        }
        l.typing.retain(|_, t| t.1.elapsed() < Duration::from_secs(4));
        let who: Vec<String> = l.typing.iter().filter(|(_, t)| t.0 == f.chan).map(|(u, _)| l.name_of(u)).collect();
        ui.label(RichText::new(if who.is_empty() { " ".into() } else { format!("{} schreibt …", who.join(", ")) }).size(11.0).color(LABEL));
        // ---- writing ----
        if f.reply.is_some() || f.edit.is_some() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if f.edit.is_some() { "Nachricht bearbeiten" } else { "Antwort" }).size(12.0).color(LABEL));
                if link(ui, "abbrechen").clicked() {
                    if f.edit.take().is_some() {
                        f.text.clear();
                        f.links.clear();
                    }
                    f.reply = None;
                }
            });
        }
        let mut out = None;
        for (i, k) in f.links.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("✕").clicked() {
                    out = Some(i);
                }
                ui.add(egui::Label::new(RichText::new(format!("⌖ {}", k.label)).size(12.0)).truncate());
            });
        }
        if let Some(i) = out {
            f.links.remove(i);
        }
        let may = l.may(roles::Perm::Chat, None);
        let hint = if may { "Nachricht, mit @Name jemanden rufen" } else { "Schreiben ist dir hier nicht erlaubt" };
        let r = ui.add_enabled(may, egui::TextEdit::multiline(&mut f.text).desired_rows(2).desired_width(f32::INFINITY).hint_text(hint).return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter)));
        if f.focus {
            r.request_focus();
            f.focus = false;
        }
        if r.changed() && f.typed.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            f.typed = Some(Instant::now());
            l.client.send(Up::Signal { to: None, sig: Signal::Typing(f.chan.clone()) });
        }
        let enter = r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        let ready = may && (!f.text.trim().is_empty() || !f.links.is_empty());
        let mut send = enter && ready;
        ui.horizontal(|ui| {
            if btn(ui, "Senden", 0.0, if ready { 1 } else { 2 }) {
                send = true;
            }
            let any = !self.selection.is_empty() || !self.tree_selection.is_empty();
            if btn(ui, "⌖ Auswahl", 0.0, if any && may { 0 } else { 2 }) {
                selected = true;
            }
            if btn(ui, "Ansicht", 0.0, if may { 0 } else { 2 }) {
                picture = true;
            }
            if btn(ui, "Datei …", 0.0, if may { 0 } else { 2 }) {
                file = true;
            }
        });
        if send {
            let text = f.text.trim().to_string();
            let called = mentions(&text, &l.people(), &l.lists.roles);
            let links = std::mem::take(&mut f.links);
            let m = match f.edit.take().and_then(|id| l.lists.msgs.values().flatten().find(|m| m.id == id).cloned()) {
                Some(o) => Message { text, links, mentions: called, ..o },
                None => Message { id: new_uid(), chan: f.chan.clone(), by: me.clone(), time: now_ms(), text, links, reply: f.reply.take(), mentions: called, ..Default::default() },
            };
            f.text.clear();
            f.typed = None;
            write.push(("Nachricht", m));
        }
        for (t, m) in write {
            l.put_one(t, format!("m/msg/{}", m.id), &m);
        }
        if let (Some(id), Some(mut c)) = (pin, chan) {
            if c.pinned.contains(&id) {
                c.pinned.retain(|x| *x != id);
            } else {
                c.pinned.push(id);
            }
            l.put_one("Nachricht angeheftet", format!("m/chan/{}", c.id), &c);
        }
        if let Some(c) = jump {
            f.chan = c;
            f.find.clear();
        }
        self.collab.live = Some(l);
        if selected {
            let s = self.collab_selected();
            f.links.extend(s);
        }
        if picture {
            f.links.extend(self.collab_link(Target::View(self.collab_view())));
        }
        self.collab.chat = f;
        if file {
            self.pick(super::super::creo::PickMode::Open, "Datei anhängen", "Alle Dateien", &[], None, "", |app, p| match app.collab_file(&p) {
                Ok(k) => app.collab_attach(vec![k]),
                Err(e) => app.say(format!("Die Datei lässt sich nicht anhängen: {e}"), MsgKind::Error),
            });
        }
        if let Some(k) = goto {
            self.collab_goto(&k);
        }
    }

    /// Takes a file into the session's store.
    pub fn collab_file(&mut self, p: &std::path::Path) -> Result<Link, String> {
        let l = self.collab.live.as_ref().ok_or("Keine Sitzung.")?;
        let size = std::fs::metadata(p).map_err(|e| e.to_string())?.len();
        if size > crate::collab::journal::MAX_BLOB as u64 {
            return Err(format!("Sie ist mit {} MB zu groß.", size / 1_000_000));
        }
        let b = std::fs::read(p).map_err(|e| e.to_string())?;
        let hash = l.client.blobs.put(&b)?;
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.collab_link(Target::File { hash, name, size }).ok_or_else(|| "Keine Sitzung.".into())
    }

    /// Saves an attached file. It is never opened by itself: it came from somebody else.
    pub fn collab_open_file(&mut self, hash: &str, name: &str) {
        let Some(l) = &self.collab.live else { return };
        let hash = hash.to_string();
        if !l.client.blobs.has(&hash) {
            l.client.fetch(&hash);
            self.say("Die Datei wird geladen. Danach noch einmal anklicken.", MsgKind::Info);
            return;
        }
        // only the name: a path in it could lead anywhere
        let name: String = name.rsplit(['/', '\\']).next().unwrap_or("Datei").chars().filter(|c| !c.is_control()).collect();
        self.pick(super::super::creo::PickMode::Save, "Anhang sichern", "Alle Dateien", &[], None, &name, move |app, p| {
            let Some(l) = &app.collab.live else { return };
            let blobs = l.client.blobs.clone();
            let write = move |app: &mut App, p: PathBuf| match blobs.get(&hash).and_then(|b| std::fs::write(&p, b).map_err(|e| e.to_string())) {
                Ok(()) => app.say(format!("Gesichert: {}", p.display()), MsgKind::Success),
                Err(e) => app.say(format!("Nicht gesichert: {e}"), MsgKind::Error),
            };
            if p.exists() {
                app.ask_replace("Anhang sichern", &p.clone(), move |app| write(app, p));
            } else {
                write(app, p);
            }
        });
    }
}

impl Live {
    /// Messages of others not seen yet.
    pub fn unread(&self, chan: &str) -> usize {
        let t = self.seen.get(chan).copied().unwrap_or(0);
        self.lists.msgs.get(chan).map_or(0, |m| m.iter().rev().take_while(|m| m.time > t).filter(|m| m.by != self.me && !m.system && !m.deleted).count())
    }
    pub fn unread_all(&self) -> usize {
        self.lists.chans.iter().map(|c| self.unread(&c.id)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_after_an_at_sign_are_called() {
        let p = |n: &str| Person { id: n.into(), name: n.into(), color: [0; 3], role: "engineer".into(), state: PersonState::Member, team: String::new(), joined: 0, seen: 0 };
        let people = [p("Anna"), p("Anna Berg"), p("Uli")];
        let r = roles::default_roles();
        assert_eq!(mentions("@Anna Berg bitte prüfen, @uli auch", &people, &r), ["Anna Berg", "Uli"]);
        assert_eq!(mentions("@Annabell und mail@example.org", &people, &r), Vec::<String>::new());
        assert_eq!(mentions("an alle @Prüfer", &people, &r), ["role:reviewer"]);
    }
}
