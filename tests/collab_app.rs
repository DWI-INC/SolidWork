//! The whole program several times over: every participant is an `App` of its own with its own
//! model, connected through the host only. First the aircraft workflow of the specification.

use freo::app::collab::{Live, Page};
use freo::app::App;
use freo::collab::client::{Login, State, Target};
use freo::collab::entity::*;
use freo::collab::meta::{self, *};
use freo::collab::project;
use freo::collab::proto::{Admin, Reply, Up};
use freo::collab::replica::Choice;
use freo::collab::roles::{self, all};
use freo::collab::server::{saved, Options};
use freo::collab::voice::Audio;
use freo::kernel::math::V3;
use freo::model::assembly::*;
use freo::model::features::*;
use freo::sketch::sketch::Sketch;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// One folder for all tests of this program, and one test at a time: each starts several
/// programs that calculate.
fn alone() -> MutexGuard<'static, ()> {
    static M: Mutex<()> = Mutex::new(());
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let g = M.lock().unwrap_or_else(|e| e.into_inner());
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        std::env::set_var("SOLIDWORK_COLLAB_DIR", d.path());
        d
    });
    g
}

fn plate(name: &str, w: f64, l: f64, h: f64) -> ModelData {
    let mut m = ModelData::new_part(name);
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(TOP_ID));
    e.sketch = Sketch::rect(w, l, 0.0, 0.0);
    e.depth = Dim::v(h);
    m.features.push(Feature { id: 10, name: "Körper".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(e) });
    m.next_id = 20;
    m
}

/// Fuselage, two wings on brackets, landing gear and engine.
fn aircraft() -> AssemblyData {
    let mut a = AssemblyData::new("FLUGZEUG");
    let parts = [("RUMPF", 200.0, 1200.0, 180.0, [0.0, 0.0, 0.0]), ("FLUEGEL_LINKS", 900.0, 250.0, 30.0, [-560.0, 90.0, 0.0]), ("FLUEGEL_RECHTS", 900.0, 250.0, 30.0, [560.0, 90.0, 0.0]), ("FLUEGELHALTER", 40.0, 60.0, 12.0, [-105.0, 75.0, 0.0]), ("FAHRWERK", 300.0, 80.0, 120.0, [0.0, -125.0, 100.0]), ("TRIEBWERK", 120.0, 160.0, 120.0, [0.0, 30.0, -690.0])];
    for (i, (n, w, l, h, p)) in parts.into_iter().enumerate() {
        a.add_part(plate(n, w, l, h), None);
        let mut c = Component::new(100 + i as u64, n, Placement::translation(V3::from_array(p)));
        c.constraints.push(AsmConstraint::new(AsmCType::Fix));
        a.components.push(c);
    }
    a.next_id = 110;
    a
}

/// One seat: the program and its sound.
struct Seat {
    app: App,
    name: String,
    mic: Arc<Mutex<VecDeque<f32>>>,
    out: Arc<Mutex<Vec<f32>>>,
}

