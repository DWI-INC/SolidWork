//! Tasks (list, board, timeline), annotations, reviews, versions and branches, knowledge and
//! shared results.

use super::super::dlgkit::{btn, check, combo, edit, error, field, footer, hline, lbl, lbl_bold, lbl_dim, tabs, Dlg};
use super::super::ribbon::theme::*;
use super::chat::clock;
use super::dlg::{avatar, note, paint_avatar, row, scope_pick, link};
use super::side::{card, work_color};
use super::*;
use crate::collab::compare;
use crate::collab::meta::Page as Sheet;
use crate::collab::project::{self, Project};
use crate::collab::replica::Choice;
use crate::collab::server::stamp;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Stroke};
use std::collections::HashMap;

#[derive(Default)]
pub struct WorkUi {
    pub own_open: Option<String>,
    pub own_new: String,
    pub view_name: Option<String>,
    pub devices: Option<(Vec<String>, Vec<String>)>,
    pub devices_job: Option<Receiver<(Vec<String>, Vec<String>)>>,
    /// how refused entries are settled: draft, entity
    pub choose: HashMap<(String, Key), Choice>,
    pub find: String,
    pub only_cad: bool,
    pub task_open: Option<Uid>,
    pub page: Option<Sheet>,
    pub task: Option<Task>,
    task_new: String,
    mine: bool,
    done: bool,
    /// the board or timeline is open: 0 board, 1 timeline
    pub board: Option<usize>,
    drag: Option<Uid>,
    zoom: f32,
    review: Option<Review>,
    vote: String,
    version: Option<Version>,
    branch: Option<(String, String)>,
    from: Option<(u64, String)>,
    pub report: Option<Uid>,
    freeze_scope: String,
    tmpl: usize,
}

/// A day as text; an empty field clears it.
pub fn due_edit(ui: &mut egui::Ui, label: &str, d: &mut Option<u64>) {
    let id = ui.id().with(("due", label));
    let shown = d.map_or(String::new(), |t| stamp(t).get(..10).unwrap_or_default().to_string());
    let mut t = ui.data(|x| x.get_temp::<String>(id)).unwrap_or_else(|| shown.clone());
    row(ui, label, |ui| {
        let r = ui.add_sized(vec2(110.0, 28.0), edit(&mut t).hint_text("JJJJ-MM-TT"));
        if r.has_focus() {
            ui.data_mut(|x| x.insert_temp(id, t.clone()));
        }
        if r.lost_focus() {
            ui.data_mut(|x| x.remove::<String>(id));
            if t.trim().is_empty() {
                *d = None;
            } else if let Some(v) = day(&t) {
                *d = Some(v);
            }
        }
        for (n, days) in [("heute", 0), ("+1 Tag", 1), ("+1 Woche", 7)] {
            if link(ui, n).clicked() {
                *d = Some(d.filter(|_| days > 0).unwrap_or_else(now_ms) + days * 86_400_000);
                ui.data_mut(|x| x.remove::<String>(id));
            }
        }
    });
}

/// End of the day named by "2026-05-31" or "31.5.2026".
pub fn day(s: &str) -> Option<u64> {
    use chrono::{Local, NaiveDate, TimeZone};
    let s = s.trim();
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").or_else(|_| NaiveDate::parse_from_str(s, "%d.%m.%Y")).ok()?;
    let t = Local.from_local_datetime(&d.and_hms_opt(18, 0, 0)?).earliest()?;
    u64::try_from(t.timestamp_millis()).ok()
}

fn small(ui: &mut egui::Ui, t: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(t).size(12.0).color(LABEL)).wrap());
}

fn prio(p: Priority) -> &'static str {
    match p {
        Priority::Low => "↓",
        Priority::Normal => "",
        Priority::High => "↑",
        Priority::Urgent => "‼",
    }
}

fn links(ui: &mut egui::Ui, l: &Live, list: &[Link], goto: &mut Option<Link>) {
    for k in list {
        let t = match freshness(&l.rep.view, k) {
            Fresh::Current => format!("⌖ {}", k.label),
            Fresh::Changed => format!("⌖ {}  (inzwischen geändert)", k.label),
            Fresh::Gone => format!("⌖ {}  (gibt es nicht mehr)", k.label),
        };
        if link(ui, RichText::new(t).size(12.5)).clicked() {
            *goto = Some(k.clone());
        }
    }
}

impl Live {
    /// Whether an approval still belongs to what is in the project now.
    pub fn review_ok(&self, r: &Review) -> bool {
        let key = (r.id.clone(), self.rep.rev, self.rep.pending.len());
        let mut c = self.review_cache.borrow_mut();
        if let Some(b) = c.get(&key) {
            return *b;
        }
        if c.len() > 500 {
            c.clear();
        }
        let b = crate::collab::policy::review_current(&self.rep.base, r);
        c.insert(key, b);
        b
    }
}

impl App {
    // ------------------------------------------------------------ tasks

