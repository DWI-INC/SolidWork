//! Scenes for pictures (FREO_DEMO=collab:<scene>): a session with three more programs in the
//! same process, connected through the network like any others.

use super::*;
use crate::collab::proto::Admin;
use std::cell::RefCell;

thread_local! {
    static OTHERS: RefCell<Vec<App>> = const { RefCell::new(vec![]) };
}

fn settle(me: &mut App, others: &mut [App], ok: impl Fn(&App, &[App]) -> bool) {
    let t = Instant::now();
    while !ok(me, others) && t.elapsed() < Duration::from_secs(30) {
        me.collab_tick();
        for o in others.iter_mut() {
            o.collab_tick();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ready(a: &App) -> bool {
    a.collab.live.as_ref().is_some_and(|l| l.online() && l.opened && l.rep.pending.is_empty())
}

fn put<T: serde::Serialize>(a: &mut App, kind: &str, id: &str, v: &T) {
    if let Some(l) = &mut a.collab.live {
        l.put_one("Eintrag", format!("m/{kind}/{id}"), v);
    }
}

impl App {
    pub fn collab_demo_tick(&mut self) {
        OTHERS.with(|o| {
            for a in o.borrow_mut().iter_mut() {
                a.collab_tick();
            }
        });
    }

    pub fn collab_demo(&mut self, scene: &str) {
        if std::env::var_os("SOLIDWORK_COLLAB_DIR").is_none() {
            std::env::set_var("SOLIDWORK_COLLAB_DIR", std::env::temp_dir().join(format!("solidwork-demo-{}", std::process::id())));
        }
        let data = super::super::demo::sample_assembly();
        self.data = data.skeleton.clone();
        self.asm = Some(super::super::assembly::AsmSession::new(data));
        self.tab = Tab::Collab;
        self.asm_regenerate(false);
        self.fit_pending = true;
        self.collab.name = "David".into();
        let o = Options { port: 0, bind: std::net::Ipv4Addr::LOCALHOST.into(), public: false, announce: false };
        self.collab.test = Some(o.clone());
        match scene {
            "off" => return,
            "start" => return self.collab_start_dialog(),
            "join" => return self.collab_join_dialog(),
            _ => {}
        }
        self.collab_host("Lagerbock", None, |s| (s.approval, s.default_role) = (false, "lead".into()));
        settle(self, &mut [], |a, _| ready(a));
        let Some((addr, print)) = self.collab.live.as_ref().and_then(|l| Some((l.server.as_ref()?.addr, l.print.clone()))) else { return };
        let mut others: Vec<App> = vec![];
        for (n, team) in [("Anna Berg", "Mechanik"), ("Cem Kaya", "Antrieb"), ("Lea Vogt", "Prüfung")] {
            let mut a = App::new(None);
            a.collab.name = n.into();
            a.collab.test = Some(o.clone());
            a.collab_join(Goal { addrs: vec![addr], print: Some(print.clone()), session: None, login: Login::Open, name: n.into(), color: None, team: team.into() });
            others.push(a);
        }
        settle(self, &mut others, |a, o| ready(a) && o.iter().all(ready));
        let ids: Vec<Uid> = others.iter().filter_map(|a| a.collab.live.as_ref().map(|l| l.me.clone())).collect();
        let (Some(l), 3) = (&self.collab.live, ids.len()) else { return };
        let me = l.me.clone();
        let root = l.root().unwrap_or_default();
        let comp = |i: u64| format!("d/{root}/c/{i}");
        let day = |d: i64| Some((now_ms() as i64 + d * 86_400_000) as u64);
        // who does what
        for (i, who, st, m) in [(101, 0, Work::InProgress, Maturity::Draft), (102, 1, Work::AwaitingReview, Maturity::ALL[2]), (100, 0, Work::Approved, Maturity::ALL[2])] {
            let o = Ownership { owners: vec![ids[who].clone()], status: st, maturity: Some(m), due: day(5), ..Ownership::new(&comp(i)) };
            if let Some(l) = &mut self.collab.live {
                l.put_one("Zuständigkeit", roles::own_key(&comp(i)), &o);
            }
        }
        let list = [("Lagerbock verstärken", Work::InProgress, 0, Priority::High, -3, 1), ("Wellenende anfasen", Work::Assigned, 1, Priority::Normal, 2, 5), ("Schrauben M10 prüfen", Work::AwaitingReview, 2, Priority::Normal, 5, 8), ("Zeichnung Grundplatte", Work::Unassigned, 0, Priority::Low, 9, 14), ("Bauraum abstimmen", Work::Assigned, 0, Priority::Normal, -8, -4)];
        let mut last: Option<Uid> = None;
        for (t, st, who, p, a, b) in list {
            let mut x = Task::new(TaskKind::Task, t);
            (x.status, x.priority, x.start, x.due) = (st, p, day(a), day(b));
            if st != Work::Unassigned {
                x.assignees = vec![ids[who].clone()];
            }
            x.needs = last.take().into_iter().collect();
            last = Some(x.id.clone());
            put(self, "task", &x.id.clone(), &x);
        }
        // annotation with its place on the model
        let view = self.collab_view();
        let link = Link { label: "PILLOW_BLOCK, Fläche".into(), ver: 0, rev: 0, view: Some(view.clone()), to: Target::Face { owner: Some(101), key: comp(101), p: [0.0, 75.0, 10.0], n: [0.0, 1.0, 0.0] } };
        for (k, t, lines, c) in [(NoteKind::Pin, "Hier fehlt eine Schmierbohrung M6", vec![vec![[0.0, 75.0, 10.0]]], COLORS[1]), (NoteKind::Arrow, "Kante brechen", vec![vec![[70.0, 60.0, 25.0], [40.0, 75.0, 25.0]]], COLORS[3])] {
            let n = Note { id: new_uid(), kind: k, text: t.into(), by: ids[2].clone(), time: now_ms(), color: c, at: link.clone(), lines, resolved: None, history: vec![] };
            put(&mut others[2], "note", &n.id.clone(), &n);
        }
        settle(self, &mut others, |a, o| ready(a) && o.iter().all(ready));
        for (who, t, l) in [(0, "Der Bock bekommt 65 mm Höhe, dann passt die Welle.", vec![]), (2, "Bitte noch die Schmierbohrung vorsehen, siehe Fläche.", vec![link.clone()]), (1, "@David die Welle ist fertig und wartet auf die Prüfung.", vec![])] {
            let m = Message { id: new_uid(), chan: GLOBAL.into(), by: ids[who].clone(), time: now_ms(), text: t.into(), links: l, mentions: if who == 1 { vec![me.clone()] } else { vec![] }, ..Default::default() };
            put(&mut others[who], "msg", &m.id.clone(), &m);
            settle(self, &mut others, |a, o| ready(a) && o.iter().all(ready));
        }
        let v = Version { id: new_uid(), name: "Entwurf 1".into(), text: "Vor der Änderung am Bock".into(), seq: 0, rev: 0, by: me.clone(), time: 0, tags: vec!["Prüfstand".into()], auto: false, released: false };
        put(self, "ver", &v.id.clone(), &v);
        settle(self, &mut others, |a, o| ready(a) && o.iter().all(ready));
        let before = self.collab.live.as_ref().map_or(0, |l| l.rep.seq);
        // a real change by somebody else
        let block = self.asm.as_ref().and_then(|a| a.data.part("PILLOW_BLOCK")).map(|p| p.data.uid.clone()).unwrap_or_default();
        if others[0].collab_open_doc(&block) {
            others[0].commit("Bock erhöht", |m| {
                if let Some(FeatureKind::Extrude(e)) = m.features.iter_mut().find(|f| f.id == 10).map(|f| &mut f.kind) {
                    e.depth = Dim::v(68.0);
                }
            });
        }
        settle(self, &mut others, |a, o| ready(a) && o.iter().all(ready) && a.collab.live.as_ref().is_some_and(|l| l.rep.seq > before));
        let r = Review { id: new_uid(), no: 0, title: "Welle Ø 30".into(), text: "Bitte Passung und Länge prüfen.".into(), scope: comp(102), rev: 0, sum: Default::default(), from_rev: 0, by: ids[1].clone(), time: 0, reviewers: vec![me.clone()], needed: 1, votes: vec![], state: ReviewState::Open, release: false, checklist: vec![Check { id: new_uid(), text: "Maße und Toleranzen".into(), done: true }, Check { id: new_uid(), text: "Werkstoff angegeben".into(), done: false }], task: None };
        put(&mut others[1], "review", &r.id.clone(), &r);
        others[2].collab_look(&view);
        settle(self, &mut others, |a, o| ready(a) && o.iter().all(ready));
        self.collab.show = true;
        self.collab.page = match scene {
            "tasks" | "board" | "timeline" | "task" => Page::Tasks,
            "chat" => Page::Chat,
            "voice" => Page::Voice,
            "notes" => Page::Notes,
            "reviews" | "compare" => Page::Reviews,
            "versions" => Page::Versions,
            "conflicts" => Page::Conflicts,
            "activity" => Page::Activity,
            _ => Page::People,
        };
        if let Some(l) = &mut self.collab.live {
            l.toasts.clear();
        }
        match scene {
            "invite" => self.collab_invite_dialog(),
            "manage" => self.collab_manage_dialog(),
            "board" => self.collab.work.board = Some(0),
            "timeline" => self.collab.work.board = Some(1),
            "task" => {
                let t = self.collab.live.as_ref().and_then(|l| l.lists.tasks.first().cloned());
                self.collab.work.task = t;
            }
            "voice" => {
                self.collab.audio = Some(Audio::Buffers { mic: Default::default(), out: Default::default() });
                self.collab_talk(Some(GLOBAL.into()));
            }
            "compare" => self.collab_compare_with(before, "Entwurf 1".into(), &format!("D/{block}")),
            "locked" => {
                if others[0].in_asm() || others[0].collab_open_doc(&block) {
                    others[0].edit_feature(10);
                }
                settle(self, &mut others, |a, _| a.collab.live.as_ref().is_some_and(|l| !l.locks.is_empty()));
                self.collab_open_doc(&block);
                self.collab_may_edit(10, false);
            }
            "conflicts" => {
                if let Some(l) = &mut self.collab.live {
                    l.client.cut();
                }
                settle(self, &mut others, |a, _| a.collab.live.as_ref().is_some_and(|l| l.lost.is_some()));
                if let Some(l) = &mut self.collab.live {
                    l.lost = Instant::now().checked_sub(live::GRACE + Duration::from_secs(5));
                }
                self.collab_open_doc(&block);
                self.commit("Bock niedriger", |m| {
                    if let Some(FeatureKind::Extrude(e)) = m.features.iter_mut().find(|f| f.id == 10).map(|f| &mut f.kind) {
                        e.depth = Dim::v(55.0);
                    }
                });
                others[0].commit("Bock erhöht", |m| {
                    if let Some(FeatureKind::Extrude(e)) = m.features.iter_mut().find(|f| f.id == 10).map(|f| &mut f.kind) {
                        e.depth = Dim::v(72.0);
                    }
                });
                settle(self, &mut others, |a, _| a.collab.live.as_ref().is_some_and(|l| !l.drafts.is_empty()));
            }
            _ => {}
        }
        if let Some(l) = &mut self.collab.live {
            let _ = l.ask(|req| Up::Admin { req, cmd: Admin::Log });
        }
        OTHERS.with(|o| *o.borrow_mut() = others);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, pos2, vec2, Event, Modifiers, PointerButton, Rect};

    fn draw(app: &mut App, ctx: &egui::Context, events: Vec<Event>) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 900.0))), events, focused: true, ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            app.collab_tick();
            app.collab_demo_tick();
            app.collab_keys(ctx);
            egui::TopBottomPanel::top("r").show(ctx, |ui| ui.horizontal(|ui| app.collab_ribbon(ui)));
            egui::TopBottomPanel::bottom("s").show(ctx, |ui| ui.horizontal(|ui| app.collab_status(ui)));
            app.collab_panel(ctx);
            egui::CentralPanel::default().show(ctx, |_| {});
            app.collab_windows(ctx);
        });
    }

    /// Every page and dialog is drawn, and clicking anywhere on them breaks nothing: neither the
    /// window nor what the participants share.
    #[test]
    fn every_page_and_button() {
        let scenes = ["start", "join", "invite", "manage", "people", "tasks", "board", "timeline", "task", "chat", "voice", "notes", "reviews", "versions", "conflicts", "activity", "compare", "locked"];
        let mut x = 2463534242u64;
        let mut dice = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        for s in scenes {
            let ctx = egui::Context::default();
            let mut app = App::new(None);
            app.collab_demo(s);
            assert_eq!(app.collab.on(), !matches!(s, "start" | "join"), "{s}: {:?}", app.collab.start_error);
            for _ in 0..4 {
                draw(&mut app, &ctx, vec![]);
            }
            for i in 0..150 {
                // mostly on the sidebar and where dialogs are
                let at = if i % 2 == 0 { pos2(1050.0 + dice(350) as f32, 60.0 + dice(800) as f32) } else { pos2(350.0 + dice(750) as f32, 100.0 + dice(700) as f32) };
                let b = |pressed| Event::PointerButton { pos: at, button: if i % 11 == 0 { PointerButton::Secondary } else { PointerButton::Primary }, pressed, modifiers: Modifiers::NONE };
                draw(&mut app, &ctx, vec![Event::PointerMoved(at), b(true)]);
                draw(&mut app, &ctx, vec![b(false)]);
                if i % 13 == 0 {
                    draw(&mut app, &ctx, vec![Event::Text("Probe 1".into())]);
                }
                // questions are answered with no
                app.questions.clear();
            }
            if let Some(l) = &app.collab.live {
                assert!(l.rep.base.verify(), "{s}");
            }
            OTHERS.with(|o| o.borrow_mut().clear());
        }
    }
}