impl Seat {
    fn new(name: &str) -> Seat {
        let mut app = App::new(None);
        app.collab.name = name.into();
        app.collab.test = Some(Options { port: 0, bind: "127.0.0.1".parse().unwrap(), public: false, announce: false });
        let (mic, out): (Arc<Mutex<VecDeque<f32>>>, Arc<Mutex<Vec<f32>>>) = Default::default();
        app.collab.audio = Some(Audio::Buffers { mic: mic.clone(), out: out.clone() });
        Seat { app, name: name.into(), mic, out }
    }
    fn live(&self) -> &Live {
        self.app.collab.live.as_ref().unwrap_or_else(|| panic!("{} ist nicht in der Sitzung: {:?} {:?}", self.name, self.app.collab.join_error, self.app.collab.last_end))
    }
    fn live_mut(&mut self) -> &mut Live {
        self.app.collab.live.as_mut().unwrap()
    }
    fn on(&self) -> bool {
        self.app.collab.live.as_ref().is_some_and(|l| l.online() && l.opened)
    }
    fn uid(&self, part: &str) -> Uid {
        project::docs(&self.live().rep.view).into_iter().find(|(_, h)| h["name"] == part).unwrap_or_else(|| panic!("{part} fehlt")).0
    }
    fn comp(&self, part: &str) -> u64 {
        self.app.asm.as_ref().unwrap().data.components.iter().find(|c| c.part == part).unwrap().id
    }
    fn key(&self, part: &str) -> Key {
        format!("d/{}/c/{}", self.app.asm.as_ref().unwrap().data.uid, self.comp(part))
    }
    /// The part as this program has it now, open or not.
    fn part(&self, part: &str) -> ModelData {
        let a = self.app.asm.as_ref().unwrap();
        if a.editing.is_some() && self.app.data.name == part {
            return self.app.data.clone();
        }
        a.data.part(part).unwrap().data.clone()
    }
    fn open(&mut self, part: &str) {
        let u = self.uid(part);
        assert!(self.app.collab_open_doc(&u), "{} kann {part} nicht öffnen", self.name);
    }
    fn close(&mut self) {
        let r = self.live().root().unwrap();
        assert!(self.app.collab_open_doc(&r));
    }
    /// Another height of the body, made as in the program: open the part, change, go back.
    fn height(&mut self, part: &str, h: f64) {
        self.open(part);
        self.app.commit("Höhe geändert.", |m| {
            if let FeatureKind::Extrude(e) = &mut m.features.iter_mut().find(|f| f.id == 10).unwrap().kind {
                e.depth = Dim::v(h);
            }
        });
        self.app.collab_tick();
        self.close();
    }
    fn get_height(&self, part: &str) -> f64 {
        let m = self.part(part);
        let FeatureKind::Extrude(e) = &m.features.iter().find(|f| f.id == 10).unwrap().kind else { panic!() };
        e.depth.0.parse().unwrap()
    }
    fn put<T: serde::Serialize>(&mut self, kind: &str, id: &str, v: &T) {
        self.live_mut().put_one("Eintrag", format!("m/{kind}/{id}"), v).unwrap_or_else(|| panic!("nichts geändert"));
    }
}

fn wait(s: &mut [Seat], what: &str, mut f: impl FnMut(&mut [Seat]) -> bool) {
    let t = Instant::now();
    while !f(s) {
        for x in s.iter_mut() {
            x.app.collab_tick();
        }
        std::thread::sleep(Duration::from_millis(4));
        assert!(
            t.elapsed() < Duration::from_secs(120),
            "{what} blieb aus: {:?}",
            s.iter().map(|s| (s.name.clone(), s.app.collab.live.as_ref().map(|l| (l.state.clone(), l.rep.seq, l.rep.pending.len(), l.drafts.len(), l.toasts.iter().map(|t| t.text.clone()).collect::<Vec<_>>())))).collect::<Vec<_>>()
        );
    }
}

/// All windows show what the host has: the typed models, not only the entries.
fn same(s: &mut [Seat]) {
    wait(s, "der gemeinsame Stand", |s| {
        let on: Vec<&Seat> = s.iter().filter(|x| x.app.collab.on()).collect();
        let top = on.iter().map(|x| x.live().rep.seq).max().unwrap();
        on.iter().all(|x| x.on() && x.live().rep.seq == top && x.live().rep.pending.is_empty())
    });
    // what arrived last goes into the window with the next frame
    for x in s.iter_mut() {
        for _ in 0..3 {
            x.app.collab_tick();
        }
    }
    let first = s[0].live().rep.base.sum();
    let plain = |a: &App| {
        let mut d = match live_root(a) {
            project::Root::Asm(d) => d,
            _ => unreachable!(),
        };
        // numbers for new things are each program's own
        d.next_id = 0;
        d.skeleton.next_id = 0;
        d.parts.iter_mut().for_each(|p| {
            p.data.next_id = 0;
            p.source = None;
        });
        serde_json::to_value(d).unwrap()
    };
    let want = plain(&s[0].app);
    for x in s.iter().filter(|x| x.app.collab.on()) {
        assert_eq!(x.live().rep.base.sum(), first, "{}", x.name);
        assert_eq!(plain(&x.app), want, "{} zeigt etwas anderes", x.name);
    }
}