    pub(super) fn collab_tasks_page(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &mut self.collab.live else { return };
        let w = &mut self.collab.work;
        let me = l.me.clone();
        ui.horizontal(|ui| {
            if btn(ui, "Tafel", 0.0, 0) {
                w.board = Some(0);
            }
            if btn(ui, "Zeitplan", 0.0, 0) {
                w.board = Some(1);
            }
            check(ui, &mut w.mine, "Nur meine");
            check(ui, &mut w.done, "Erledigte");
        });
        let may = l.may(roles::Perm::CreateTasks, None);
        let mut new = None;
        ui.horizontal(|ui| {
            let r = ui.add_enabled(may, edit(&mut w.task_new).hint_text("Neue Aufgabe …").desired_width((ui.available_width() - 102.0).max(60.0)));
            let go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (btn(ui, "Anlegen", 0.0, if may && !w.task_new.trim().is_empty() { 1 } else { 2 }) || go) && !w.task_new.trim().is_empty() {
                new = Some(Task::new(TaskKind::Task, w.task_new.trim()));
                w.task_new.clear();
            }
        });
        let tasks = l.lists.tasks.clone();
        let mut open = None;
        for t in tasks.iter().filter(|t| (!w.mine || t.assignees.contains(&me)) && (w.done || !t.finished())) {
            let sel = w.task_open.as_ref() == Some(&t.id);
            let r = card(ui, sel, |ui| {
                ui.horizontal(|ui| {
                    let (d, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(d.center(), 4.0, work_color(t.status));
                    ui.add(egui::Label::new(RichText::new(format!("{} #{} {}", prio(t.priority), t.no, t.title)).size(13.0).color(TEXT)).wrap());
                });
                ui.horizontal(|ui| {
                    small(ui, format!("{}  ·  {}", t.kind.label(), t.status.label()));
                    if let Some(d) = t.due {
                        let late = d < now_ms() && !t.finished();
                        ui.label(RichText::new(format!("bis {}", stamp(d).get(..10).unwrap_or_default())).size(12.0).color(if late { Color32::from_rgb(200, 36, 28) } else { LABEL }));
                    }
                    for u in &t.assignees {
                        if let Some(p) = l.person(u) {
                            avatar(ui, &p, true, 17.0);
                        }
                    }
                });
                let q = t.progress(&tasks);
                if q > 0.0 && q < 1.0 {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, Color32::from_rgb(226, 230, 234));
                    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * q, 4.0)), 2.0, Color32::from_rgb(38, 150, 70));
                }
                let wait = t.waits_for(&tasks);
                if !wait.is_empty() {
                    small(ui, format!("wartet auf {}", wait.iter().map(|t| format!("#{}", t.no)).collect::<Vec<_>>().join(", ")));
                }
            });
            if ui.interact(r.response.rect, ui.id().with(&t.id), Sense::click()).clicked() {
                open = Some(t.clone());
            }
        }
        if tasks.is_empty() {
            note(ui, "Noch keine Aufgaben.");
        }
        // ---- templates ----
        hline(ui);
        let mut names: Vec<String> = vec!["Ablauf Bauteil (Entwurf, Prüfung, Zeichnung)".into(), "Änderungsauftrag".into(), "Fertigungsfreigabe".into()];
        names.extend(l.lists.templates.iter().map(|t| t.name.clone()));
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        ui.horizontal(|ui| {
            combo(ui, "tmpl", (ui.available_width() - 102.0).max(80.0), &mut w.tmpl, &list, true, None);
            if btn(ui, "Einfügen", 0.0, if may { 0 } else { 2 }) {
                let made = l.lists.templates.get(w.tmpl.wrapping_sub(3)).map(|t| t.tasks.clone()).unwrap_or_else(|| builtin(w.tmpl));
                let puts = fresh(made).into_iter().map(|t| (format!("m/task/{}", t.id), serde_json::to_value(t).ok())).collect();
                l.put("Vorlage eingefügt", puts);
            }
        });
        if may && !tasks.is_empty() && link(ui, "Offene Aufgaben als Vorlage merken").clicked() {
            let t = Template { id: new_uid(), name: format!("Vorlage {}", stamp(now_ms()).get(..10).unwrap_or_default()), kind: "task".into(), tasks: tasks.iter().filter(|t| !t.finished()).cloned().collect() };
            l.put_one("Vorlage gemerkt", format!("m/tmpl/{}", t.id), &t);
        }
        // ---- knowledge ----
        hline(ui);
        lbl_bold(ui, "Entscheidungen, Wissen, Vorgaben");
        for p in &l.lists.pages {
            if link(ui, RichText::new(format!("{}: {}", p.kind.label(), p.title)).size(12.5)).clicked() {
                w.page = Some(p.clone());
            }
        }
        if may && link(ui, "+ neuer Eintrag").clicked() {
            w.page = Some(Sheet { id: new_uid(), kind: PageKind::Decision, title: String::new(), text: String::new(), links: vec![], by: me.clone(), time: 0 });
        }
        // ---- shared results ----
        hline(ui);
        lbl_bold(ui, "Geteilte Ergebnisse");
        for r in &l.lists.reports {
            if link(ui, RichText::new(format!("{}  (Rev. {}, {})", r.title, r.rev, l.name_of(&r.by))).size(12.5)).clicked() {
                w.report = Some(r.id.clone());
            }
        }
        let mut share = None;
        ui.horizontal_wrapped(|ui| {
            for (k, t) in [(ReportKind::Bom, "Stückliste"), (ReportKind::Interference, "Durchdringungen"), (ReportKind::Rules, "Konstruktionsregeln"), (ReportKind::Simulation, "Simulation"), (ReportKind::Measurement, "Messung der Auswahl")] {
                if btn(ui, t, 0.0, 0) {
                    share = Some(k);
                }
            }
        });
        if let Some(t) = new {
            let mut t = t;
            t.assignees = vec![];
            open = Some(t.clone());
            l.put_one("Aufgabe angelegt", format!("m/task/{}", t.id), &t);
        }
        if let Some(t) = open {
            w.task_open = Some(t.id.clone());
            w.task = Some(t);
        }
        if let Some(k) = share {
            self.collab_share(k);
        }
    }

    /// Computes a result for everybody and keeps it with the revision it belongs to.
    pub fn collab_share(&mut self, k: ReportKind) {
        let num = |v: f64, n: usize| format!("{v:.n$}").replace('.', ",");
        let links = self.collab_selected();
        let (title, head, rows, links) = match (k, self.asm.as_ref().filter(|a| a.editing.is_none())) {
            (ReportKind::Bom, Some(a)) => {
                let rows = crate::model::assembly::bom(&a.data, &a.res).iter().enumerate().map(|(i, r)| vec![(i + 1).to_string(), r.part.clone(), r.qty.to_string(), num(r.volume / 1e3, 2), num(r.mass, 4), num(r.mass * r.qty as f64, 4)]).collect();
                (format!("Stückliste {}", a.data.name), vec!["Pos.", "Teil", "Menge", "Volumen (cm³)", "Einzelmasse (kg)", "Gesamtmasse (kg)"], rows, vec![])
            }
            (ReportKind::Interference, Some(a)) => {
                let l = crate::model::assembly::interference(&a.data, &a.res);
                let name = |i: u64| a.data.component(i).map_or(format!("{i}"), |c| format!("{} ({i})", c.part));
                let keys: Vec<Link> = l.iter().take(20).flat_map(|x| [x.0, x.1]).filter_map(|i| self.collab_link(Target::Entity(format!("d/{}/c/{i}", a.data.uid)))).collect();
                (format!("Durchdringungen {} ({})", a.data.name, l.len()), vec!["Komponente", "Komponente", "Volumen (mm³)"], l.iter().map(|x| vec![name(x.0), name(x.1), num(x.2, 3)]).collect(), keys)
            }
            (ReportKind::Simulation, _) => {
                let Some(o) = self.sim.out.as_ref().filter(|o| !o.partial) else {
                    self.say("Zuerst in der Live-Simulation ein Ergebnis berechnen.", MsgKind::Warning);
                    return;
                };
                let mut rows: Vec<Vec<String>> = o.summary.iter().map(|(a, b)| vec![a.clone(), b.clone(), String::new()]).collect();
                rows.extend(o.fields.iter().filter(|f| f.min.is_finite() && f.max.is_finite()).map(|f| vec![format!("{} ({})", f.name, f.unit), num(f.min as f64, 3), num(f.max as f64, 3)]));
                rows.extend(o.warnings.iter().map(|w| vec![format!("Hinweis: {w}"), String::new(), String::new()]));
                (format!("Simulation {}", self.data.name), vec!["Ergebnis", "Wert / kleinster", "größter"], rows, links)
            }
            (ReportKind::Rules, Some(a)) => {
                // what is missing before the project can be made
                let mut rows = vec![];
                let mut at = vec![];
                for (n, r) in &a.res.parts {
                    rows.extend(r.errors.iter().map(|(id, e)| vec![n.clone(), format!("KE {} schlägt fehl: {e}", a.data.part(n).and_then(|p| p.data.feature(*id)).map_or(id.to_string(), |f| f.name.clone()))]));
                }
                for c in a.data.components.iter().filter(|c| !c.suppressed) {
                    if a.res.status.get(&c.id).is_some_and(|s| !s.is_full()) {
                        rows.push(vec![c.part.clone(), format!("Komponente {} ist nicht vollständig platziert", c.id)]);
                        at.push(Target::Entity(format!("d/{}/c/{}", a.data.uid, c.id)));
                    }
                }
                for (x, y, v) in crate::model::assembly::interference(&a.data, &a.res) {
                    let n = |i: u64| a.data.component(i).map_or(i.to_string(), |c| c.part.clone());
                    rows.push(vec![n(x), format!("durchdringt {} ({} mm³)", n(y), num(v, 3))]);
                    at.push(Target::Entity(format!("d/{}/c/{x}", a.data.uid)));
                }
                rows.sort();
                let keys = at.into_iter().take(40).filter_map(|t| self.collab_link(t)).collect();
                (format!("Konstruktionsregeln {} ({})", a.data.name, rows.len()), vec!["Teil", "Befund"], rows, keys)
            }
            (ReportKind::Measurement, _) => {
                let t = &self.displayed().topo;
                let mut rows = vec![];
                for p in &self.selection {
                    match p {
                        Pick::Face(f) => rows.extend(t.faces.get(*f).map(|x| vec!["Fläche".to_string(), format!("{} mm²", num(x.area, 3))])),
                        Pick::Edge(e) => rows.extend(t.chains.get(*e).map(|x| vec!["Kante".to_string(), format!("{} mm", num(x.length(), 3))])),
                        _ => {}
                    }
                }
                if let [Pick::Face(a), Pick::Face(b)] = self.selection[..] {
                    if let (Some(a), Some(b)) = (t.faces.get(a), t.faces.get(b)) {
                        if a.planar && b.planar && a.normal.dot(b.normal).abs() > 0.999_999 {
                            rows.push(vec!["Abstand der Ebenen".into(), format!("{} mm", num((b.center - a.center).dot(a.normal).abs(), 3))]);
                        }
                    }
                }
                if rows.is_empty() {
                    self.say("Zuerst Flächen oder Kanten auswählen.", MsgKind::Warning);
                    return;
                }
                ("Messung".to_string(), vec!["Was", "Wert"], rows, links)
            }
            _ => {
                self.say("Dafür muss die Baugruppe angezeigt werden.", MsgKind::Warning);
                return;
            }
        };
        let Some(l) = &mut self.collab.live else { return };
        let r = Report { id: new_uid(), kind: k, title, head: head.into_iter().map(String::from).collect(), rows, links, by: l.me.clone(), time: now_ms(), rev: l.rep.rev };
        self.collab.work.report = Some(r.id.clone());
        l.put_one("Ergebnis geteilt", format!("m/report/{}", r.id), &r);
    }

    /// Everything about the session in one readable file.
    pub(super) fn collab_report_text(&self) -> Option<(String, String)> {
        let l = self.collab.live.as_ref()?;
        let s = l.session()?;
        let names = |u: &[Uid]| u.iter().map(|u| l.name_of(u)).collect::<Vec<_>>().join(", ");
        let mut t = format!("# {}\n\nStand {}, Revision {}\n\n## Teilnehmer\n\n", s.name, stamp(now_ms()), l.rep.rev);
        for p in l.people().iter().filter(|p| p.state == PersonState::Member) {
            t += &format!("- {} ({})\n", p.name, l.lists.roles.iter().find(|r| r.id == p.role).map_or(p.role.as_str(), |r| &r.name));
        }
        t += "\n## Zuständigkeit\n\n";
        for o in &l.lists.own {
            t += &format!("- {}: {} – {}{}\n", scope_label(l, &o.scope), names(&o.owners), o.status.label(), o.maturity.map_or(String::new(), |m| format!(", {}", m.label())));
        }
        t += "\n## Aufgaben\n\n";
        for x in &l.lists.tasks {
            t += &format!("- #{} {} – {}{}{}\n", x.no, x.title, x.status.label(), if x.assignees.is_empty() { String::new() } else { format!(", {}", names(&x.assignees)) }, x.due.map_or(String::new(), |d| format!(", bis {}", stamp(d).get(..10).unwrap_or_default())));
        }
        t += "\n## Prüfungen\n\n";
        for r in &l.lists.reviews {
            t += &format!("- #{} {} ({}, Revision {}) – {}{}\n", r.no, r.title, scope_label(l, &r.scope), r.rev, r.state.label(), if r.state == ReviewState::Approved && !l.review_ok(r) { ", seitdem geändert" } else { "" });
            for v in &r.votes {
                t += &format!("  - {}: {} {}\n", l.name_of(&v.by), v.verdict.label(), v.text);
            }
        }
        t += "\n## Offene Anmerkungen\n\n";
        for n in l.lists.notes.iter().filter(|n| n.resolved.is_none()) {
            t += &format!("- {} ({}): {}\n", n.at.label, l.name_of(&n.by), n.text);
        }
        t += "\n## Entscheidungen und Vorgaben\n\n";
        for p in &l.lists.pages {
            t += &format!("### {}: {}\n\n{}\n\n", p.kind.label(), p.title, p.text);
        }
        t += "\n## Versionen\n\n";
        for v in &l.lists.versions {
            t += &format!("- {} (Revision {}, {}){}\n", v.name, v.rev, stamp(v.time), if v.released { ", freigegeben" } else { "" });
        }
        t += "\n## Letzte Modelländerungen\n\n";
        for h in l.history.iter().rev().filter(|h| h.is_cad()).take(200) {
            t += &format!("- Rev. {} {} {}: {}\n", h.rev, stamp(h.time), l.name_of(&h.by), h.label);
        }
        Some((format!("Bericht {}", s.name), t))
    }

    /// Windows of tasks, reviews, versions, knowledge and results.
    pub(super) fn collab_work_windows(&mut self, ctx: &egui::Context) {
        if !self.collab.on() {
            return;
        }
        self.collab_task_ui(ctx);
        self.collab_board_ui(ctx);
        self.collab_review_ui(ctx);
        self.collab_version_ui(ctx);
        self.collab_page_ui(ctx);
        self.collab_note_ui(ctx);
        self.collab_compare_ui(ctx);
        self.collab_branch_ui(ctx);
    }

    fn collab_task_ui(&mut self, ctx: &egui::Context) {
        let Some(mut t) = self.collab.work.task.take() else { return };
        let sel = self.collab_selected();
        let Some(l) = &mut self.collab.live else { return };
        let old = l.lists.tasks.iter().find(|x| x.id == t.id).cloned();
        let lead = l.may(roles::Perm::AssignTasks, None);
        let mut hit = None;
        let mut goto = None;
        let mut talk = false;
        let open = Dlg::new("collab_task", format!("{} #{}", t.kind.label(), old.as_ref().map_or(t.no, |o| o.no))).width(520.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height((ctx.screen_rect().height() - 220.0).max(200.0)).show(ui, |ui| {
                row(ui, "Titel", |ui| field(ui, &mut t.title, 340.0, true));
                row(ui, "Art", |ui| {
                    let n: Vec<&str> = TaskKind::ALL.iter().map(|k| k.label()).collect();
                    let mut i = TaskKind::ALL.iter().position(|k| *k == t.kind).unwrap_or(0);
                    if combo(ui, "tk", 165.0, &mut i, &n, true, None) {
                        t.kind = TaskKind::ALL[i];
                    }
                    let n: Vec<&str> = Priority::ALL.iter().map(|k| k.label()).collect();
                    let mut i = Priority::ALL.iter().position(|k| *k == t.priority).unwrap_or(1);
                    if combo(ui, "tp", 165.0, &mut i, &n, true, None) {
                        t.priority = Priority::ALL[i];
                    }
                });
                row(ui, "Stand", |ui| {
                    let n: Vec<&str> = Work::ALL.iter().map(|k| k.label()).collect();
                    let mut i = Work::ALL.iter().position(|k| *k == t.status).unwrap_or(0);
                    if combo(ui, "ts", 340.0, &mut i, &n, true, None) {
                        t.status = Work::ALL[i];
                    }
                });
                row(ui, "Bearbeitung", |ui| {
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            for p in l.people().iter().filter(|p| p.state == PersonState::Member) {
                                let mut on = t.assignees.contains(&p.id);
                                ui.add_enabled_ui(lead || p.id == l.me, |ui| {
                                    if check(ui, &mut on, p.name.as_str()).changed() {
                                        t.assignees.retain(|x| *x != p.id);
                                        if on {
                                            t.assignees.push(p.id.clone());
                                        }
                                        if t.status == Work::Unassigned && !t.assignees.is_empty() {
                                            t.status = Work::Assigned;
                                        }
                                    }
                                });
                            }
                        });
                    });
                });
                due_edit(ui, "Beginn", &mut t.start);
                due_edit(ui, "Fällig", &mut t.due);
                ui.add(egui::TextEdit::multiline(&mut t.text).desired_rows(4).desired_width(f32::INFINITY).hint_text("Beschreibung"));
                for (title, list) in [("Abnahmekriterien", &mut t.criteria), ("Checkliste", &mut t.checklist)] {
                    lbl_bold(ui, title);
                    let mut out = None;
                    for (i, c) in list.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            check(ui, &mut c.done, "");
                            ui.add(edit(&mut c.text).desired_width(380.0));
                            if ui.small_button("✕").clicked() {
                                out = Some(i);
                            }
                        });
                    }
                    if let Some(i) = out {
                        list.remove(i);
                    }
                    if link(ui, "+ Punkt").clicked() {
                        list.push(Check { id: new_uid(), text: String::new(), done: false });
                    }
                }
                let others: Vec<Task> = l.lists.tasks.iter().filter(|x| x.id != t.id).cloned().collect();
                row(ui, "Wartet auf", |ui| {
                    let name = |id: &String| others.iter().find(|x| x.id == *id).map_or("?".into(), |x| format!("#{}", x.no));
                    let cur = if t.needs.is_empty() { "nichts".into() } else { t.needs.iter().map(name).collect::<Vec<_>>().join(", ") };
                    super::super::dlgkit::list("needs").width(340.0).selected_text(cur).show_ui(ui, |ui| {
                        for x in &others {
                            let mut on = t.needs.contains(&x.id);
                            if check(ui, &mut on, format!("#{} {}", x.no, x.title)).changed() {
                                t.needs.retain(|y| *y != x.id);
                                if on {
                                    t.needs.push(x.id.clone());
                                }
                            }
                        }
                    });
                });
                row(ui, "Teil von", |ui| {
                    let cur = t.parent.as_ref().and_then(|p| others.iter().find(|x| x.id == *p)).map_or("nichts".into(), |x| format!("#{} {}", x.no, x.title));
                    super::super::dlgkit::list("parent").width(340.0).selected_text(cur).show_ui(ui, |ui| {
                        if ui.selectable_label(t.parent.is_none(), "nichts").clicked() {
                            t.parent = None;
                        }
                        for x in &others {
                            if ui.selectable_label(t.parent.as_ref() == Some(&x.id), format!("#{} {}", x.no, x.title)).clicked() {
                                t.parent = Some(x.id.clone());
                            }
                        }
                    });
                });
                lbl_bold(ui, "Betrifft");
                links(ui, l, &t.links, &mut goto);
                ui.horizontal(|ui| {
                    if btn(ui, "Auswahl anhängen", 0.0, if sel.is_empty() { 2 } else { 0 }) {
                        t.links.extend(sel.clone());
                    }
                    if !t.links.is_empty() && btn(ui, "Alle lösen", 0.0, 0) {
                        t.links.clear();
                    }
                });
                if let Some(o) = &old {
                    small(ui, format!("Angelegt von {} am {}, bei Revision {}", l.name_of(&o.by), stamp(o.time), o.rev));
                }
            });
            let known = old.is_some();
            hit = footer(ui, &[("Besprechen", known), ("Löschen", known)], &[("OK", !t.title.trim().is_empty()), ("Abbrechen", true)]);
            talk = hit == Some("Besprechen");
        });
        match hit {
            Some("OK" | "Besprechen") => {
                t.criteria.retain(|c| !c.text.trim().is_empty());
                t.checklist.retain(|c| !c.text.trim().is_empty());
                if old.as_ref() != Some(&t) {
                    l.put_one(if old.is_some() { "Aufgabe geändert" } else { "Aufgabe angelegt" }, format!("m/task/{}", t.id), &t);
                }
            }
            Some("Löschen") => {
                l.put("Aufgabe gelöscht", vec![(format!("m/task/{}", t.id), None)]);
            }
            Some(_) => {}
            None if open => self.collab.work.task = Some(t.clone()),
            None => {}
        }
        if talk {
            self.collab_chat_about(ChanKind::Task, &t.id, &format!("Aufgabe: {}", t.title));
        }
        if let Some(k) = goto {
            self.collab_goto(&k);
        }
    }

    /// Tasks as a board of columns or along the days.
    fn collab_board_ui(&mut self, ctx: &egui::Context) {
        let Some(mut tab) = self.collab.work.board else { return };
        let Some(l) = &mut self.collab.live else { return };
        let w = &mut self.collab.work;
        let tasks = l.lists.tasks.clone();
        let size = ctx.screen_rect().size();
        let mut put = None;
        let mut show = None;
        let mut close = false;
        let open = Dlg::new("collab_tasks", "Aufgaben").resizable(vec2((size.x - 160.0).clamp(500.0, 1180.0), (size.y - 280.0).clamp(300.0, 620.0))).show(ctx, |ui| {
            tabs(ui, &mut tab, &["Tafel", "Zeitplan"], 2);
            ui.add_space(4.0);
            if tab == 0 {
                let n = Work::ALL.len() as f32;
                let cw = ((ui.available_width() - 6.0 * n) / n).max(130.0);
                egui::ScrollArea::both().auto_shrink([false, false]).max_height((ui.available_height() - 76.0).max(200.0)).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for s in Work::ALL {
                            let col: Vec<&Task> = tasks.iter().filter(|t| t.status == *s).collect();
                            let r = ui.allocate_ui_with_layout(vec2(cw, ui.available_height().max(200.0) - 8.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.set_width(cw);
                                ui.set_min_height(ui.available_height().max(200.0) - 8.0);
                                ui.horizontal(|ui| {
                                    let (d, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                                    ui.painter().circle_filled(d.center(), 4.0, work_color(*s));
                                    ui.label(RichText::new(format!("{} ({})", s.label(), col.len())).size(12.5));
                                });
                                for t in col {
                                    let r = card(ui, w.drag.as_ref() == Some(&t.id), |ui| {
                                        ui.add(egui::Label::new(RichText::new(format!("{} #{} {}", prio(t.priority), t.no, t.title)).size(12.5).color(TEXT)).wrap());
                                        ui.horizontal(|ui| {
                                            for u in &t.assignees {
                                                if let Some(p) = l.person(u) {
                                                    avatar(ui, &p, true, 17.0);
                                                }
                                            }
                                            if let Some(d) = t.due {
                                                small(ui, stamp(d).get(5..10).unwrap_or_default());
                                            }
                                        });
                                    });
                                    let r = ui.interact(r.response.rect, ui.id().with(("kb", &t.id)), Sense::click_and_drag());
                                    if r.drag_started() {
                                        w.drag = Some(t.id.clone());
                                    }
                                    if r.clicked() {
                                        show = Some(t.clone());
                                    }
                                }
                            });
                            let rect = r.response.rect;
                            if w.drag.is_some() && ui.rect_contains_pointer(rect) {
                                ui.painter().rect_stroke(rect, 2.0, Stroke::new(2.0_f32, HOVER_BORDER), egui::StrokeKind::Inside);
                                if ui.input(|i| i.pointer.any_released()) {
                                    if let Some(t) = w.drag.take().and_then(|id| tasks.iter().find(|t| t.id == id)) {
                                        if t.status != *s {
                                            put = Some(Task { status: *s, ..t.clone() });
                                        }
                                    }
                                }
                            }
                        }
                    });
                });
                if ui.input(|i| i.pointer.any_released()) {
                    w.drag = None;
                }
            } else {
                timeline(ui, l, &tasks, &mut w.zoom, &mut show);
            }
            close = footer(ui, &[], &[("Schließen", true)]).is_some();
        });
        self.collab.work.board = (open && !close).then_some(tab);
        if let Some(t) = put {
            l.put_one(&format!("Aufgabe #{}: {}", t.no, t.status.label()), format!("m/task/{}", t.id), &t);
        }
        if let Some(t) = show {
            self.collab.work.task = Some(t);
        }
    }

    // ------------------------------------------------------------ annotations

    pub(super) fn collab_notes_page(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &mut self.collab.live else { return };
        let mut goto = None;
        let mut put = None;
        let mut start = None;
        let may = l.may(roles::Perm::Annotate, None);
        ui.horizontal_wrapped(|ui| {
            for (k, t) in [(NoteKind::Pin, "Pin"), (NoteKind::Arrow, "Pfeil"), (NoteKind::Freehand, "Freihand"), (NoteKind::Region, "Bereich"), (NoteKind::Measure, "Maß")] {
                if btn(ui, t, 0.0, if may { 0 } else { 2 }) {
                    start = Some(k);
                }
            }
        });
        ui.horizontal(|ui| {
            check(ui, &mut self.collab.prefs.notes, "Im Modell zeigen");
            check(ui, &mut self.collab.show_resolved, "Erledigte");
        });
        let mut talk = None;
        for n in l.lists.notes.iter().filter(|n| n.resolved.is_none() || self.collab.show_resolved) {
            let sel = self.collab.note_sel.as_ref() == Some(&n.id);
            let r = card(ui, sel, |ui| {
                ui.horizontal(|ui| {
                    let (d, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(d.center(), 4.5, overlay::rgb(n.color));
                    ui.add(egui::Label::new(RichText::new(if n.text.is_empty() { n.kind.label() } else { &n.text }).size(13.0).color(TEXT)).wrap());
                });
                small(ui, format!("{}  ·  {}  ·  {}", l.name_of(&n.by), clock(n.time), n.at.label));
                if freshness(&l.rep.view, &n.at) != Fresh::Current {
                    small(ui, "Das Modell hat sich an dieser Stelle seitdem geändert.");
                }
                if let Some((u, t)) = &n.resolved {
                    small(ui, format!("Erledigt von {} am {}", l.name_of(u), stamp(*t)));
                }
                if !n.history.is_empty() && sel {
                    for (u, t, s) in &n.history {
                        small(ui, format!("vorher ({}, {}): {s}", l.name_of(u), clock(*t)));
                    }
                }
                ui.horizontal(|ui| {
                    if btn(ui, "Zeigen", 0.0, 0) {
                        goto = Some(n.at.clone());
                        self.collab.note_sel = Some(n.id.clone());
                    }
                    if may && btn(ui, if n.resolved.is_some() { "Wieder öffnen" } else { "Erledigt" }, 0.0, 0) {
                        let mut m = n.clone();
                        m.resolved = if n.resolved.is_some() { None } else { Some((l.me.clone(), now_ms())) };
                        put = Some((n.id.clone(), Some(m)));
                    }
                    if btn(ui, "Besprechen", 0.0, 0) {
                        talk = Some((n.id.clone(), n.text.clone()));
                    }
                    if n.by == l.me && btn(ui, "Ändern", 0.0, 0) {
                        self.collab.note = Some(overlay::NoteDraft { kind: n.kind, text: n.text.clone(), color: n.color, at: Some(n.at.clone()), lines: n.lines.clone(), drawing: false, old: Some(n.clone()) });
                    }
                });
            });
            if ui.interact(r.response.rect, ui.id().with(&n.id), Sense::click()).double_clicked() {
                goto = Some(n.at.clone());
            }
        }
        if l.lists.notes.is_empty() {
            note(ui, "Noch keine Anmerkungen. Sie liegen neben dem Modell und verändern es nicht.");
        }
        // ---- saved views ----
        hline(ui);
        lbl_bold(ui, "Gemerkte Ansichten");
        let mut look = None;
        for b in l.lists.views.clone() {
            ui.horizontal(|ui| {
                if link(ui, &b.name).clicked() {
                    look = Some(b.view.clone());
                }
                small(ui, l.name_of(&b.by));
                if b.by == l.me && ui.small_button("✕").clicked() {
                    l.put("Ansicht gelöscht", vec![(format!("m/view/{}", b.id), None)]);
                }
            });
        }
        let mut save = false;
        if let Some(n) = &mut self.collab.work.view_name {
            ui.horizontal(|ui| {
                ui.add(edit(n).desired_width(170.0));
                save = btn(ui, "Merken", 0.0, 1);
            });
        } else if link(ui, "+ diese Ansicht merken").clicked() {
            self.collab.work.view_name = Some(format!("Ansicht {}", l.lists.views.len() + 1));
        }
        if let Some((id, n)) = put {
            l.put("Anmerkung", vec![(format!("m/note/{id}"), n.and_then(|n| serde_json::to_value(n).ok()))]);
        }
        if save {
            let v = self.collab_view();
            if let (Some(l), Some(n)) = (&mut self.collab.live, self.collab.work.view_name.take()) {
                let b = Bookmark { id: new_uid(), name: n, by: l.me.clone(), time: now_ms(), view: v };
                l.put_one("Ansicht gemerkt", format!("m/view/{}", b.id), &b);
            }
        }
        if let Some(k) = start {
            self.collab_note_start(k);
        }
        if let Some(v) = look {
            self.collab_look(&v);
        }
        if let Some((id, t)) = talk {
            self.collab_chat_about(ChanKind::Note, &id, &format!("Anmerkung: {}", t.chars().take(40).collect::<String>()));
        }
        if let Some(k) = goto {
            self.collab_goto(&k);
        }
    }

    /// Text of the annotation being made.
    fn collab_note_ui(&mut self, ctx: &egui::Context) {
        let Some(mut n) = self.collab.note.take() else { return };
        let mut hit = None;
        let ready = n.at.is_some() && !n.drawing && if n.kind == NoteKind::Freehand { !n.lines.is_empty() } else { n.set() >= n.points() };
        let open = Dlg::new("collab_note", format!("Anmerkung: {}", n.kind.label())).at(pos2(400.0, 190.0)).width(330.0).show(ctx, |ui| {
            if !ready {
                note(ui, match n.kind {
                    NoteKind::Freehand => "Mit gedrückter Maustaste auf das Modell zeichnen.",
                    _ if n.points() == 2 && n.set() == 1 => "Jetzt den zweiten Punkt anklicken.",
                    _ if n.points() == 2 => "Zwei Punkte auf dem Modell anklicken.",
                    _ => "Die Stelle auf dem Modell anklicken.",
                });
            } else if let Some(k) = &n.at {
                note(ui, &k.label);
            }
            ui.add(egui::TextEdit::multiline(&mut n.text).desired_rows(3).desired_width(f32::INFINITY).hint_text("Was ist zu tun oder zu beachten?"));
            super::dlg::colors(ui, &mut n.color);
            hit = footer(ui, &[], &[("OK", ready), ("Abbrechen", true)]);
        });
        if hit == Some("OK") {
            if let (Some(l), Some(at)) = (&mut self.collab.live, n.at.clone()) {
                let m = match n.old.clone() {
                    Some(o) => Note { text: n.text, color: n.color, lines: n.lines, at, ..o },
                    None => Note { id: new_uid(), kind: n.kind, text: n.text, by: l.me.clone(), time: now_ms(), color: n.color, at, lines: n.lines, resolved: None, history: vec![] },
                };
                self.collab.note_sel = Some(m.id.clone());
                l.put_one("Anmerkung", format!("m/note/{}", m.id), &m);
            }
        } else if open && hit.is_none() {
            self.collab.note = Some(n);
        }
    }

    // ------------------------------------------------------------ reviews

    pub(super) fn collab_reviews_page(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &mut self.collab.live else { return };
        let me = l.me.clone();
        if btn(ui, "Zur Prüfung geben …", 0.0, 1) {
            let scope = self.tree_selection.first().and_then(|id| l.root().map(|r| format!("d/{r}/c/{id}"))).filter(|k| l.rep.view.get(k).is_some()).unwrap_or_else(|| roles::ALL.into());
            self.collab.work.review = Some(Review { id: new_uid(), no: 0, title: String::new(), text: String::new(), scope, rev: 0, sum: Default::default(), from_rev: 0, by: me.clone(), time: 0, reviewers: vec![], needed: 1, votes: vec![], state: ReviewState::Open, release: false, checklist: vec![], task: None });
        }
        let mut put = None;
        let mut cmp = None;
        let mut goto = None;
        let mut talk = None;
        for r in &l.lists.reviews {
            card(ui, r.state == ReviewState::Open && r.reviewers.contains(&me), |ui| {
                lbl_bold(ui, &format!("#{} {}", r.no, r.title));
                let c = match r.state {
                    ReviewState::Approved => Color32::from_rgb(38, 150, 70),
                    ReviewState::Rejected | ReviewState::Changes => Color32::from_rgb(200, 36, 28),
                    ReviewState::Open => Color32::from_rgb(200, 130, 0),
                    _ => LABEL,
                };
                ui.label(RichText::new(format!("{}  ·  Revision {}{}", r.state.label(), r.rev, if r.release { "  ·  Fertigungsfreigabe" } else { "" })).size(12.5).color(c));
                if link(ui, RichText::new(scope_label(l, &r.scope)).size(12.5)).clicked() {
                    goto = Some(r.scope.clone());
                }
                small(ui, format!("von {}, {}", l.name_of(&r.by), clock(r.time)));
                if !r.text.is_empty() {
                    small(ui, r.text.clone());
                }
                if matches!(r.state, ReviewState::Open | ReviewState::Approved) && !l.review_ok(r) {
                    error(ui, if r.state == ReviewState::Open { "Seit der Einreichung geändert. Freigegeben würde nur der eingereichte Stand." } else { "Seit der Freigabe geändert: die Freigabe gilt für den jetzigen Stand nicht." });
                }
                for u in &r.reviewers {
                    let v = r.votes.iter().rev().find(|v| v.by == *u);
                    ui.horizontal(|ui| {
                        if let Some(p) = l.person(u) {
                            avatar(ui, &p, true, 17.0);
                        }
                        small(ui, match v {
                            Some(v) => format!("{}: {}{}", l.name_of(u), v.verdict.label(), if v.text.is_empty() { String::new() } else { format!(" – {}", v.text) }),
                            None => format!("{}: noch offen", l.name_of(u)),
                        });
                    });
                }
                for (i, c) in r.checklist.iter().enumerate() {
                    let mut on = c.done;
                    if check(ui, &mut on, c.text.as_str()).changed() && r.state == ReviewState::Open {
                        let mut n = r.clone();
                        n.checklist[i].done = on;
                        put = Some(n);
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if btn(ui, "Vergleichen", 0.0, 0) {
                        cmp = Some((r.from_rev, r.rev, r.scope.clone(), format!("#{}", r.no)));
                    }
                    if btn(ui, "Besprechen", 0.0, 0) {
                        talk = Some((r.id.clone(), r.title.clone()));
                    }
                    if r.state == ReviewState::Open && r.by == me && btn(ui, "Zurückziehen", 0.0, 0) {
                        put = Some(Review { state: ReviewState::Withdrawn, ..r.clone() });
                    }
                });
                if r.state == ReviewState::Open && r.reviewers.contains(&me) {
                    ui.add(edit(&mut self.collab.work.vote).hint_text("Bemerkung").desired_width(f32::INFINITY));
                    ui.horizontal_wrapped(|ui| {
                        for (v, t, k) in [(ReviewState::Approved, "Freigeben", 1), (ReviewState::Changes, "Änderung verlangen", 0), (ReviewState::Rejected, "Ablehnen", 0)] {
                            let need = v != ReviewState::Approved && self.collab.work.vote.trim().is_empty();
                            if btn(ui, t, 0.0, if need { 2 } else { k }) {
                                let mut n = r.clone();
                                n.votes.push(Vote { by: me.clone(), verdict: v, text: std::mem::take(&mut self.collab.work.vote).trim().into(), time: now_ms() });
                                put = Some(n);
                            }
                        }
                    });
                }
            });
        }
        if l.lists.reviews.is_empty() {
            note(ui, "Noch keine Prüfungen. Eine Freigabe gilt genau für den eingereichten Stand; jede spätere Änderung hebt sie sichtbar auf.");
        }
        // ---- freezes ----
        let mut freeze = None;
        if l.may(roles::Perm::Approve, None) {
            hline(ui);
            let w = &mut self.collab.work;
            if w.freeze_scope.is_empty() {
                w.freeze_scope = roles::ALL.into();
            }
            ui.horizontal(|ui| {
                scope_pick(ui, l, "freeze", &mut w.freeze_scope);
                let there = l.lists.freezes.iter().any(|f| f.scope == w.freeze_scope);
                if btn(ui, "Einfrieren", 0.0, if there { 2 } else { 0 }) {
                    freeze = Some(Freeze { id: new_uid(), scope: w.freeze_scope.clone(), reason: format!("eingefroren bei Revision {}", l.rep.rev), by: me.clone(), time: now_ms(), rev: l.rep.rev });
                }
            });
        }
        if let Some(f) = freeze {
            l.put_one("Eingefroren", format!("m/freeze/{}", f.id), &f);
        }
        if !l.lists.freezes.is_empty() {
            hline(ui);
            lbl_bold(ui, "Eingefroren");
            for f in l.lists.freezes.clone() {
                ui.horizontal(|ui| {
                    small(ui, format!("{}: {}", scope_label(l, &f.scope), f.reason));
                    if l.may(roles::Perm::Approve, None) && link(ui, "öffnen").on_hover_text("Danach sind Änderungen wieder möglich. Das wird im Protokoll festgehalten.").clicked() {
                        l.put("Einfrieren aufgehoben", vec![(format!("m/freeze/{}", f.id), None)]);
                    }
                });
            }
        }
        if let Some(r) = put {
            l.put_one("Prüfung", format!("m/review/{}", r.id), &r);
        }
        if let Some((a, b, scope, n)) = cmp {
            let seq = |rev: u64| self.collab.live.as_ref().and_then(|l| l.history.iter().rev().find(|h| h.is_cad() && h.rev <= rev).map(|h| h.seq)).unwrap_or(0);
            let (x, y) = (seq(a), seq(b));
            self.collab_compare_seq([(x, format!("Revision {a}")), (y, format!("Prüfung {n} (Revision {b})"))], &scope);
        }
        if let Some(s) = goto {
            self.collab_show_scope(&s);
        }
        if let Some((id, t)) = talk {
            self.collab_chat_about(ChanKind::Review, &id, &format!("Prüfung: {t}"));
        }
    }

    fn collab_review_ui(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.collab.work.review.take() else { return };
        let Some(l) = &mut self.collab.live else { return };
        let mut hit = None;
        let open = Dlg::new("collab_review", "Zur Prüfung geben").width(480.0).show(ctx, |ui| {
            row(ui, "Titel", |ui| field(ui, &mut r.title, 300.0, true));
            row(ui, "Was", |ui| scope_pick(ui, l, "review", &mut r.scope));
            ui.add(egui::TextEdit::multiline(&mut r.text).desired_rows(3).desired_width(f32::INFINITY).hint_text("Was wurde gemacht, worauf ist zu achten?"));
            lbl(ui, "Geprüft von");
            ui.horizontal_wrapped(|ui| {
                for p in l.people().iter().filter(|p| p.id != l.me && p.state == PersonState::Member && roles::allowed(&l.rep.view, &p.id, roles::Perm::Approve, Some(&r.scope))) {
                    let mut on = r.reviewers.contains(&p.id);
                    if check(ui, &mut on, p.name.as_str()).changed() {
                        r.reviewers.retain(|x| *x != p.id);
                        if on {
                            r.reviewers.push(p.id.clone());
                        }
                    }
                }
            });
            row(ui, "Nötige Freigaben", |ui| ui.add(egui::DragValue::new(&mut r.needed).range(1..=r.reviewers.len().max(1) as u8)));
            row(ui, "Zu Aufgabe", |ui| {
                let cur = r.task.as_ref().and_then(|t| l.lists.tasks.iter().find(|x| x.id == *t)).map_or("keine".into(), |t| format!("#{} {}", t.no, t.title));
                super::super::dlgkit::list("rtask").width(300.0).selected_text(cur).show_ui(ui, |ui| {
                    if ui.selectable_label(r.task.is_none(), "keine").clicked() {
                        r.task = None;
                    }
                    for t in l.lists.tasks.iter().filter(|t| !t.finished()) {
                        if ui.selectable_label(r.task.as_ref() == Some(&t.id), format!("#{} {}", t.no, t.title)).clicked() {
                            r.task = Some(t.id.clone());
                        }
                    }
                });
            });
            check(ui, &mut r.release, "Als Fertigungsfreigabe: danach einfrieren und als Version merken");
            if link(ui, "Übliche Prüfpunkte aufnehmen").clicked() {
                for t in ["Maße und Toleranzen", "Keine Durchdringungen", "Wandstärken und Radien", "Werkstoff angegeben", "Zeichnung aktuell"] {
                    if !r.checklist.iter().any(|c| c.text == t) {
                        r.checklist.push(Check { id: new_uid(), text: t.into(), done: false });
                    }
                }
            }
            for c in &r.checklist {
                small(ui, format!("•  {}", c.text));
            }
            if l.pending() > 0 {
                note(ui, "Es sind noch Änderungen unterwegs. Geprüft wird der Stand, den der Host beim Einreichen hat.");
            }
            hit = footer(ui, &[], &[("Einreichen", !r.title.trim().is_empty() && !r.reviewers.is_empty()), ("Abbrechen", true)]);
        });
        if hit == Some("Einreichen") {
            l.put_one("Zur Prüfung gegeben", format!("m/review/{}", r.id), &r);
        } else if open && hit.is_none() {
            self.collab.work.review = Some(r);
        }
    }

    // ------------------------------------------------------------ versions and branches

    pub(super) fn collab_versions_page(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &mut self.collab.live else { return };
        let manage = l.may(roles::Perm::ManageVersions, None);
        lbl(ui, &format!("Jetzt: Revision {}", l.rep.rev));
        ui.horizontal(|ui| {
            if btn(ui, "Version merken …", 0.0, if manage { 1 } else { 2 }) {
                self.collab.work.version = Some(Version { id: new_uid(), name: String::new(), text: String::new(), seq: 0, rev: 0, by: l.me.clone(), time: 0, tags: vec![], auto: false, released: false });
            }
            if btn(ui, "Verzweigen …", 0.0, 0) {
                self.collab.work.branch = Some((String::new(), String::new()));
            }
        });
        if let Some(r) = self.collab.rev_sel {
            note(ui, &format!("Verweis auf Revision {r}"));
        }
        let mut cmp = None;
        let mut back = None;
        let mut two = None;
        for v in &l.lists.versions {
            card(ui, self.collab.rev_sel == Some(v.rev), |ui| {
                ui.horizontal(|ui| {
                    lbl_bold(ui, &v.name);
                    if v.released {
                        ui.label(RichText::new("freigegeben").size(12.0).color(Color32::from_rgb(38, 150, 70)));
                    }
                });
                small(ui, format!("Revision {}  ·  {}  ·  {}", v.rev, if v.auto { "automatisch".into() } else { l.name_of(&v.by) }, stamp(v.time)));
                if !v.text.is_empty() {
                    small(ui, v.text.clone());
                }
                if !v.tags.is_empty() {
                    small(ui, v.tags.join(", "));
                }
                ui.horizontal_wrapped(|ui| {
                    if btn(ui, "Mit jetzt vergleichen", 0.0, 0) {
                        cmp = Some((v.seq, v.name.clone()));
                    }
                    let from = self.collab.work.from.clone();
                    match from {
                        Some((s, n)) if s != v.seq => {
                            if btn(ui, &format!("Mit „{n}“ vergleichen"), 0.0, 0) {
                                let mut p = [(s, n), (v.seq, v.name.clone())];
                                p.sort_by_key(|x| x.0);
                                two = Some(p);
                                self.collab.work.from = None;
                            }
                        }
                        _ => {
                            if btn(ui, "Vormerken", 0.0, 0) {
                                self.collab.work.from = Some((v.seq, v.name.clone()));
                            }
                        }
                    }
                    if btn(ui, "Zurücksetzen auf …", 0.0, if manage { 0 } else { 2 }) {
                        back = Some((v.seq, v.name.clone()));
                    }
                });
            });
        }
        if l.lists.versions.is_empty() {
            note(ui, "Noch keine gemerkten Versionen. Jede einzelne Änderung steht unabhängig davon im Verlauf.");
        }
        hline(ui);
        lbl_bold(ui, "Verzweigungen");
        let mut open = None;
        let mut del = None;
        for b in &l.lists.branches {
            let here = self.collab.branch.as_ref().is_some_and(|o| o.branch.id == b.id);
            card(ui, here, |ui| {
                lbl_bold(ui, &b.name);
                small(ui, format!("von {}, {}{}", l.name_of(&b.by), stamp(b.time), if b.merged.is_some() { "  ·  zusammengeführt" } else { "" }));
                if !b.text.is_empty() {
                    small(ui, b.text.clone());
                }
                ui.horizontal(|ui| {
                    if !here && btn(ui, "Öffnen", 0.0, if self.collab.branch.is_some() { 2 } else { 0 }) {
                        open = Some(b.clone());
                    }
                    if !here && (b.by == l.me || manage) && btn(ui, "Löschen", 0.0, 0) {
                        del = Some(b.clone());
                    }
                });
            });
        }
        note(ui, "In einer Verzweigung ändert sich das gemeinsame Projekt nicht, bis du sie zusammenführst.");
        if let Some((s, n)) = cmp {
            self.collab_compare_with(s, n, roles::ALL);
        }
        if let Some(p) = two {
            self.collab_compare_seq(p, roles::ALL);
        }
        if let Some((s, n)) = back {
            self.collab_ask_restore(s, n, roles::ALL);
        }
        if let Some(b) = open {
            self.collab_branch_open(b);
        }
        if let Some(b) = del {
            self.ask("Verzweigung löschen", format!("„{}“ mit allen Änderungen darin löschen?", b.name), &["Löschen", "Abbrechen"], move |app| {
                if let Some(l) = &mut app.collab.live {
                    l.put("Verzweigung gelöscht", vec![(format!("m/branch/{}", b.id), None)]);
                }
            });
        }
    }

    pub(super) fn collab_ask_restore(&mut self, seq: u64, name: String, scope: &str) {
        let scope = scope.to_string();
        self.ask("Zurücksetzen", format!("Das Projekt wird für alle auf „{name}“ zurückgesetzt. Das ist selbst eine Änderung: der jetzige Stand bleibt im Verlauf, und Rückgängig stellt ihn wieder her."), &["Zurücksetzen", "Abbrechen"], move |app| {
            if let Some(l) = &app.collab.live {
                l.client.send(Up::Restore { id: new_uid(), seq, scope });
            }
        });
    }

    /// The document a comparison shows for a scope.
    fn collab_scope_doc(&self, scope: &str) -> Uid {
        let shown = self.collab_view().doc;
        let Some(l) = &self.collab.live else { return shown };
        if let Some(d) = scope.strip_prefix("D/") {
            return d.into();
        }
        if scope.contains("/c/") {
            if let Some(p) = l.rep.view.get(scope).and_then(|e| e.val["part"].as_str()) {
                return p.into();
            }
        }
        l.root().unwrap_or(shown)
    }

    /// An earlier state (after commit `seq`) against the present one.
    pub(super) fn collab_compare_with(&mut self, seq: u64, name: String, scope: &str) {
        let doc = if scope == roles::ALL { self.collab_view().doc } else { self.collab_scope_doc(scope) };
        let Some(l) = &mut self.collab.live else { return };
        let q = l.ask(|req| Up::State { req, seq });
        self.collab.want = Some(Want { doc, scope: scope.into(), title: [name, "jetzt".into()], sides: [Err(q), Ok(l.rep.view.clone())] });
    }

    pub(super) fn collab_compare_seq(&mut self, p: [(u64, String); 2], scope: &str) {
        let doc = if scope == roles::ALL { self.collab_view().doc } else { self.collab_scope_doc(scope) };
        let Some(l) = &mut self.collab.live else { return };
        let [(a, na), (b, nb)] = p;
        let (x, y) = (l.ask(|req| Up::State { req, seq: a }), l.ask(|req| Up::State { req, seq: b }));
        self.collab.want = Some(Want { doc, scope: scope.into(), title: [na, nb], sides: [Err(x), Err(y)] });
    }

    /// Takes in states that were asked for.
    pub(super) fn collab_compare_tick(&mut self) -> bool {
        let mut hot = false;
        if let (Some(w), Some(l)) = (&mut self.collab.want, &mut self.collab.live) {
            let mut bad = None;
            for s in &mut w.sides {
                let Err(q) = s else { continue };
                match l.replies.remove(q) {
                    Some(Reply::State(e)) => *s = Ok(compare::store(e)),
                    Some(Reply::Error(e)) => bad = Some(e),
                    _ => {}
                }
            }
            if let Some(e) = bad {
                l.toast(format!("Der ältere Stand ist nicht verfügbar: {e}"), MsgKind::Error, None);
                self.collab.want = None;
            } else if w.sides.iter().all(Result::is_ok) {
                if let Some(Want { doc, scope, title, sides: [Ok(a), Ok(b)] }) = self.collab.want.take() {
                    self.collab.compare = Some(overlay::Compare::new(&doc, &scope, title, a, b));
                }
            }
        }
        if let (Some(c), Some(l)) = (&mut self.collab.compare, &self.collab.live) {
            hot = c.poll(&l.client.blobs, Some(&l.client));
        }
        // the main line where the open branch started
        if let (Some(b), Some(l)) = (&mut self.collab.branch, &mut self.collab.live) {
            if let Some(Reply::State(e)) = b.base_req.and_then(|q| l.replies.remove(&q)) {
                b.base = Some(compare::store(e));
                b.base_req = None;
                hot = true;
            }
        }
        if let Some(b) = self.collab.work_branch.clone() {
            // its content was still on the way
            if self.collab.live.as_ref().is_some_and(|l| l.client.blobs.has(&b.data)) {
                self.collab.work_branch = None;
                self.collab_branch_open(b);
                hot = true;
            }
        }
        hot
    }

    fn collab_version_ui(&mut self, ctx: &egui::Context) {
        if let Some(mut v) = self.collab.work.version.take() {
            let mut hit = None;
            let approve = self.collab.live.as_ref().is_some_and(|l| l.may(roles::Perm::Approve, None));
            let open = Dlg::new("collab_version", "Version merken").width(440.0).show(ctx, |ui| {
                row(ui, "Name", |ui| field(ui, &mut v.name, 260.0, true));
                ui.add(egui::TextEdit::multiline(&mut v.text).desired_rows(3).desired_width(f32::INFINITY).hint_text("Was ist neu?"));
                let mut t = v.tags.join(", ");
                row(ui, "Schlagwörter", |ui| {
                    if ui.add_sized(vec2(260.0, 28.0), edit(&mut t).hint_text("mit Komma getrennt")).changed() {
                        v.tags = t.split(',').map(|t| t.trim_start().to_string()).collect();
                    }
                });
                if approve {
                    check(ui, &mut v.released, "Freigegebener Stand");
                }
                hit = footer(ui, &[], &[("Merken", !v.name.trim().is_empty()), ("Abbrechen", true)]);
            });
            if hit == Some("Merken") {
                v.tags.retain(|t| !t.trim().is_empty());
                if let Some(l) = &mut self.collab.live {
                    l.put_one("Version gemerkt", format!("m/ver/{}", v.id), &v);
                }
            } else if open && hit.is_none() {
                self.collab.work.version = Some(v);
            }
        }
        if let Some((mut n, mut t)) = self.collab.work.branch.take() {
            let mut hit = None;
            let open = Dlg::new("collab_new_branch", "Verzweigen").width(440.0).show(ctx, |ui| {
                row(ui, "Name", |ui| field(ui, &mut n, 260.0, true));
                ui.add(egui::TextEdit::multiline(&mut t).desired_rows(2).desired_width(f32::INFINITY).hint_text("Was soll ausprobiert werden?"));
                note(ui, "Beginnt mit dem jetzigen gemeinsamen Stand.");
                hit = footer(ui, &[], &[("Anlegen", !n.trim().is_empty()), ("Abbrechen", true)]);
            });
            if hit == Some("Anlegen") {
                self.collab_branch_new(n.trim(), &t);
            } else if open && hit.is_none() {
                self.collab.work.branch = Some((n, t));
            }
        }
    }

    pub fn collab_branch_new(&mut self, name: &str, text: &str) {
        let Some(l) = &mut self.collab.live else { return };
        let r = compare::pack(&l.rep.base).and_then(|b| l.client.blobs.put(&b));
        match r {
            Ok(data) => {
                let b = Branch { id: new_uid(), name: name.into(), text: text.into(), doc: None, by: l.me.clone(), time: now_ms(), from: l.rep.seq, merged: None, data, ver: 1 };
                l.put_one("Verzweigung angelegt", format!("m/branch/{}", b.id), &b);
                self.collab_branch_open(b);
            }
            Err(e) => l.toast(format!("Die Verzweigung lässt sich nicht anlegen: {e}"), MsgKind::Error, None),
        }
    }

    /// Shows a branch in the window. The shared project goes on in the background.
    pub fn collab_branch_open(&mut self, b: Branch) {
        if self.busy() {
            self.say("Zuerst die laufende Bearbeitung abschließen.", MsgKind::Warning);
            return;
        }
        let Some(l) = &mut self.collab.live else { return };
        if !l.client.blobs.has(&b.data) {
            l.client.fetch(&b.data);
            self.collab.work_branch = Some(b);
            return;
        }
        let blobs = l.client.blobs.clone();
        let r = blobs.get(&b.data).and_then(|d| compare::unpack(&d)).and_then(|s| Project::from_store(&s, &|v| blobs.resolve(v)).map(|p| (s, p)));
        match r {
            Ok((state, project)) => {
                let from = b.from;
                let req = l.ask(|req| Up::State { req, seq: from });
                l.detach();
                live::show_project(self, project.clone());
                self.say(format!("Verzweigung „{}“ geöffnet.", b.name), MsgKind::Info);
                self.collab.branch = Some(OpenBranch { branch: b, state, base: None, base_req: Some(req), project, choose: Default::default() });
            }
            Err(e) => l.toast(format!("Die Verzweigung lässt sich nicht öffnen: {e}"), MsgKind::Error, None),
        }
    }

    /// The window's content as a new state of the open branch.
    fn collab_branch_state(&mut self) -> Result<Store, String> {
        let (root, drawings) = live::open_project(self);
        let l = self.collab.live.as_ref().ok_or("Keine Sitzung.")?;
        let b = self.collab.branch.as_ref().ok_or("Keine Verzweigung.")?;
        // drawings of the project that are not open stay as they are
        let mut all = b.project.drawings.clone();
        for d in drawings {
            match all.iter_mut().find(|x| x.uid == d.uid) {
                Some(x) => *x = d,
                None => all.push(d),
            }
        }
        compare::save(&b.state, &Project::new(root, all), &l.client.blobs)
    }

    fn collab_branch_save(&mut self) -> bool {
        let r = self.collab_branch_state();
        let (Some(l), Some(b)) = (&mut self.collab.live, &mut self.collab.branch) else { return false };
        match r.and_then(|s| compare::pack(&s).and_then(|d| l.client.blobs.put(&d)).map(|h| (s, h))) {
            Ok((s, h)) => {
                b.state = s;
                if b.branch.data != h {
                    b.branch.data = h;
                    l.put_one("Verzweigung gesichert", format!("m/branch/{}", b.branch.id), &b.branch);
                }
                self.dirty = false;
                true
            }
            Err(e) => {
                l.toast(format!("Die Verzweigung lässt sich nicht sichern: {e}"), MsgKind::Error, None);
                false
            }
        }
    }

    /// Palette while a branch is open: save, compare, merge, leave.
    fn collab_branch_ui(&mut self, ctx: &egui::Context) {
        if self.collab.branch.is_none() {
            return;
        }
        let Some(b) = &self.collab.branch else { return };
        let name = b.branch.name.clone();
        let ready = b.base.is_some();
        let mut hit = None;
        let mut settle = vec![];
        let l = self.collab.live.as_ref();
        if let (Some(base), Some(l), true) = (&b.base, l, self.collab.merging) {
            settle = compare::merge(base, &b.state, &l.rep.base, &b.choose).open;
            for k in b.choose.keys() {
                settle.retain(|c| c.key != *k);
            }
        }
        let merging = self.collab.merging;
        let labels: Vec<(Key, String, String)> = settle.iter().map(|c| (c.key.clone(), l.map_or(c.key.clone(), |l| project::label(&l.rep.view, &c.key)), c.text.clone())).collect();
        let mut choose = None;
        Dlg::new("collab_branch", format!("Verzweigung „{name}“")).at(pos2(420.0, 170.0)).width(380.0).palette().show(ctx, |ui| {
            if merging && !labels.is_empty() {
                note(ui, "Diese Elemente wurden in beiden Linien geändert:");
                for (k, t, why) in labels.iter().take(12) {
                    lbl(ui, t);
                    small(ui, why.clone());
                    ui.horizontal(|ui| {
                        for (c, t) in [(Choice::Mine, "aus der Verzweigung"), (Choice::Theirs, "Hauptlinie"), (Choice::Both, "beides")] {
                            if btn(ui, t, 0.0, 0) {
                                choose = Some((k.clone(), c));
                            }
                        }
                    });
                }
            }
            ui.horizontal_wrapped(|ui| {
                for (t, on) in [("Sichern", true), ("Vergleichen", ready), ("Zusammenführen", ready), ("Zurück zum Projekt", true)] {
                    if btn(ui, t, 0.0, if on { 0 } else { 2 }) {
                        hit = Some(t);
                    }
                }
            });
        });
        if let Some((k, c)) = choose {
            if let Some(b) = &mut self.collab.branch {
                b.choose.insert(k, c);
            }
            if labels.len() == 1 {
                hit = Some("Zusammenführen");
            }
        }
        match hit {
            Some("Sichern") => {
                if self.collab_branch_save() {
                    self.say("Verzweigung gesichert.", MsgKind::Success);
                }
            }
            Some("Vergleichen") => {
                if self.collab_branch_save() {
                    let doc = self.collab_view().doc;
                    if let (Some(b), Some(l)) = (&self.collab.branch, &self.collab.live) {
                        self.collab.compare = Some(overlay::Compare::new(&doc, roles::ALL, ["Projekt jetzt".into(), format!("Verzweigung „{name}“")], l.rep.view.clone(), b.state.clone()));
                    }
                }
            }
            Some("Zusammenführen") => self.collab_branch_merge(),
            Some("Zurück zum Projekt") => {
                if self.collab_branch_save() {
                    self.collab_branch_close();
                }
            }
            _ => {}
        }
    }

    pub fn collab_branch_close(&mut self) {
        self.collab.branch = None;
        self.collab.merging = false;
        self.collab.compare = None;
        self.dirty = false;
        self.collab_show();
    }

    /// Sends what the branch changed as one change of the main line.
    pub fn collab_branch_merge(&mut self) {
        if !self.collab_branch_save() {
            return;
        }
        let (Some(l), Some(b)) = (&mut self.collab.live, &mut self.collab.branch) else { return };
        let Some(base) = &b.base else { return };
        let ids = compare::doubles(base, &b.state, &l.rep.base);
        let mut side = b.state.clone();
        if !ids.is_empty() {
            // both lines gave these numbers to new elements: the branch's get free ones
            let mut maps: HashMap<(Uid, bool), HashMap<u64, u64>> = HashMap::new();
            for (d, comps, id) in ids {
                let Some(n) = l.take_id(&d, comps) else {
                    l.toast("Es fehlen noch freie Nummern vom Host. Bitte gleich noch einmal versuchen.", MsgKind::Warning, None);
                    return;
                };
                maps.entry((d, comps)).or_default().insert(id, n);
            }
            side = compare::renumber(&side, base, &maps);
        }
        let m = compare::merge(base, &side, &l.rep.base, &b.choose);
        if !m.open.is_empty() {
            self.collab.merging = true;
            return;
        }
        if m.ops.is_empty() {
            l.toast("Die Verzweigung enthält nichts, was im Projekt fehlt.", MsgKind::Info, None);
        } else {
            let t = Txn { id: new_uid(), seen: l.rep.seq, label: format!("Verzweigung „{}“ zusammengeführt", b.branch.name), ops: m.ops, force: false, merge: Some(b.branch.id.clone()) };
            l.send_txn(t, m.from);
            let mut n = b.branch.clone();
            n.merged = Some(l.rep.seq);
            l.put_one("Verzweigung zusammengeführt", format!("m/branch/{}", n.id), &n);
        }
        self.collab_branch_close();
    }

    // ------------------------------------------------------------ knowledge and results

    fn collab_page_ui(&mut self, ctx: &egui::Context) {
        let mut goto = None;
        let sel = self.collab_selected();
        if let Some(mut p) = self.collab.work.page.take() {
            let Some(l) = &mut self.collab.live else { return };
            let old = l.lists.pages.iter().any(|x| x.id == p.id);
            let mut hit = None;
            let open = Dlg::new("collab_page", p.kind.label()).width(540.0).show(ctx, |ui| {
                row(ui, "Art", |ui| {
                    let n: Vec<&str> = PageKind::ALL.iter().map(|k| k.label()).collect();
                    let mut i = PageKind::ALL.iter().position(|k| *k == p.kind).unwrap_or(0);
                    if combo(ui, "pk", 260.0, &mut i, &n, true, None) {
                        p.kind = PageKind::ALL[i];
                    }
                });
                row(ui, "Titel", |ui| field(ui, &mut p.title, 360.0, true));
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut p.text).desired_rows(12).desired_width(f32::INFINITY).hint_text("Was wurde entschieden und warum? Was gilt?"));
                });
                links(ui, l, &p.links, &mut goto);
                if btn(ui, "Auswahl anhängen", 0.0, if sel.is_empty() { 2 } else { 0 }) {
                    p.links.extend(sel.clone());
                }
                if old {
                    small(ui, format!("Zuletzt {} am {}", l.name_of(&p.by), stamp(p.time)));
                }
                hit = footer(ui, &[("Löschen", old)], &[("OK", !p.title.trim().is_empty()), ("Abbrechen", true)]);
            });
            match hit {
                Some("OK") => {
                    l.put_one("Wissen", format!("m/page/{}", p.id), &p);
                }
                Some("Löschen") => {
                    l.put("Eintrag gelöscht", vec![(format!("m/page/{}", p.id), None)]);
                }
                Some(_) => {}
                None if open => self.collab.work.page = Some(p),
                None => {}
            }
        }
        if let Some(id) = self.collab.work.report.clone() {
            let Some(l) = &mut self.collab.live else { return };
            let Some(r) = l.lists.reports.iter().find(|r| r.id == id).cloned() else {
                return;
            };
            let mut hit = None;
            let open = Dlg::new("collab_report", r.title.clone()).resizable(vec2(560.0, 360.0)).show(ctx, |ui| {
                small(ui, format!("{}  ·  {}  ·  Revision {}", l.name_of(&r.by), stamp(r.time), r.rev));
                if r.rev != l.rep.rev {
                    note(ui, &format!("Das Projekt ist inzwischen bei Revision {}.", l.rep.rev));
                }
                egui::ScrollArea::both().max_height((ui.available_height() - 60.0).max(80.0)).show(ui, |ui| {
                    egui::Grid::new("collab_report_grid").striped(true).spacing(vec2(18.0, 5.0)).show(ui, |ui| {
                        r.head.iter().for_each(|h| lbl_bold(ui, h));
                        ui.end_row();
                        for x in &r.rows {
                            x.iter().for_each(|c| {
                                lbl(ui, c);
                            });
                            ui.end_row();
                        }
                        if r.rows.is_empty() {
                            lbl_dim(ui, "Nichts gefunden.");
                        }
                    });
                    links(ui, l, &r.links, &mut goto);
                });
                hit = footer(ui, &[("Löschen", r.by == l.me)], &[("Als CSV sichern …", true), ("Schließen", true)]);
            });
            if hit == Some("Löschen") {
                l.put("Ergebnis gelöscht", vec![(format!("m/report/{id}"), None)]);
            }
            if !open || matches!(hit, Some("Löschen" | "Schließen")) {
                self.collab.work.report = None;
            }
            if hit == Some("Als CSV sichern …") {
                let q = |s: &String| if s.contains([';', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.clone() };
                let line = |x: &Vec<String>| x.iter().map(q).collect::<Vec<_>>().join(";");
                let csv = std::iter::once(line(&r.head)).chain(r.rows.iter().map(line)).collect::<Vec<_>>().join("\n");
                self.collab_save_text("Ergebnis sichern", "csv", &r.title, csv);
            }
        }
        if let Some(k) = goto {
            self.collab_goto(&k);
        }
    }

    pub(super) fn collab_save_text(&mut self, title: &'static str, ext: &'static str, name: &str, text: String) {
        let name: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
        self.pick(super::super::creo::PickMode::Save, title, &format!("{} (.{ext})", ext.to_uppercase()), &[ext], None, &format!("{name}.{ext}"), move |app, p| {
            let write = move |app: &mut App, p: PathBuf| match std::fs::write(&p, text) {
                Ok(()) => app.say(format!("Gesichert: {}", p.display()), MsgKind::Success),
                Err(e) => app.say(format!("Nicht gesichert: {e}"), MsgKind::Error),
            };
            if p.exists() {
                app.ask_replace(title, &p.clone(), move |app| write(app, p));
            } else {
                write(app, p);
            }
        });
    }
}

