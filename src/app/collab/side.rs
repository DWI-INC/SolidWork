//! The sidebar of a session, its line in the status bar, the marks in the model tree and the
//! control in the ribbon.

use super::super::dlgkit::{btn, check, choice, combo, edit, hline, lbl, lbl_bold, lbl_dim};
use super::super::icons::Icon;
use super::super::ribbon::theme::*;
use super::super::ribbon::{group, large, menu_row, menu_spacing, rich_tip};
use super::chat::clock;
use super::dlg::{avatar, note, paint_avatar, scope_pick, link};
use super::*;
use crate::collab::compare::{self, What};
use crate::collab::replica::Choice;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Stroke};

const GREEN: Color32 = Color32::from_rgb(38, 150, 70);
const AMBER: Color32 = Color32::from_rgb(200, 130, 0);
const RED: Color32 = Color32::from_rgb(200, 36, 28);

fn small(ui: &mut egui::Ui, t: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(t).size(12.0).color(LABEL)).wrap());
}

pub fn work_color(w: Work) -> Color32 {
    match w {
        Work::Unassigned => Color32::from_rgb(150, 156, 164),
        Work::Assigned => Color32::from_rgb(38, 122, 206),
        Work::InProgress => Color32::from_rgb(12, 150, 160),
        Work::Blocked | Work::ChangesRequested => RED,
        Work::AwaitingReview => AMBER,
        Work::Approved | Work::Completed => GREEN,
    }
}

/// A box of a list.
pub fn card<R>(ui: &mut egui::Ui, sel: bool, f: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
    egui::Frame::NONE.fill(if sel { SEL_BG } else { Color32::from_rgb(250, 250, 250) }).stroke(Stroke::new(1.0_f32, SEP)).corner_radius(2.0).inner_margin(6.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        f(ui)
    })
}

impl App {
    /// The group in Werkzeuge and on the Startseite.
    pub fn collab_ribbon(&mut self, ui: &mut egui::Ui) {
        let on = self.collab.on();
        group(ui, "Zusammenarbeit", |ui| {
            if !on {
                if rich_tip(large(ui, Icon::Server, "Zusammenarbeit\nstarten", !self.busy(), false), Icon::Server, "Zusammenarbeit starten", "Das offene Projekt mit anderen im lokalen Netzwerk gemeinsam bearbeiten. Jeder arbeitet in seinem eigenen SolidWork.").clicked() {
                    self.collab_start_dialog();
                }
                if rich_tip(large(ui, Icon::Globe, "Beitreten", true, false), Icon::Globe, "Beitreten", "An einer Sitzung im Netzwerk teilnehmen: aus der Liste, mit Einladungscode oder Adresse.").clicked() {
                    self.collab_join_dialog();
                }
                return;
            }
            let (invite, host) = self.collab.live.as_ref().map_or((false, false), |l| (l.may(roles::Perm::Invite, None) && l.online(), l.is_host()));
            if large(ui, Icon::TreeTab, "Arbeits-\nbereich", true, self.collab.show).clicked() {
                self.collab.show = !self.collab.show;
            }
            if large(ui, Icon::Balloon, "Einladen", invite, false).clicked() {
                self.collab_invite_dialog();
            }
            if large(ui, Icon::Settings, "Sitzung\nverwalten", true, false).clicked() {
                self.collab_manage_dialog();
            }
            if large(ui, Icon::Close, if host { "Sitzung\nbeenden" } else { "Sitzung\nverlassen" }, true, false).clicked() {
                self.collab_ask_end(false);
            }
        });
        if !on {
            return;
        }
        group(ui, "Gemeinsam ansehen", |ui| {
            let presents = self.collab.live.as_ref().is_some_and(|l| l.presents);
            if rich_tip(large(ui, Icon::Player, "Allen\nzeigen", true, presents), Icon::Player, "Allen zeigen", "Lädt alle ein, deiner Ansicht zu folgen. Jeder kann jederzeit selbst weiterdrehen.").clicked() {
                if let Some(l) = &mut self.collab.live {
                    l.presents = !l.presents;
                    if l.presents {
                        l.client.send(Up::Signal { to: None, sig: Signal::Follow });
                    }
                }
            }
            if rich_tip(large(ui, Icon::SavedViews, "Ansicht\nmerken", true, false), Icon::SavedViews, "Ansicht merken", "Speichert Blickrichtung, Schnitt und Explosion für alle in der Sitzung.").clicked() {
                self.collab.show = true;
                self.collab.page = Page::Notes;
                self.collab.work.view_name = Some(format!("Ansicht {}", self.collab.live.as_ref().map_or(0, |l| l.lists.views.len()) + 1));
            }
        });
        group(ui, "Anmerken", |ui| {
            for (k, icon, t) in [(NoteKind::Pin, Icon::Pin, "Pin"), (NoteKind::Arrow, Icon::Note, "Pfeil"), (NoteKind::Freehand, Icon::SkSpline, "Freihand"), (NoteKind::Region, Icon::SkRect, "Bereich"), (NoteKind::Measure, Icon::Measure, "Maß")] {
                let sel = self.collab.note.as_ref().is_some_and(|n| n.kind == k);
                if large(ui, icon, t, true, sel).clicked() {
                    self.collab_note_start(k);
                }
            }
        });
    }

    pub fn collab_note_start(&mut self, k: NoteKind) {
        if self.collab.note.as_ref().is_some_and(|n| n.kind == k) {
            self.collab.note = None;
            return;
        }
        let Some(l) = &self.collab.live else { return };
        if !l.may(roles::Perm::Annotate, None) {
            self.say("Anmerkungen zu setzen ist dir hier nicht erlaubt.", MsgKind::Warning);
            return;
        }
        let c = l.person(&l.me).map_or(COLORS[0], |p| p.color);
        self.collab.note = Some(overlay::NoteDraft::new(k, c));
        self.collab.show = true;
        self.collab.page = Page::Notes;
        self.say(
            match k {
                NoteKind::Freehand => "Mit gedrückter Maustaste auf das Modell zeichnen.",
                NoteKind::Arrow | NoteKind::Measure | NoteKind::Region => "Zwei Punkte auf dem Modell anklicken.",
                _ => "Die Stelle auf dem Modell anklicken.",
            },
            MsgKind::Prompt,
        );
    }