fn live_root(a: &App) -> project::Root {
    freo::app::collab::live::open_project(a).0
}

/// A host with the aircraft and people with these roles, all connected.
fn team(roles: &[(&str, &str)]) -> Vec<Seat> {
    let mut host = Seat::new("Halil");
    host.app.creo.home = false;
    let a = aircraft();
    host.app.data = a.skeleton.clone();
    host.app.asm = Some(freo::app::assembly::AsmSession::new(a));
    host.app.regenerate(false);
    host.app.collab_host("Flugzeug", Some("geheimer Flug".into()), |s| {
        s.approval = false;
        s.default_role = "engineer".into();
    });
    let mut s = vec![host];
    wait(&mut s, "der Start der Sitzung", |s| s[0].on());
    for (name, role) in roles {
        let cmd = Admin::Invite { role: role.to_string(), minutes: 5, uses: 1, direct: true };
        let req = s[0].live_mut().ask(|req| Up::Admin { req, cmd });
        wait(&mut s, "die Einladung", |s| s[0].live().replies.contains_key(&req));
        let Some(Reply::Invite { long, .. }) = s[0].live_mut().replies.remove(&req) else { panic!() };
        let c = freo::collab::auth::Code::parse(&long).unwrap();
        let addr = std::net::SocketAddr::new("127.0.0.1".parse().unwrap(), c.port);
        let mut x = Seat::new(name);
        x.app.collab_join(Target { addrs: vec![addr], print: c.print.map(|p| p.to_vec()), session: None, login: Login::Invite { id: c.id, secret: c.secret }, name: name.to_string(), color: None, team: String::new() });
        s.push(x);
    }
    wait(&mut s, "der Beitritt aller", |s| s.iter().all(Seat::on));
    s
}