/// Tasks along the days, with the lines of what waits for what.
fn timeline(ui: &mut egui::Ui, l: &Live, tasks: &[Task], zoom: &mut f32, show: &mut Option<Task>) {
    if *zoom <= 0.0 {
        *zoom = 26.0;
    }
    ui.horizontal(|ui| {
        lbl(ui, "Maßstab");
        ui.add(egui::Slider::new(zoom, 6.0..=80.0).show_value(false));
    });
    const DAY: f64 = 86_400_000.0;
    let span = |t: &Task| -> Option<(f64, f64)> {
        let (a, b) = (t.start.or(t.due)?, t.due.or(t.start)?);
        Some((a.min(b) as f64, a.max(b) as f64))
    };
    let mut list: Vec<(&Task, (f64, f64))> = tasks.iter().filter_map(|t| Some((t, span(t)?))).collect();
    list.sort_by(|a, b| a.1 .0.total_cmp(&b.1 .0));
    let without = tasks.len() - list.len();
    if list.is_empty() {
        note(ui, "Aufgaben mit Beginn oder Fälligkeit erscheinen hier.");
        return;
    }
    let now = now_ms() as f64;
    let from = list.iter().map(|x| x.1 .0).fold(now, f64::min) - DAY;
    let to = list.iter().map(|x| x.1 .1).fold(now, f64::max) + 3.0 * DAY;
    let from = (from / DAY).floor() * DAY;
    let (left, rh) = (190.0_f32, 26.0_f32);
    egui::ScrollArea::both().auto_shrink([false, false]).max_height((ui.available_height() - if without > 0 { 100.0 } else { 76.0 }).max(80.0)).show(ui, |ui| {
        let days = ((to - from) / DAY).ceil().min(3000.0);
        let size = vec2(left + days as f32 * *zoom, 26.0 + rh * list.len() as f32);
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        let p = ui.painter();
        let x = |t: f64| r.left() + left + ((t - from) / DAY) as f32 * *zoom;
        let every = (60.0 / *zoom).ceil().max(1.0) as usize;
        for d in (0..=days as usize).step_by(every) {
            let t = from + d as f64 * DAY;
            p.line_segment([pos2(x(t), r.top() + 18.0), pos2(x(t), r.bottom())], Stroke::new(1.0_f32, Color32::from_rgb(226, 230, 234)));
            p.text(pos2(x(t) + 2.0, r.top()), Align2::LEFT_TOP, stamp(t as u64).get(5..10).unwrap_or_default(), FontId::proportional(11.0), LABEL);
        }
        p.line_segment([pos2(x(now), r.top() + 16.0), pos2(x(now), r.bottom())], Stroke::new(1.5_f32, Color32::from_rgb(200, 36, 28)));
        let mut bars: HashMap<&str, Rect> = HashMap::new();
        for (i, (t, (a, b))) in list.iter().enumerate() {
            let y = r.top() + 26.0 + i as f32 * rh;
            let bar = Rect::from_min_max(pos2(x(*a), y + 4.0), pos2(x(*b).max(x(*a) + 8.0), y + rh - 6.0));
            let c = work_color(t.status);
            if t.kind == TaskKind::Milestone {
                let (m, s) = (pos2(x(*b), bar.center().y), 7.0);
                p.add(egui::Shape::convex_polygon(vec![m - vec2(0.0, s), m + vec2(s, 0.0), m + vec2(0.0, s), m - vec2(s, 0.0)], c, Stroke::NONE));
            } else {
                p.rect_filled(bar, 3.0, c.gamma_multiply(0.35));
                p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * t.progress(tasks), bar.height())), 3.0, c);
            }
            let row = Rect::from_min_size(pos2(r.left(), y), vec2(left - 6.0, rh));
            p.with_clip_rect(row.intersect(ui.clip_rect())).text(row.left_center() + vec2(22.0, 0.0), Align2::LEFT_CENTER, format!("#{} {}", t.no, t.title), FontId::proportional(12.5), TEXT);
            if let Some(w) = t.assignees.first().and_then(|u| l.person(u)) {
                paint_avatar(p, row.left_center() + vec2(9.0, 0.0), &w, true, 16.0);
            }
            bars.insert(&t.id, bar);
            let whole = Rect::from_min_max(row.min, pos2(r.right(), y + rh));
            if ui.interact(whole, ui.id().with(("tl", &t.id)), Sense::click()).on_hover_text(format!("{}\n{}", t.title, t.status.label())).clicked() {
                *show = Some((*t).clone());
            }
        }
        for (t, _) in &list {
            for n in &t.needs {
                if let (Some(a), Some(b)) = (bars.get(n.as_str()), bars.get(t.id.as_str())) {
                    let (s, e) = (a.right_center(), b.left_center());
                    let late = a.right() > b.left() + 1.0;
                    let st = Stroke::new(1.2_f32, if late { Color32::from_rgb(200, 36, 28) } else { LABEL });
                    let m = s.x.max(a.right()) + 5.0;
                    p.add(egui::Shape::line(vec![s, pos2(m, s.y), pos2(m, e.y), e], st));
                    p.add(egui::Shape::convex_polygon(vec![e, e + vec2(-5.0, -3.5), e + vec2(-5.0, 3.5)], st.color, Stroke::NONE));
                }
            }
        }
    });
    if without > 0 {
        small(ui, format!("{without} Aufgaben ohne Termin"));
    }
}