    /// The sidebar; called between the ribbon and the graphics window.
    pub fn collab_panel(&mut self, ctx: &egui::Context) {
        self.collab.side_w = 0.0;
        if !self.collab.show || !self.collab.on() {
            return;
        }
        let r = egui::SidePanel::right("collab_workspace").resizable(true).default_width(340.0).width_range(260.0..=640.0).frame(egui::Frame::NONE.fill(PANEL_BG).inner_margin(6.0)).show(ctx, |ui| {
            super::super::dlgkit::controls(ui);
            ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
            // drawn in a place of fixed size: a row that is too long must not widen the panel
            let place = ui.available_rect_before_wrap();
            ui.allocate_rect(place, Sense::hover());
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(place));
            ui.set_clip_rect(place.expand(3.0).intersect(ui.clip_rect()));
            self.collab_head(ui);
            hline(ui);
            let state = self.collab.live.as_ref().is_some_and(|l| l.rep.synced || l.opened);
            if !state {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let t = self.collab.live.as_ref().map(|l| l.state_label()).unwrap_or_default();
                    lbl(ui, &t);
                });
                if btn(ui, "Abbrechen", 0.0, 0) {
                    self.collab_leave(false);
                }
                return;
            }
            if self.collab.live.as_ref().is_some_and(|l| l.opened && !l.attached) && self.collab.branch.is_none() {
                note(ui, "Gerade ist ein anderes Modell geöffnet. Das gemeinsame Projekt läuft im Hintergrund weiter.");
                if btn(ui, "Zurück zum gemeinsamen Projekt", 0.0, 1) {
                    self.discard_then(|app| app.collab_show());
                }
                hline(ui);
            }
            let page = self.collab.page;
            ui.push_id(page, |ui| match page {
                Page::Chat => self.collab_chat_page(ui),
                p => {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match p {
                        Page::People => self.collab_people_page(ui),
                        Page::Tasks => self.collab_tasks_page(ui),
                        Page::Voice => self.collab_voice_page(ui),
                        Page::Notes => self.collab_notes_page(ui),
                        Page::Reviews => self.collab_reviews_page(ui),
                        Page::Versions => self.collab_versions_page(ui),
                        Page::Conflicts => self.collab_conflicts_page(ui),
                        _ => self.collab_activity_page(ui),
                    });
                }
            });
        });
        self.collab.side_w = r.response.rect.width();
    }

    /// Page headers with counts of what waits there.
    fn collab_head(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.collab.live else { return };
        let me = &l.me;
        let n = |p: Page| match p {
            Page::People => l.people().iter().filter(|p| p.state == PersonState::Waiting).count(),
            Page::Chat => l.unread_all(),
            Page::Tasks => l.lists.tasks.iter().filter(|t| t.assignees.contains(me) && !t.finished()).count(),
            Page::Reviews => l.lists.reviews.iter().filter(|r| r.state == ReviewState::Open && r.reviewers.contains(me) && !r.votes.iter().any(|v| v.by == *me)).count(),
            Page::Conflicts => l.drafts.len(),
            _ => 0,
        };
        let counts: Vec<usize> = Page::ALL.iter().map(|p| n(*p)).collect();
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            for (p, n) in Page::ALL.into_iter().zip(counts) {
                let sel = self.collab.page == p;
                let t = if n > 0 { format!("{} {n}", p.label()) } else { p.label().into() };
                let w = super::super::dlgkit::tw(ui, &t, 12.5) + 14.0;
                let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, sel, &t));
                super::super::ribbon::button_bg(ui, r, &resp, true, sel);
                let c = if n > 0 && !sel { Color32::from_rgb(20, 100, 210) } else { TEXT };
                ui.painter().text(r.center(), Align2::CENTER_CENTER, &t, FontId::proportional(12.5), c);
                if resp.clicked() {
                    pick = Some(p);
                }
            }
        });
        if let Some(p) = pick {
            self.collab.page = p;
        }
    }

    // ------------------------------------------------------------ people

    fn collab_people_page(&mut self, ui: &mut egui::Ui) {
        let Some(mut l) = self.collab.live.take() else { return };
        let me = l.me.clone();
        let host = l.session().map(|s| s.host).unwrap_or_default();
        let (boss, rights, assign) = (l.may(roles::Perm::ManageSession, None), l.may(roles::Perm::ManagePermissions, None), l.may(roles::Perm::AssignTasks, None));
        let my_rank = l.person(&me).and_then(|p| l.lists.roles.iter().find(|r| r.id == p.role)).map_or(0, |r| r.rank);
        let mut puts: Vec<(&str, String, Option<serde_json::Value>)> = vec![];
        let mut act: Option<Act> = None;
        let mut dm = None;
        let mut admin = None;
        let mut goto = None;
        let people = l.people();
        for p in people.iter().filter(|p| p.state == PersonState::Waiting) {
            card(ui, true, |ui| {
                lbl(ui, &format!("{} möchte teilnehmen.", p.name));
                ui.horizontal(|ui| {
                    if btn(ui, "Einlassen", 0.0, if l.may(roles::Perm::Invite, None) { 1 } else { 2 }) {
                        puts.push(("Eingelassen", format!("m/user/{}", p.id), serde_json::to_value(Person { state: PersonState::Member, ..p.clone() }).ok()));
                    }
                    if btn(ui, "Ablehnen", 0.0, if boss { 0 } else { 2 }) {
                        admin = Some(Admin::Kick { user: p.id.clone(), ban: false });
                    }
                });
            });
        }
        let role_list: Vec<Role> = l.lists.roles.iter().filter(|r| r.id != roles::HOST && r.rank < my_rank).cloned().collect();
        for p in people.iter().filter(|p| p.state == PersonState::Member) {
            let peer = l.peers.iter().find(|q| q.user == p.id && q.online);
            let pres = peer.and_then(|q| l.presences.get(&q.num)).map(|x| x.0.clone());
            let r = card(ui, false, |ui| {
                ui.horizontal(|ui| {
                    avatar(ui, p, peer.is_some(), 28.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            lbl_bold(ui, &if p.id == me { format!("{} (du)", p.name) } else { p.name.clone() });
                            if !p.team.is_empty() {
                                small(ui, &p.team);
                            }
                        });
                        let role = l.lists.roles.iter().find(|r| r.id == p.role).map(|r| r.name.clone()).unwrap_or_default();
                        let what = match (&peer, &pres) {
                            (None, _) => "nicht verbunden".to_string(),
                            (_, Some(x)) => {
                                let d = crate::collab::project::doc_name(&l.rep.view, &x.doc).unwrap_or_default();
                                if let Some(k) = &x.editing {
                                    format!("bearbeitet {}", crate::collab::project::label(&l.rep.view, k))
                                } else if x.idle {
                                    format!("abwesend, {d}")
                                } else {
                                    format!("sieht {d} an")
                                }
                            }
                            _ if p.id == me => "verbunden".into(),
                            _ => "verbunden".into(),
                        };
                        small(ui, format!("{role}  ·  {what}{}", peer.filter(|q| q.user != host).map_or(String::new(), |q| format!("  ·  {} ms", q.rtt_ms))));
                    });
                });
                if p.id != me && peer.is_some() {
                    ui.horizontal(|ui| {
                        let f = l.follow.as_ref() == Some(&p.id);
                        if btn(ui, if f { "Nicht mehr folgen" } else { "Folgen" }, 0.0, 0) {
                            act = Some(Act::Follow(if f { String::new() } else { p.id.clone() }));
                        }
                        if btn(ui, "Nachricht", 0.0, 0) {
                            dm = Some(p.id.clone());
                        }
                        if btn(ui, "Anrufen", 0.0, if l.may(roles::Perm::Voice, None) { 0 } else { 2 }) {
                            let c = direct_id(&me, &p.id);
                            if !l.lists.chans.iter().any(|x| x.id == c) {
                                let n = Channel { id: c.clone(), name: "Direktnachricht".into(), kind: ChanKind::Direct, members: vec![me.clone(), p.id.clone()], about: None, pinned: vec![], voice: true };
                                puts.push(("Gespräch begonnen", format!("m/chan/{c}"), serde_json::to_value(n).ok()));
                            }
                            l.client.send(Up::Signal { to: Some(p.id.clone()), sig: Signal::Call(c.clone()) });
                            act = Some(Act::Talk(c));
                        }
                    });
                }
                let rank = l.lists.roles.iter().find(|r| r.id == p.role).map_or(0, |r| r.rank);
                if rights && p.id != host && p.id != me && rank < my_rank {
                    ui.horizontal(|ui| {
                        let names: Vec<&str> = role_list.iter().map(|r| r.name.as_str()).collect();
                        let mut i = role_list.iter().position(|r| r.id == p.role).unwrap_or(0);
                        if combo(ui, &format!("role{}", p.id), 200.0, &mut i, &names, true, None) {
                            puts.push(("Rolle vergeben", format!("m/user/{}", p.id), serde_json::to_value(Person { role: role_list[i].id.clone(), ..p.clone() }).ok()));
                        }
                        if btn(ui, "Rechte …", 0.0, 0) {
                            let old = l.lists.grants.iter().find(|g| g.who == p.id && g.scope == roles::ALL).cloned();
                            self.collab.form.grant = Some(old.unwrap_or(Grant { id: new_uid(), who: p.id.clone(), scope: roles::ALL.into(), allow: vec![], deny: vec![] }));
                        }
                    });
                }
                p.id.clone()
            });
            if boss && p.id != host && p.id != me {
                ui.interact(r.response.rect, ui.id().with(("pm", &p.id)), Sense::click()).context_menu(|ui| {
                    menu_spacing(ui);
                    if menu_row(ui, None, "Mikrofon für alle stumm schalten", "", peer.is_some(), peer.is_some_and(|q| q.gagged)).clicked() {
                        admin = Some(Admin::Gag { user: p.id.clone(), on: !peer.is_some_and(|q| q.gagged) });
                        ui.close_menu();
                    }
                    if menu_row(ui, None, "Verbindung trennen", "", peer.is_some(), false).clicked() {
                        admin = Some(Admin::Kick { user: p.id.clone(), ban: false });
                        ui.close_menu();
                    }
                    if menu_row(ui, None, "Aus der Sitzung entfernen", "", true, false).clicked() {
                        admin = Some(Admin::Kick { user: p.id.clone(), ban: true });
                        ui.close_menu();
                    }
                });
            }
        }
        // ---- who answers for what ----
        ui.add_space(6.0);
        lbl_bold(ui, "Zuständigkeit");
        let mut own = l.lists.own.clone();
        own.sort_by_key(|o| scope_label(&l, &o.scope));
        for o in &own {
            card(ui, self.collab.work.own_open.as_ref() == Some(&o.scope), |ui| {
                let open = self.collab.work.own_open.as_ref() == Some(&o.scope);
                let r = ui.horizontal(|ui| {
                    let (d, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(d.center(), 4.0, work_color(o.status));
                    lbl(ui, &scope_label(&l, &o.scope));
                    for u in &o.owners {
                        if let Some(p) = l.person(u) {
                            avatar(ui, &p, true, 18.0);
                        }
                    }
                });
                if ui.interact(r.response.rect, ui.id().with(&o.scope), Sense::click()).clicked() {
                    self.collab.work.own_open = (!open).then(|| o.scope.clone());
                }
                let mut line = o.status.label().to_string();
                if let Some(m) = o.maturity {
                    line.push_str(&format!("  ·  {}", m.label()));
                }
                if let Some(d) = o.due {
                    line.push_str(&format!("  ·  bis {}", crate::collab::server::stamp(d).get(..10).unwrap_or_default()));
                }
                small(ui, line);
                for (i, (u, until, why)) in o.requests.iter().enumerate() {
                    small(ui, format!("{} bittet um Zugriff: {why}", l.name_of(u)));
                    if assign || o.owners.contains(&me) {
                        ui.horizontal(|ui| {
                            let mut n = o.clone();
                            if btn(ui, "Erlauben", 0.0, 1) {
                                let r = n.requests.remove(i);
                                n.guests.retain(|g| g.0 != r.0);
                                n.guests.push((r.0, *until));
                                puts.push(("Zugriff erlaubt", roles::own_key(&o.scope), serde_json::to_value(&n).ok()));
                            } else if btn(ui, "Ablehnen", 0.0, 0) {
                                n.requests.remove(i);
                                puts.push(("Zugriff abgelehnt", roles::own_key(&o.scope), serde_json::to_value(&n).ok()));
                            }
                        });
                    }
                }
                if !open {
                    return;
                }
                let mut n = o.clone();
                let mine = o.owners.contains(&me);
                if assign {
                    for p in people.iter().filter(|p| p.state == PersonState::Member) {
                        let mut on = n.owners.contains(&p.id);
                        if check(ui, &mut on, p.name.as_str()).changed() {
                            n.owners.retain(|x| *x != p.id);
                            if on {
                                n.owners.push(p.id.clone());
                            }
                            n.status = if n.owners.is_empty() { Work::Unassigned } else if o.status == Work::Unassigned { Work::Assigned } else { o.status };
                        }
                    }
                }
                if assign || mine {
                    let names: Vec<&str> = Work::ALL.iter().map(|w| w.label()).collect();
                    let mut i = Work::ALL.iter().position(|w| *w == n.status).unwrap_or(0);
                    if combo(ui, "own_st", 190.0, &mut i, &names, true, None) {
                        n.status = Work::ALL[i];
                    }
                    let mut names = vec!["Reife: keine Angabe"];
                    names.extend(Maturity::ALL.iter().map(|m| m.label()));
                    let mut i = n.maturity.and_then(|m| Maturity::ALL.iter().position(|x| *x == m)).map_or(0, |i| i + 1);
                    if combo(ui, "own_mat", 190.0, &mut i, &names, true, None) {
                        n.maturity = i.checked_sub(1).map(|i| Maturity::ALL[i]);
                    }
                    work::due_edit(ui, "Fertig bis", &mut n.due);
                } else if !o.requests.iter().any(|r| r.0 == me) && !o.has(&me, now_ms()) && btn(ui, "Zugriff anfragen (8 Stunden)", 0.0, 0) {
                    n.requests.push((me.clone(), now_ms() + 8 * 3_600_000, "Mitarbeit".into()));
                }
                if n != *o {
                    puts.push(("Zuständigkeit geändert", roles::own_key(&o.scope), serde_json::to_value(&n).ok()));
                }
                ui.horizontal(|ui| {
                    if btn(ui, "Zeigen", 0.0, 0) {
                        goto = Some(o.scope.clone());
                    }
                    if assign && btn(ui, "Aufheben", 0.0, 0) {
                        puts.push(("Zuständigkeit aufgehoben", roles::own_key(&o.scope), None));
                    }
                });
            });
        }
        if assign {
            let mut s = std::mem::take(&mut self.collab.work.own_new);
            if s.is_empty() {
                s = roles::ALL.into();
            }
            ui.horizontal(|ui| {
                scope_pick(ui, &l, "own", &mut s);
                if btn(ui, "Zuweisen", 0.0, if own.iter().any(|o| o.scope == s) { 2 } else { 0 }) {
                    puts.push(("Zuständigkeit angelegt", roles::own_key(&s), serde_json::to_value(Ownership::new(&s)).ok()));
                    self.collab.work.own_open = Some(s.clone());
                }
            });
            self.collab.work.own_new = s;
            ui.add_space(6.0);
            lbl_bold(ui, "Bereiche");
            for a in l.lists.areas.clone() {
                ui.horizontal(|ui| {
                    lbl(ui, &format!("{}  ({})", a.name, a.members.len()));
                    if link(ui, "bearbeiten").clicked() {
                        self.collab.form.area = Some(a);
                    }
                });
            }
            if btn(ui, "Neuer Bereich …", 0.0, 0) {
                self.collab.form.area = Some(Area { id: new_uid(), name: String::new(), parent: None, members: vec![] });
            }
        }
        if rights {
            ui.add_space(6.0);
            lbl_bold(ui, "Rollen");
            ui.horizontal_wrapped(|ui| {
                for r in &role_list {
                    if link(ui, &r.name).clicked() {
                        self.collab.form.role = Some(r.clone());
                    }
                }
                if link(ui, "+ neue Rolle").clicked() {
                    self.collab.form.role = Some(Role { id: new_uid(), name: "Neue Rolle".into(), rank: 20, assigned_only: true, builtin: false, perms: vec![roles::Perm::View, roles::Perm::Chat] });
                }
            });
        }
        // ---- locks ----
        if !l.locks.is_empty() {
            ui.add_space(6.0);
            lbl_bold(ui, "Gerade gesperrt");
            for k in l.locks.clone() {
                ui.horizontal(|ui| {
                    small(ui, format!("{}: {}", l.name_of(&k.by), crate::collab::project::label(&l.rep.view, &k.key)));
                    if (k.by == me || boss) && link(ui, "freigeben").clicked() {
                        l.client.send(if k.by == me { Up::Unlock { key: k.key.clone() } } else { Up::MoveLock { key: k.key.clone(), to: String::new() } });
                    }
                });
            }
        }
        for (t, k, v) in puts {
            l.put(t, vec![(k, v)]);
        }
        if let Some(cmd) = admin {
            l.ask(|req| Up::Admin { req, cmd });
        }
        if let Some(Act::Follow(u)) = &act {
            l.follow = (!u.is_empty()).then(|| u.clone());
            act = None;
        }
        self.collab.live = Some(l);
        if let Some(a) = act {
            self.collab_act(a);
        }
        if let Some(u) = dm {
            self.collab_chat_with(&u);
        }
        if let Some(s) = goto {
            self.collab_show_scope(&s);
        }
    }

    /// Shows a scope: selects its components.
    pub fn collab_show_scope(&mut self, s: &str) {
        let Some(l) = &self.collab.live else { return };
        let area = s.strip_prefix("area/").and_then(|a| l.lists.areas.iter().find(|x| x.id == a)).map(|a| a.members.clone());
        match area {
            Some(m) => {
                let Some(r) = l.root() else { return };
                if !self.collab_open_doc(&r) {
                    return;
                }
                let ids: Vec<u64> = m.iter().filter_map(|k| k.rsplit('/').next()?.parse().ok()).collect();
                self.tree_selection = ids.clone();
                self.selection = ids.into_iter().map(Pick::Feature).collect();
                self.zoom_to(&self.selection.clone());
            }
            None if s == roles::ALL => {
                if let Some(r) = l.root() {
                    self.collab_open_doc(&r);
                }
            }
            None => self.collab_find(s),
        }
    }

    // ------------------------------------------------------------ voice

    fn collab_voice_page(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.collab.live else { return };
        if !l.session().is_some_and(|s| s.voice) {
            note(ui, "Der Host hat Sprache in dieser Sitzung ausgeschaltet.");
            return;
        }
        if !l.may(roles::Perm::Voice, None) {
            note(ui, "Sprache ist dir in dieser Sitzung nicht erlaubt.");
            return;
        }
        let me = l.me.clone();
        let mut talk: Option<Option<String>> = None;
        let mut set: Option<Box<dyn FnOnce(&mut Settings)>> = None;
        let st = l.voice.as_ref().map(|v| v.status());
        let cur = l.voice.as_ref().map(|v| v.settings.lock().unwrap_or_else(|e| e.into_inner()).clone());
        lbl_bold(ui, "Kanäle");
        for c in l.lists.chans.iter().filter(|c| c.voice) {
            let on = l.talk.as_ref() == Some(&c.id);
            card(ui, on, |ui| {
                ui.horizontal(|ui| {
                    lbl(ui, &chat::chan_name(l, c));
                    if btn(ui, if on { "Verlassen" } else { "Sprechen" }, 0.0, if on { 0 } else { 1 }) {
                        talk = Some((!on).then(|| c.id.clone()));
                    }
                });
                for p in l.peers.iter().filter(|p| p.online && p.voice.as_ref() == Some(&c.id)) {
                    let Some(who) = l.person(&p.user) else { continue };
                    ui.horizontal(|ui| {
                        let level = if p.user == me { st.as_ref().filter(|s| s.sending).map_or(0.0, |s| s.level) } else { st.as_ref().and_then(|s| s.speakers.get(&p.num).copied()).unwrap_or(0.0) };
                        let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                        if level > 0.05 {
                            ui.painter().circle_filled(r.center(), 12.0, GREEN);
                        }
                        paint_avatar(ui.painter(), r.center(), &who, true, 20.0);
                        lbl(ui, &who.name);
                        small(ui, if p.gagged { "stumm geschaltet" } else if p.muted { "Mikrofon aus" } else if p.deaf { "hört nicht zu" } else { "" });
                        if p.user != me {
                            if let Some(s) = &cur {
                                let mut g = s.gains.get(&p.num).copied().unwrap_or(1.0);
                                let num = p.num;
                                if ui.add(egui::Slider::new(&mut g, 0.0..=2.0).show_value(false)).on_hover_text("Lautstärke dieser Person").changed() {
                                    set = Some(Box::new(move |s| {
                                        s.gains.insert(num, g);
                                    }));
                                }
                            }
                        }
                    });
                }
            });
        }
        if let (Some(s), Some(st)) = (&cur, &st) {
            hline(ui);
            ui.horizontal(|ui| {
                if btn(ui, if s.mic { "Mikrofon ausschalten" } else { "Mikrofon einschalten" }, 0.0, if s.mic { 0 } else { 1 }) {
                    let on = !s.mic;
                    set = Some(Box::new(move |s| (s.mic, s.muted) = (on, false)));
                }
                if btn(ui, if s.deaf { "Wieder zuhören" } else { "Nicht zuhören" }, 0.0, 0) {
                    let d = !s.deaf;
                    set = Some(Box::new(move |s| s.deaf = d));
                }
            });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, Color32::from_rgb(226, 230, 234));
            ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * st.level, r.height())), 3.0, if st.sending { GREEN } else { Color32::from_rgb(150, 156, 164) });
            small(ui, if !st.mic_open { "Das Mikrofon ist aus. Es wird nichts aufgenommen." } else if st.sending { "Du bist zu hören." } else { "Mikrofon an, gerade wird nichts gesendet." });
            if let Some(e) = &st.error {
                super::super::dlgkit::error(ui, e);
            }
            small(ui, format!("Verlust {:.1} %, Puffer {} ms", st.loss * 100.0, st.delay_ms).replace('.', ","));
            let mut push = s.push;
            ui.horizontal(|ui| {
                if choice(ui, push, format!("Taste halten ({})", super::super::navinput::hint(ui.ctx(), super::super::keymap::Act::CollabTalk))).clicked() {
                    push = true;
                }
                if choice(ui, !push, "Sprache erkennen").clicked() {
                    push = false;
                }
            });
            if push != s.push {
                self.collab.prefs.push = push;
                set = Some(Box::new(move |s| s.push = push));
            }
            let mut v = s.clone();
            if !push {
                ui.add(egui::Slider::new(&mut v.gate, 0.0..=0.2).show_value(false).text("Schwelle"));
            }
            ui.add(egui::Slider::new(&mut v.mic_gain, 0.0..=3.0).show_value(false).text("Mikrofon"));
            ui.add(egui::Slider::new(&mut v.volume, 0.0..=2.0).show_value(false).text("Lautstärke"));
            check(ui, &mut v.noise, "Geräusche unterdrücken");
            check(ui, &mut v.echo, "Echo unterdrücken");
            check(ui, &mut v.test, "Sich selbst hören (nichts wird gesendet)");
            let w = &mut self.collab.work;
            if w.devices.is_none() && w.devices_job.is_none() {
                // asking the system for its devices can take a moment
                let (tx, rx) = std::sync::mpsc::channel();
                w.devices_job = Some(rx);
                let _ = std::thread::Builder::new().name("collab-devices".into()).spawn(move || tx.send(voice::devices()));
            }
            if let Some(d) = w.devices_job.as_ref().and_then(|j| j.try_recv().ok()) {
                w.devices = Some(d);
            }
            let (ins, outs) = w.devices.clone().unwrap_or_default();
            for (t, list, sel) in [("Mikrofon", ins, &mut v.input), ("Ausgabe", outs, &mut v.output)] {
                super::super::dlgkit::list(("dev", t)).width(230.0).selected_text(format!("{t}: {}", sel.as_deref().unwrap_or("wie im System"))).show_ui(ui, |ui| {
                    if ui.selectable_label(sel.is_none(), "wie im System").clicked() {
                        *sel = None;
                    }
                    for d in list {
                        if ui.selectable_label(sel.as_ref() == Some(&d), &d).clicked() {
                            *sel = Some(d);
                        }
                    }
                });
            }
            if set.is_none() && v != *s {
                let p = &mut self.collab.prefs;
                (p.gate, p.mic_gain, p.volume, p.noise, p.echo, p.input, p.output) = (v.gate, v.mic_gain, v.volume, v.noise, v.echo, v.input.clone(), v.output.clone());
                set = Some(Box::new(move |s| *s = Settings { mic: s.mic, muted: s.muted, deaf: s.deaf, pushed: s.pushed, gains: s.gains.clone(), ..v }));
            }
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        } else {
            note(ui, "Beim Eintritt in einen Kanal ist das Mikrofon aus. Gespräche werden nicht aufgenommen.");
        }
        if let Some(t) = talk {
            self.collab_talk(t);
        } else if let Some(f) = set {
            self.collab_sound(f);
        }
    }

    pub fn collab_toggle(&mut self) {
        if self.collab.on() {
            self.collab.show = !self.collab.show;
        } else if !self.creo.home {
            self.tab = Tab::Collab;
        }
    }

    /// Microphone on or off; it never goes on outside a voice channel.
    pub fn collab_mic(&mut self) {
        let Some(on) = self.collab.live.as_ref().and_then(|l| l.voice.as_ref()).map(|v| {
            let s = v.settings.lock().unwrap_or_else(|e| e.into_inner());
            s.mic && !s.muted
        }) else {
            if self.collab.on() {
                self.say("Zuerst einen Sprachkanal betreten (Arbeitsbereich ▸ Sprache).", MsgKind::Info);
            }
            return;
        };
        self.collab_sound(|s| (s.mic, s.muted) = (!on, false));
        self.say(if on { "Mikrofon aus." } else { "Mikrofon an." }, MsgKind::Info);
    }

    /// The window is asked to close: leaves the session first. True while that is being asked.
    pub fn collab_closing(&mut self) -> bool {
        if !self.collab.on() {
            return false;
        }
        if self.questions.is_empty() {
            self.collab_ask_end(true);
        }
        true
    }

    pub fn collab_status_width(&self) -> f32 {
        if self.collab.on() { 380.0 } else { 0.0 }
    }

    /// Hold to talk, Esc to stop following.
    pub fn collab_keys(&mut self, ctx: &egui::Context) {
        if !self.collab.on() {
            return;
        }
        let typing = ctx.wants_keyboard_input();
        let down = !typing && ctx.input(|i| i.key_down(egui::Key::Q) && i.modifiers.is_none() && i.focused);
        let was = self.collab.live.as_ref().and_then(|l| l.voice.as_ref()).map(|v| {
            let s = v.settings.lock().unwrap_or_else(|e| e.into_inner());
            (s.push && s.mic, s.pushed)
        });
        if let Some((true, p)) = was {
            if p != down {
                if let Some(v) = self.collab.live.as_ref().and_then(|l| l.voice.as_ref()) {
                    v.change(|s| s.pushed = down);
                }
            }
        }
        if !typing && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.collab.note = None;
            if let Some(l) = &mut self.collab.live {
                l.follow = None;
            }
        }
    }

    // ------------------------------------------------------------ status bar

    /// Host, connection, state, revision, microphone: right to left.
    pub fn collab_status(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.collab.live else { return };
        let (c, t) = match &l.state {
            State::Online if l.rep.synced && l.rep.pending.is_empty() => (GREEN, "Synchron".to_string()),
            State::Online if l.rep.synced => (AMBER, format!("{} Änderungen unterwegs", l.pending())),
            State::Online | State::Connecting | State::Waiting => (AMBER, l.state_label()),
            _ => (RED, l.state_label()),
        };
        let host = l.session().map(|s| l.name_of(&s.host)).unwrap_or_default();
        let n = l.peers.iter().filter(|p| p.online).count();
        let role = l.person(&l.me).and_then(|p| l.lists.roles.iter().find(|r| r.id == p.role)).map(|r| r.name.clone()).unwrap_or_default();
        let mic = l.voice.as_ref().map(|v| {
            let s = v.settings.lock().unwrap_or_else(|e| e.into_inner());
            (s.mic && !s.muted, s.push)
        });
        let mut tip = format!("Host: {host}\nVerbindung: {}\nTeilnehmer: {n}\nRevision {} (Eintrag {})\nNicht bestätigt: {}\nRolle: {role}", l.state_label(), l.rep.rev, l.rep.seq, l.pending());
        if let Some(r) = l.rtt {
            tip.push_str(&format!("\nAntwortzeit: {} ms", r.as_millis()));
        }
        if let Some(k) = l.holding() {
            tip.push_str(&format!("\nDu bearbeitest: {}", crate::collab::project::label(&l.rep.view, k)));
        }
        let who: Vec<Person> = l.peers.iter().filter(|p| p.online).filter_map(|p| l.person(&p.user)).collect();
        let rev = l.rep.rev;
        let chan = l.talk.as_ref().and_then(|t| l.lists.chans.iter().find(|c| c.id == *t)).map(|c| chat::chan_name(l, c));
        let (sep, _) = ui.allocate_exact_size(vec2(5.0, 32.0), Sense::hover());
        ui.painter().line_segment([sep.center_top(), sep.center_bottom()], Stroke::new(1.0_f32, SEP));
        let mut sound = None;
        if let Some((on, push)) = mic {
            let t = format!("{}{}", chan.unwrap_or_default(), if on { if push { "  ·  Taste halten" } else { "  ·  Mikrofon an" } } else { "  ·  Mikrofon aus" });
            if link(ui, RichText::new(t).size(12.0).color(if on { RED } else { LABEL })).on_hover_text("Mikrofon ein- oder ausschalten").clicked() {
                sound = Some(!on);
            }
        }
        let r = ui
            .allocate_ui_with_layout(vec2(ui.available_width().min(330.0), 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                // laid out from the right: the text comes last
                for p in who.iter().take(6).rev() {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    paint_avatar(ui.painter(), r.center(), p, true, 19.0);
                }
                if who.len() > 6 {
                    ui.label(RichText::new(format!("+{}", who.len() - 6)).size(12.0).color(LABEL));
                }
                ui.label(RichText::new(format!("{t}  ·  Rev. {rev}")).size(12.0).color(LABEL));
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 20.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.5, c);
            })
            .response
            .interact(Sense::click())
            .on_hover_text(tip);
        if r.clicked() {
            self.collab.show = !self.collab.show;
        }
        if let Some(on) = sound {
            self.collab_sound(|s| (s.mic, s.muted) = (on, false));
        }
    }

    // ------------------------------------------------------------ model tree

    /// Small signs at the right end of a row of the tree.
    pub fn collab_mark(&self, ui: &egui::Ui, row: Rect, id: u64, comp: bool) {
        let Some(l) = self.collab.live.as_ref().filter(|l| l.opened && l.attached) else { return };
        let Some(root) = l.root() else { return };
        let key = if comp { format!("d/{root}/c/{id}") } else { format!("d/{}/f/{id}", if self.asm_view().is_some() { &root } else { &self.data.uid }) };
        // the part behind a component counts as well
        let part = if comp { l.rep.view.get(&key).and_then(|e| e.val["part"].as_str().map(str::to_string)) } else { None };
        let mut x = row.right().min(ui.clip_rect().right()) - 10.0;
        let y = row.center().y;
        let p = ui.painter();
        let about = |k: &str| k == key || part.as_ref().is_some_and(|d| doc_of(k) == Some(d));
        let mut tips: Vec<String> = vec![];
        // locked or being edited
        if let Some(k) = l.locks.iter().find(|k| about(&k.key)) {
            if let Some(w) = l.person(&k.by) {
                paint_avatar(p, pos2(x, y), &w, true, 15.0);
                p.circle_stroke(pos2(x, y), 8.5, Stroke::new(1.4_f32, RED));
                tips.push(format!("{} bearbeitet das gerade", w.name));
                x -= 20.0;
            }
        } else if let Some(o) = comp.then(|| roles::owners(&l.rep.view, &key)).and_then(|o| o.first().cloned()) {
            if let Some(w) = l.person(&o) {
                p.circle_filled(pos2(x, y), 4.5, overlay::rgb(w.color));
                tips.push(format!("Zuständig: {}", w.name));
                x -= 14.0;
            }
        }
        let sign = |x: &mut f32, t: &str, c: Color32| {
            p.text(pos2(*x, y), Align2::CENTER_CENTER, t, FontId::proportional(11.0), c);
            *x -= 14.0;
        };
        if l.rep.pending.iter().any(|q| q.txn.ops.iter().any(|o| about(o.key()))) {
            sign(&mut x, "↑", AMBER);
            tips.push("Noch nicht vom Host bestätigt".into());
        }
        if l.drafts.iter().any(|q| q.pending.txn.ops.iter().any(|o| about(o.key()))) {
            sign(&mut x, "!", RED);
            tips.push("Eine eigene Änderung wartet auf eine Entscheidung".into());
        }
        let notes = l.lists.notes.iter().filter(|n| n.resolved.is_none() && n.at.to.key().is_some_and(about)).count();
        if notes > 0 {
            sign(&mut x, "✎", Color32::from_rgb(38, 122, 206));
            tips.push(format!("{notes} offene Anmerkungen"));
        }
        let issue = l.lists.tasks.iter().filter(|t| !t.finished() && t.kind == TaskKind::Issue && t.links.iter().any(|k| k.to.key().is_some_and(about))).count();
        if issue > 0 {
            sign(&mut x, "⚠", AMBER);
            tips.push(format!("{issue} offene Probleme"));
        }
        if let Some(r) = l.lists.reviews.iter().find(|r| (r.scope == key || part.as_ref().is_some_and(|d| r.scope == format!("D/{d}"))) && r.state != ReviewState::Withdrawn) {
            let ok = r.state == ReviewState::Approved && l.review_ok(r);
            sign(&mut x, if ok { "✔" } else { "?" }, if ok { GREEN } else { AMBER });
            tips.push(format!("Prüfung {}: {}{}", r.no, r.state.label(), if r.state == ReviewState::Approved && !ok { ", seitdem geändert" } else { "" }));
        }
        if tips.is_empty() {
            return;
        }
        let zone = Rect::from_min_max(pos2(x + 4.0, row.top()), pos2(row.right(), row.bottom()));
        if ui.rect_contains_pointer(zone) {
            egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), egui::Id::new(("collab_mark", id)), |ui| {
                for t in tips {
                    ui.label(t);
                }
            });
        }
    }

    // ------------------------------------------------------------ conflicts

    fn collab_conflicts_page(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.collab.live else { return };
        if l.drafts.is_empty() {
            note(ui, "Alles, was du geändert hast, ist im gemeinsamen Projekt. Hier erscheinen Änderungen, die der Host nicht übernehmen konnte, und Arbeit ohne Verbindung.");
            return;
        }
        let approve = l.may(roles::Perm::Approve, None);
        let mut go: Option<(String, bool, bool)> = None;
        let mut goto = None;
        let mut ask = None;
        for d in &l.drafts {
            let id = d.id().to_string();
            card(ui, false, |ui| {
                lbl_bold(ui, &d.pending.txn.label);
                small(ui, format!("{}{}", clock(d.pending.time), if d.recovered { "  ·  vom letzten Mal" } else if d.pending.offline { "  ·  ohne Verbindung gemacht" } else { "" }));
                if let Some(r) = &d.reject {
                    ui.add(egui::Label::new(RichText::new(format!("{}: {}", r.why.label(), r.text)).size(12.5).color(RED)).wrap());
                    for c in r.items.iter().filter(|c| !c.text.is_empty()).take(6) {
                        small(ui, format!("{}: {}", crate::collab::project::label(&l.rep.view, &c.key), c.text));
                    }
                }
                let clash = l.rep.overlaps(d);
                for o in &d.pending.txn.ops {
                    let k = o.key();
                    let c = clash.iter().find(|c| c.key == k);
                    ui.horizontal_wrapped(|ui| {
                        let t = crate::collab::project::label(&l.rep.view, k);
                        if link(ui, RichText::new(t).size(12.5)).clicked() {
                            goto = Some(k.to_string());
                        }
                        small(ui, match (c, o) {
                            (Some(c), _) => format!("{} von {}", c.text, l.name_of(&c.by)),
                            (None, Op::Del { .. }) => "wird gelöscht".into(),
                            _ => "passt weiterhin".into(),
                        });
                    });
                    let Some(c) = c else { continue };
                    let mine = if let Op::Put { val, .. } = o { Some(val) } else { None };
                    egui::Grid::new(("cf", &id, k)).num_columns(3).spacing(vec2(10.0, 2.0)).show(ui, |ui| {
                        for h in ["", "jetzt im Projekt", "deine Änderung"] {
                            lbl_dim(ui, h);
                        }
                        ui.end_row();
                        let (a, b) = (c.theirs.as_deref().cloned().unwrap_or_default(), mine.map(|m| (**m).clone()).unwrap_or_default());
                        for (f, x, y) in crate::collab::compare::value_diff(&a, &b).into_iter().take(8) {
                            small(ui, compare::path_label(&f));
                            small(ui, live::short_value(&x));
                            small(ui, live::short_value(&y));
                            ui.end_row();
                        }
                    });
                    let cur = self.collab.work.choose.entry((id.clone(), k.to_string())).or_insert(Choice::Theirs);
                    ui.horizontal(|ui| {
                        for (v, t) in [(Choice::Theirs, "Projektstand"), (Choice::Mine, "Meine"), (Choice::Both, "Zusammenführen")] {
                            if choice(ui, *cur == v, t).clicked() {
                                *cur = v;
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if btn(ui, "Übernehmen", 0.0, if l.online() { 1 } else { 2 }) {
                        go = Some((id.clone(), false, false));
                    }
                    if approve && d.reject.as_ref().is_some_and(|r| r.why == crate::collab::authority::Why::Regen) && btn(ui, "Trotz Fehler übernehmen", 0.0, 0) {
                        go = Some((id.clone(), true, false));
                    }
                    if btn(ui, "Verwerfen", 0.0, 0) {
                        ask = Some((id.clone(), d.pending.txn.label.clone()));
                    }
                });
            });
        }
        if let Some((id, force, drop)) = go {
            let ch = self.collab.work.choose.iter().filter(|(k, _)| k.0 == id).map(|(k, v)| (k.1.clone(), *v)).collect();
            self.collab.work.choose.retain(|k, _| k.0 != id);
            self.collab_resolve(&id, &ch, force, drop);
        }
        if let Some((id, t)) = ask {
            self.ask("Änderung verwerfen", format!("„{t}“ endgültig verwerfen?"), &["Verwerfen", "Abbrechen"], move |app| app.collab_resolve(&id, &Default::default(), false, true));
        }
        if let Some(k) = goto {
            self.collab_find(&k);
        }
    }

    // ------------------------------------------------------------ activity

    fn collab_activity_page(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &mut self.collab.live else { return };
        if self.collab.history_req.is_none() && !self.collab.history_end && l.history.len() < 100 && l.online() {
            let before = l.history.first().map_or(u64::MAX, |h| h.seq);
            self.collab.history_req = Some(l.ask(|req| Up::History { req, before, count: 200 }));
        }
        let w = &mut self.collab.work;
        ui.add(edit(&mut w.find).hint_text("Suchen in Verlauf, Aufgaben, Chat, Wissen").desired_width(f32::INFINITY));
        let mut report = false;
        ui.horizontal(|ui| {
            check(ui, &mut w.only_cad, "Nur Modelländerungen");
            report = btn(ui, "Bericht sichern …", 0.0, 0);
        });
        // where most was changed lately
        let day = now_ms().saturating_sub(24 * 3_600_000);
        let mut heat: std::collections::HashMap<&str, usize> = Default::default();
        for h in l.history.iter().filter(|h| h.time > day && h.is_cad()) {
            for d in h.keys.iter().filter_map(|k| doc_of(k)).collect::<HashSet<_>>() {
                *heat.entry(d).or_default() += 1;
            }
        }
        let mut heat: Vec<_> = heat.into_iter().filter_map(|(d, n)| Some((crate::collab::project::doc_name(&l.rep.view, d)?, n))).collect();
        heat.sort_by_key(|h| std::cmp::Reverse(h.1));
        let mut open = None;
        let q = w.find.trim().to_lowercase();
        if q.is_empty() && !heat.is_empty() {
            lbl_bold(ui, "Am meisten geändert (24 Stunden)");
            let max = heat[0].1 as f32;
            for (n, c) in heat.iter().take(6) {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(90.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * *c as f32 / max, 12.0)), 2.0, Color32::from_rgb(230, 126, 20));
                    small(ui, format!("{n}  ({c})"));
                });
            }
            hline(ui);
        }
        if !q.is_empty() {
            let hit = |t: &str| t.to_lowercase().contains(&q);
            for t in l.lists.tasks.iter().filter(|t| hit(&t.title) || hit(&t.text)).take(20) {
                if link(ui, format!("Aufgabe #{} {}", t.no, t.title)).clicked() {
                    open = Some(Act::Page(Page::Tasks));
                    w.task_open = Some(t.id.clone());
                }
            }
            for m in l.lists.msgs.values().flatten().filter(|m| !m.deleted && hit(&m.text)).take(20) {
                if link(ui, format!("{}: {}", l.name_of(&m.by), m.text.chars().take(60).collect::<String>())).clicked() {
                    open = Some(Act::Chat(m.chan.clone()));
                    self.collab.chat.chan = m.chan.clone();
                }
            }
            for p in l.lists.pages.iter().filter(|p| hit(&p.title) || hit(&p.text)).take(20) {
                if link(ui, format!("{}: {}", p.kind.label(), p.title)).clicked() {
                    w.page = Some(p.clone());
                }
            }
            hline(ui);
        }
        let mut back = None;
        let mut undo = None;
        let restore = l.may(roles::Perm::ManageVersions, None);
        for h in l.history.iter().rev().filter(|h| (!w.only_cad || h.is_cad()) && !matches!(h.origin, Origin::Meta if q.is_empty() && h.keys.iter().all(|k| k.starts_with("m/msg/") || k.starts_with("m/chan/")))).filter(|h| q.is_empty() || h.label.to_lowercase().contains(&q) || l.name_of(&h.by).to_lowercase().contains(&q)).take(300) {
            let r = ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                if let Some(p) = l.person(&h.by) {
                    paint_avatar(ui.painter(), r.center(), &p, true, 16.0);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    lbl(ui, &h.label);
                    small(ui, format!("{}  ·  {}{}", clock(h.time), l.name_of(&h.by), if h.is_cad() { format!("  ·  Rev. {}", h.rev) } else { String::new() }));
                });
            });
            let r = ui.interact(r.response.rect, ui.id().with(h.seq), Sense::click());
            let keys: Vec<String> = h.keys.iter().filter(|k| !is_meta(k)).take(12).map(|k| crate::collab::project::label(&l.rep.view, k)).collect();
            let r = if keys.is_empty() { r } else { r.on_hover_text(keys.join("\n")) };
            if h.is_cad() {
                r.context_menu(|ui| {
                    menu_spacing(ui);
                    let mut item = |t: &str, on: bool| {
                        let c = menu_row(ui, None, t, "", on, false).clicked();
                        if c {
                            ui.close_menu();
                        }
                        c
                    };
                    if item("Mit jetzt vergleichen", true) {
                        back = Some((h.seq, h.rev, false));
                    }
                    if item("Diese Änderung rückgängig machen", true) {
                        undo = Some(h.seq);
                    }
                    if item("Projekt auf diesen Stand zurücksetzen …", restore) {
                        back = Some((h.seq, h.rev, true));
                    }
                });
            }
        }
        if !self.collab.history_end && self.collab.history_req.is_none() && btn(ui, "Ältere laden", 0.0, 0) {
            let before = l.history.first().map_or(u64::MAX, |h| h.seq);
            self.collab.history_req = Some(l.ask(|req| Up::History { req, before, count: 300 }));
        }
        if let Some(s) = undo {
            l.client.send(Up::Undo { id: new_uid(), redo: false, target: Some(s) });
        }
        if report {
            if let Some((n, t)) = self.collab_report_text() {
                self.collab_save_text("Bericht sichern", "md", &n, t);
            }
        }
        match back {
            Some((seq, rev, false)) => self.collab_compare_with(seq, format!("Revision {rev}"), roles::ALL),
            Some((seq, rev, true)) => self.collab_ask_restore(seq, format!("Revision {rev}"), roles::ALL),
            None => {}
        }
        if let Some(a) = open {
            self.collab_act(a);
        }
    }

    /// The list of differences beside the graphics window.
    pub(super) fn collab_compare_ui(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.collab.compare.take() else { return };
        let mut find = None;
        let nums = c.numbers();
        let open = Dlg::new("collab_diff", "Vergleich").at(pos2(12.0, 330.0)).width(400.0).show(ctx, |ui| {
            lbl_bold(ui, &format!("{}  →  {}", c.title[0], c.title[1]));
            if let Some(e) = &c.error {
                super::super::dlgkit::error(ui, e);
                return;
            }
            let Some((v, n)) = nums else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    lbl(ui, "Beide Stände werden berechnet …");
                });
                return;
            };
            ui.horizontal(|ui| {
                if choice(ui, !c.beside, "Übereinander").clicked() {
                    c.beside = false;
                }
                if choice(ui, c.beside, "Nebeneinander").clicked() {
                    c.beside = true;
                    self.fit_pending = true;
                }
            });
            ui.horizontal(|ui| {
                check(ui, &mut c.show[0], format!("Entfernt ({})", n[0]));
                check(ui, &mut c.show[1], format!("Neu ({})", n[1]));
                check(ui, &mut c.show[2], format!("Geändert ({})", n[2]));
            });
            small(ui, format!("Volumen {:.1} → {:.1} cm³ ({:+.1})", v[0] / 1e3, v[1] / 1e3, (v[1] - v[0]) / 1e3).replace('.', ","));
            if let Some(s) = &c.sides {
                for (i, x) in s.iter().enumerate() {
                    for e in x.errors.iter().take(3) {
                        super::super::dlgkit::error(ui, &format!("{}: {e}", c.title[i]));
                    }
                }
            }
            hline(ui);
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                if c.diffs.is_empty() {
                    lbl_dim(ui, "Keine Unterschiede.");
                }
                for d in c.diffs.iter().take(400) {
                    let col = match d.what {
                        What::Added => GREEN,
                        What::Removed => RED,
                        What::Changed => AMBER,
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(d.what.label()).size(12.0).color(col));
                        if link(ui, RichText::new(&d.label).size(12.5)).clicked() {
                            find = Some(d.key.clone());
                        }
                    });
                    for (f, a, b) in d.fields.iter().take(6) {
                        small(ui, format!("     {}: {} → {}", compare::path_label(f), live::short_value(a), live::short_value(b)));
                    }
                    if d.fields.len() > 6 {
                        small(ui, format!("     und {} weitere", d.fields.len() - 6));
                    }
                }
            });
        });
        if open {
            self.collab.compare = Some(c);
        }
        if let Some(k) = find {
            self.collab.compare = None;
            self.collab_find(&k);
        }
    }
}

use super::super::dlgkit::Dlg;