#[test]
fn the_aircraft_workflow() {
    let _g = alone();
    // project manager, and engineers for wings, fuselage, landing gear, engine
    let mut s = team(&[("Petra", "manager"), ("Lena", "lead"), ("Emil", "engineer"), ("Edda", "engineer"), ("Erik", "engineer")]);
    let id: Vec<Uid> = s.iter().map(|x| x.live().me.clone()).collect();
    let (petra, lena, emil, edda, erik) = (1, 2, 3, 4, 5);
    // ---- everybody has an own program with the whole aircraft ----
    for x in &s {
        assert_eq!(x.app.asm.as_ref().unwrap().data.components.len(), 6);
        assert!(!x.app.asm.as_ref().unwrap().res.display.topo.faces.is_empty());
    }
    // ---- the project manager assigns ----
    let area = Area { id: new_uid(), name: "Linker Flügel".into(), parent: None, members: vec![s[petra].key("FLUEGEL_LINKS"), s[petra].key("FLUEGELHALTER")] };
    s[petra].put("area", &area.id, &area);
    let rest = [(roles::area_scope(&area.id), emil), (s[petra].key("FLUEGEL_RECHTS"), edda), (s[petra].key("RUMPF"), edda), (s[petra].key("FAHRWERK"), erik), (s[petra].key("TRIEBWERK"), erik)];
    for (scope, who) in &rest {
        let o = Ownership { owners: vec![id[*who].clone()], status: Work::Assigned, ..Ownership::new(scope) };
        s[petra].live_mut().put_one("Zuständigkeit", roles::own_key(scope), &o).unwrap();
        let mut t = Task::new(TaskKind::Task, &format!("Ausarbeiten: {scope}"));
        t.assignees = vec![id[*who].clone()];
        t.status = Work::Assigned;
        s[petra].put("task", &t.id.clone(), &t);
    }
    same(&mut s);
    assert_eq!(s[emil].live().lists.tasks.iter().filter(|t| t.assignees.contains(&id[emil])).count(), 1);
    assert!(s[emil].live().toasts.iter().any(|t| t.text.contains("zugewiesen")));
    // ---- all work at the same time on their own components ----
    s[emil].height("FLUEGEL_LINKS", 32.0);
    s[edda].height("FLUEGEL_RECHTS", 34.0);
    s[erik].height("FAHRWERK", 125.0);
    s[edda].height("RUMPF", 185.0);
    s[erik].height("TRIEBWERK", 130.0);
    same(&mut s);
    // the lead engineer sees it all in the complete aircraft
    for (p, h) in [("FLUEGEL_LINKS", 32.0), ("FLUEGEL_RECHTS", 34.0), ("FAHRWERK", 125.0), ("RUMPF", 185.0), ("TRIEBWERK", 130.0)] {
        assert_eq!(s[lena].get_height(p), h, "{p}");
    }
    // ---- nobody works on what is somebody else's ----
    let before = s[0].live().rep.rev;
    s[erik].open("FLUEGEL_LINKS");
    assert!(!s[erik].app.collab_may_edit(10, false), "Erik darf den linken Flügel nicht bearbeiten");
    s[erik].app.commit("Eingriff", |m| m.appearance.color = [1.0, 0.0, 0.0]);
    wait(&mut s, "die Ablehnung", |s| !s[erik].live().drafts.is_empty() || s[erik].live().toasts.iter().any(|t| t.text.contains("nicht übernommen")));
    s[erik].close();
    let d: Vec<String> = s[erik].live().drafts.iter().map(|d| d.id().to_string()).collect();
    for d in d {
        s[erik].app.collab_resolve(&d, &HashMap::new(), false, true);
    }
    same(&mut s);
    assert_eq!(s[0].live().rep.rev, before);
    assert_ne!(s[erik].part("FLUEGEL_LINKS").appearance.color, [1.0, 0.0, 0.0], "die abgelehnte Farbe ist noch zu sehen");
    // ---- the lead engineer finds a wrong bracket: annotation on its face, call, change request ----
    let good = s[lena].live().rep.rev;
    let key = s[lena].key("FLUEGELHALTER");
    let at = s[lena].app.collab_link(meta::Target::Face { owner: Some(s[lena].comp("FLUEGELHALTER")), key: key.clone(), p: [-105.0, 87.0, 0.0], n: [0.0, 1.0, 0.0] }).unwrap();
    let note = Note { id: new_uid(), kind: NoteKind::Pin, text: "Halter ist zu dünn: 12 statt 16 mm".into(), by: id[lena].clone(), time: now_ms(), color: COLORS[1], at: at.clone(), lines: vec![vec![[-105.0, 87.0, 0.0]]], resolved: None, history: vec![] };
    s[lena].put("note", &note.id, &note);
    let mut t = Task::new(TaskKind::Change, "Flügelhalter auf 16 mm verstärken");
    t.assignees = vec![id[emil].clone()];
    t.links = vec![at];
    s[lena].put("task", &t.id, &t);
    same(&mut s);
    assert!(s[emil].live().toasts.iter().any(|t| t.text.contains("angemerkt")), "der Verantwortliche wurde nicht benachrichtigt");
    // a click on the reference shows the bracket
    let l = s[emil].live().lists.notes[0].at.clone();
    assert_eq!(freshness(&s[emil].live().rep.view, &l), Fresh::Current);
    s[emil].app.collab_goto(&l);
    // voice: both in the channel for all; Emil hears Lena, and only while her microphone is on
    s[lena].app.collab_talk(Some(GLOBAL.into()));
    s[emil].app.collab_talk(Some(GLOBAL.into()));
    let tone = |n: usize| (0..n).map(|i| 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin());
    let loud = |s: &Seat| {
        let o = std::mem::take(&mut *s.out.lock().unwrap());
        o.iter().map(|x| x.abs()).fold(0.0, f32::max)
    };
    wait(&mut s, "beide im Kanal", |s| s[lena].live().peers.iter().filter(|p| p.voice.is_some()).count() == 2 && s[emil].live().peers.iter().filter(|p| p.voice.is_some()).count() == 2);
    s[lena].mic.lock().unwrap().extend(tone(24_000));
    let t0 = Instant::now();
    wait(&mut s, "Stille", |_| t0.elapsed() > Duration::from_millis(800));
    assert!(loud(&s[emil]) < 0.01, "zu hören, obwohl das Mikrofon aus ist");
    s[lena].mic.lock().unwrap().clear();
    s[lena].app.collab_sound(|v| (v.mic, v.push, v.noise, v.gate) = (true, false, false, 0.0));
    let mut heard = 0.0f32;
    wait(&mut s, "Lenas Stimme", |s| {
        let mut m = s[lena].mic.lock().unwrap();
        if m.len() < 4800 {
            m.extend(tone(4800));
        }
        drop(m);
        heard = heard.max(loud(&s[emil]));
        heard > 0.05
    });
    s[lena].app.collab_talk(None);
    s[emil].app.collab_talk(None);
    // ---- the engineer changes the bracket ----
    s[emil].height("FLUEGELHALTER", 16.0);
    same(&mut s);
    assert_eq!(s[lena].get_height("FLUEGELHALTER"), 16.0);
    assert_eq!(s[lena].app.asm.as_ref().unwrap().res.parts.len(), 6);
    // the reference says that the bracket has changed since
    let l = s[lena].live().lists.notes[0].at.clone();
    assert_eq!(freshness(&s[lena].live().rep.view, &l), Fresh::Changed);
    // ---- review of exactly this revision ----
    let scope = format!("D/{}", s[emil].uid("FLUEGELHALTER"));
    let r = Review { id: new_uid(), no: 0, title: "Flügelhalter 16 mm".into(), text: String::new(), scope: scope.clone(), rev: 0, sum: Default::default(), from_rev: 0, by: id[emil].clone(), time: 0, reviewers: vec![id[lena].clone()], needed: 1, votes: vec![], state: ReviewState::Open, release: false, checklist: vec![], task: Some(t.id.clone()) };
    s[emil].put("review", &r.id, &r);
    same(&mut s);
    // she compares the revision before with the one now
    let q = s[lena].live_mut().ask(|req| Up::History { req, before: u64::MAX, count: 200 });
    wait(&mut s, "der Verlauf", |s| s[lena].live().replies.contains_key(&q));
    let Some(Reply::History(h)) = s[lena].live_mut().replies.remove(&q) else { panic!() };
    let seq = h.iter().find(|h| h.is_cad() && h.rev == good).unwrap().seq;
    let q = s[lena].live_mut().ask(|req| Up::State { req, seq });
    wait(&mut s, "der frühere Stand", |s| s[lena].live().replies.contains_key(&q));
    let Some(Reply::State(old)) = s[lena].live_mut().replies.remove(&q) else { panic!() };
    let old = freo::collab::compare::store(old);
    let diff = freo::collab::compare::diff(&old, &s[lena].live().rep.view, &scope);
    assert_eq!(diff.len(), 1, "{:?}", diff.iter().map(|d| d.label.clone()).collect::<Vec<_>>());
    let blobs = s[lena].live().client.blobs.clone();
    let v = freo::collab::compare::visual(&old, &s[lena].live().rep.view, &s[emil].uid("FLUEGELHALTER"), &blobs).unwrap();
    assert!((v[0].volume - 40.0 * 60.0 * 12.0).abs() < 1e-3 && (v[1].volume - 40.0 * 60.0 * 16.0).abs() < 1e-3, "{} {}", v[0].volume, v[1].volume);
    // and approves; the engineer cannot approve his own work
    let mut r = s[lena].live().lists.reviews[0].clone();
    assert!(r.no > 0 && r.rev > 0);
    let mut own = r.clone();
    own.votes.push(Vote { by: id[emil].clone(), verdict: ReviewState::Approved, text: String::new(), time: now_ms() });
    s[emil].put("review", &own.id, &own);
    wait(&mut s, "die Ablehnung", |s| s[emil].live().rep.pending.is_empty());
    assert_eq!(s[0].live().rep.base.get(&format!("m/review/{}", r.id)).unwrap().val["state"], "Open");
    r.votes.push(Vote { by: id[lena].clone(), verdict: ReviewState::Approved, text: "passt".into(), time: now_ms() });
    s[lena].put("review", &r.id, &r);
    same(&mut s);
    let r = s[emil].live().lists.reviews[0].clone();
    assert!(r.state == ReviewState::Approved && s[emil].live().review_ok(&r));
    // ---- another engineer loses the connection and goes on working ----
    s[erik].live().client.cut();
    wait(&mut s, "die Unterbrechung", |s| matches!(s[erik].live().state, State::Lost { .. }));
    s[erik].height("TRIEBWERK", 140.0);
    s[0].app.collab_touched("");
    assert_eq!(s[erik].get_height("TRIEBWERK"), 140.0, "die eigene Arbeit bleibt sichtbar");
    wait(&mut s, "die Rückkehr", |s| s[erik].on());
    same(&mut s);
    assert_eq!(s[lena].get_height("TRIEBWERK"), 140.0);
    // ---- named checkpoint, end; nothing acknowledged is lost ----
    let v = Version { id: new_uid(), name: "Entwurf 1".into(), text: String::new(), seq: 0, rev: 0, by: id[0].clone(), time: 0, tags: vec!["Prüfstand".into()], auto: false, released: false };
    s[0].put("ver", &v.id, &v);
    same(&mut s);
    let (seq, sum) = (s[0].live().rep.seq, s[0].live().rep.base.sum());
    let dir = s[0].live().server.as_ref().unwrap().dir(&s[0].live().sid).unwrap();
    s[0].app.collab_leave(true);
    assert!(!s[0].app.collab.on());
    wait(&mut s, "das Ende bei allen", |s| s.iter().all(|x| !x.app.collab.on()));
    // everybody keeps the aircraft as an own copy
    for x in &s {
        assert_eq!(x.get_height("FLUEGELHALTER"), 16.0, "{}", x.name);
    }
    s[0].app.collab.stopping.drain(..).for_each(|h| h.join().unwrap());
    let l = saved(dir.parent().unwrap());
    let k = l.iter().find(|x| x.dir == dir).unwrap();
    assert!(k.ended && k.seq == seq, "{k:?}, erwartet {seq}");
    let (_, st, at, _) = freo::collab::journal::Journal::peek(&dir).unwrap();
    assert_eq!((at, st.sum()), (seq, sum));
    assert_eq!(all::<Version>(&st, "ver").iter().filter(|v| v.name == "Entwurf 1" && v.rev > 0).count(), 1);
}