/// The lists of tasks that come with the program.
fn builtin(i: usize) -> Vec<Task> {
    let mk = |k: TaskKind, t: &str, c: &[&str]| {
        let mut x = Task::new(k, t);
        x.criteria = c.iter().map(|t| Check { id: new_uid(), text: (*t).into(), done: false }).collect();
        x
    };
    let mut l = match i {
        0 => vec![
            mk(TaskKind::Task, "Entwurf", &["Anschlussmaße abgestimmt", "Bauraum eingehalten"]),
            mk(TaskKind::Task, "Ausarbeitung", &["Radien und Fasen", "Werkstoff angegeben"]),
            mk(TaskKind::Task, "Prüfung", &["Keine Durchdringungen", "Freigabe erteilt"]),
            mk(TaskKind::Task, "Zeichnung", &["Alle Funktionsmaße", "Toleranzen und Oberflächen"]),
        ],
        1 => vec![mk(TaskKind::Change, "Änderung beschreiben", &["Grund", "Betroffene Teile"]), mk(TaskKind::Task, "Änderung umsetzen", &["Abhängige Teile geprüft"]), mk(TaskKind::Task, "Änderung prüfen und freigeben", &[])],
        _ => vec![
            mk(TaskKind::Checklist, "Fertigungsunterlagen", &["Zeichnungen vollständig", "Stückliste geprüft", "Werkstoffe festgelegt"]),
            mk(TaskKind::Task, "Freigabeprüfung", &["Alle Prüfungen abgeschlossen"]),
            mk(TaskKind::Milestone, "Fertigungsfreigabe", &[]),
        ],
    };
    for i in 1..l.len() {
        l[i].needs = vec![l[i - 1].id.clone()];
    }
    l
}