#[test]
fn two_editors_of_one_part_and_undo() {
    let _g = alone();
    let mut s = team(&[("Anna", "lead"), ("Ben", "lead")]);
    // both have the same part open; one adds a feature, the other changes the first
    s[1].open("RUMPF");
    s[2].open("RUMPF");
    s[1].app.commit("Höhe geändert.", |m| {
        if let FeatureKind::Extrude(e) = &mut m.features.iter_mut().find(|f| f.id == 10).unwrap().kind {
            e.depth = Dim::v(200.0);
        }
    });
    let new = |app: &mut App, h: f64| {
        let id = app.data.next_id;
        let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
        e.plane = Some(PlaneRef::Datum(TOP_ID));
        e.sketch = Sketch::rect(20.0, 20.0, 0.0, 0.0);
        e.depth = Dim::v(h);
        app.commit("Profil erzeugt.", |m| {
            m.features.push(Feature { id, name: format!("Profil {h}"), suppressed: false, hidden: false, kind: FeatureKind::Extrude(e) });
            m.next_id = id + 1;
        });
        id
    };
    // at the same moment, before the host has reserved numbers: both get one of their own
    new(&mut s[1].app, 300.0);
    new(&mut s[2].app, 400.0);
    let has = |s: &Seat, h: u32| s.part("RUMPF").features.iter().filter(|f| f.name == format!("Profil {h}")).map(|f| f.id).next();
    wait(&mut s, "beide Profile bei allen", |s| s.iter().all(|x| has(x, 300).is_some() && has(x, 400).is_some()));
    same(&mut s);
    assert_ne!(has(&s[0], 300), has(&s[0], 400));
    assert_eq!(s[2].get_height("RUMPF"), 200.0);
    // Anna's undo takes back her feature, not Ben's later one
    s[1].app.collab_undo(false);
    wait(&mut s, "das Rückgängigmachen", |s| s.iter().all(|x| has(x, 300).is_none()));
    same(&mut s);
    assert!(has(&s[2], 400).is_some());
    s[1].app.collab_undo(true);
    wait(&mut s, "das Wiederholen", |s| s.iter().all(|x| has(x, 300).is_some()));
    same(&mut s);
    // while Anna has the definition open, Ben is kept out of it
    s[1].app.edit_feature(10);
    assert!(s[1].app.editor.is_some());
    wait(&mut s, "die Sperre", |s| !s[2].live().locks.is_empty());
    assert!(!s[2].app.collab_may_edit(10, false));
    s[1].app.cancel_feature();
    wait(&mut s, "die Freigabe", |s| s[2].live().locks.is_empty());
    assert!(s[2].app.collab_may_edit(10, false));
}

#[test]
fn work_without_a_connection_becomes_a_draft() {
    let _g = alone();
    let mut s = team(&[("Anna", "lead")]);
    let u = s[1].uid("FAHRWERK");
    // as if the interruption lasted longer than the short one that is bridged silently
    s[1].live().client.cut();
    wait(&mut s, "die Unterbrechung", |s| matches!(s[1].live().state, State::Lost { .. }));
    let long = freo::app::collab::live::GRACE + Duration::from_secs(1);
    s[1].live_mut().lost = Instant::now().checked_sub(long);
    s[1].height("FAHRWERK", 150.0);
    s[0].height("FAHRWERK", 140.0);
    wait(&mut s, "die Rückkehr", |s| s[1].on());
    same(&mut s[..]);
    // the shared state was not overwritten; the own work waits for a decision
    assert_eq!(s[0].get_height("FAHRWERK"), 140.0);
    assert_eq!(s[1].get_height("FAHRWERK"), 140.0);
    assert_eq!(s[1].live().drafts.len(), 1);
    let d = s[1].live().drafts[0].clone();
    assert_eq!(s[1].live().rep.overlaps(&d).len(), 1);
    let choose = HashMap::from([(format!("d/{u}/f/10"), Choice::Mine)]);
    s[1].app.collab_resolve(d.id(), &choose, false, false);
    same(&mut s);
    assert_eq!(s[0].get_height("FAHRWERK"), 150.0);
    assert!(s[1].live().drafts.is_empty());
}