/// Tasks of a template with ids of their own, unassigned and open.
fn fresh(l: Vec<Task>) -> Vec<Task> {
    let ids: HashMap<Uid, Uid> = l.iter().map(|t| (t.id.clone(), new_uid())).collect();
    l.into_iter()
        .map(|t| {
            let mut n = Task::new(t.kind, &t.title);
            n.id = ids[&t.id].clone();
            (n.text, n.priority) = (t.text, t.priority);
            n.needs = t.needs.iter().filter_map(|x| ids.get(x).cloned()).collect();
            n.parent = t.parent.and_then(|x| ids.get(&x).cloned());
            let open = |c: Vec<Check>| c.into_iter().map(|c| Check { id: new_uid(), done: false, ..c }).collect();
            (n.checklist, n.criteria) = (open(t.checklist), open(t.criteria));
            n
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_read_in_both_ways() {
        assert_eq!(day("2026-05-31"), day("31.5.2026"));
        assert!(day("31.2.2026").is_none() && day("").is_none());
        assert_eq!(stamp(day("2026-05-31").unwrap()).get(..10), Some("2026-05-31"));
    }

    #[test]
    fn templates_keep_their_order_with_new_ids() {
        let a = builtin(0);
        let b = fresh(a.clone());
        assert_eq!(b.len(), a.len());
        assert!(b.iter().all(|t| a.iter().all(|x| x.id != t.id)));
        assert_eq!(b[2].needs, [b[1].id.clone()]);
    }
}