#[test]
fn a_branch_is_tried_and_merged() {
    let _g = alone();
    let mut s = team(&[("Anna", "lead")]);
    s[1].app.collab_branch_new("Dicker Rumpf", "");
    same_main(&mut s);
    assert!(s[1].app.collab.branch.is_some());
    let r = s[1].app.asm.as_ref().unwrap().data.uid.clone();
    let u = s[1].uid("RUMPF");
    s[1].app.collab_open_doc(&u);
    s[1].app.commit("Höhe geändert.", |m| {
        if let FeatureKind::Extrude(e) = &mut m.features.iter_mut().find(|f| f.id == 10).unwrap().kind {
            e.depth = Dim::v(222.0);
        }
    });
    s[1].app.collab_open_doc(&r);
    // the main line goes on and does not see any of it
    s[0].height("FAHRWERK", 111.0);
    same_main(&mut s);
    assert_eq!(s[0].get_height("RUMPF"), 180.0);
    wait(&mut s, "der Ausgangsstand", |s| s[1].app.collab.branch.as_ref().unwrap().base.is_some());
    s[1].app.collab_branch_merge();
    assert!(s[1].app.collab.branch.is_none(), "{:?}", s[1].live().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    same(&mut s);
    assert_eq!((s[0].get_height("RUMPF"), s[0].get_height("FAHRWERK")), (222.0, 111.0));
}

fn same_main(s: &mut [Seat]) {
    wait(s, "der gemeinsame Stand", |s| {
        let top = s.iter().map(|x| x.live().rep.seq).max().unwrap();
        s.iter().all(|x| x.live().online() && x.live().rep.seq == top && x.live().rep.pending.is_empty())
    });
}

/// The program ends in the middle of work; the next start brings the unanswered change back.
#[test]
fn a_client_that_crashes_keeps_its_work() {
    let _g = alone();
    let mut s = team(&[("Anna", "lead")]);
    s[1].live().client.cut();
    wait(&mut s, "die Unterbrechung", |s| matches!(s[1].live().state, State::Lost { .. }));
    s[1].height("TRIEBWERK", 133.0);
    assert_eq!(s[1].live().pending(), 1);
    // gone without a word: nothing of it runs any more code
    let dead = s.pop().unwrap();
    let me = dead.live().me.clone();
    std::mem::forget(dead);
    let card = freo::app::collab::live::cards().into_iter().find(|c| c.me == me).expect("die Sitzung ist nicht gemerkt");
    let mut x = Seat::new("Anna");
    x.app.collab_rejoin(&card);
    s.push(x);
    wait(&mut s, "die Rückkehr", |s| s[1].on());
    assert_eq!(s[1].live().me, me);
    assert_eq!(s[1].live().drafts.len(), 1, "die unbestätigte Änderung fehlt");
    let d = s[1].live().drafts[0].id().to_string();
    s[1].app.collab_resolve(&d, &HashMap::new(), false, false);
    same(&mut s);
    assert_eq!(s[0].get_height("TRIEBWERK"), 133.0);
    assert_eq!(s[1].app.collab.page, Page::People);
}

/// Another program becomes the host while everybody goes on working.
#[test]
fn the_session_moves_to_another_program() {
    let _g = alone();
    let mut s = team(&[("Anna", "lead"), ("Ben", "lead")]);
    let (halil, anna) = (s[0].live().me.clone(), s[1].live().me.clone());
    // the new host is another computer: it has a folder of its own
    let old = std::env::var_os("SOLIDWORK_COLLAB_DIR").unwrap();
    let other = tempfile::tempdir().unwrap();
    std::env::set_var("SOLIDWORK_COLLAB_DIR", other.path());
    s[0].live_mut().ask(|req| Up::Admin { req, cmd: Admin::HandOver { user: anna.clone() } });
    wait(&mut s, "die Übergabe", |s| s[1].live().server.is_some() && s[0].live().server.is_none() && s.iter().all(Seat::on) && s.iter().all(|x| x.live().session().is_some_and(|s| s.host == anna)));
    std::env::set_var("SOLIDWORK_COLLAB_DIR", old);
    same(&mut s);
    s[2].height("TRIEBWERK", 131.0);
    s[0].height("RUMPF", 191.0);
    same(&mut s);
    assert_eq!((s[1].get_height("TRIEBWERK"), s[1].get_height("RUMPF")), (131.0, 191.0));
    assert_eq!(s[1].live().person(&halil).unwrap().role, "admin");
    // the first host leaves; the session does not notice
    s[0].app.collab_leave(false);
    let first = s.remove(0);
    drop(first);
    s[1].height("TRIEBWERK", 132.0);
    same(&mut s);
    assert_eq!(s[0].get_height("TRIEBWERK"), 132.0);
}
