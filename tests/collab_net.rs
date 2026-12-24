//! Collaboration over real connections on this computer: several participants, a bad line, wrong
//! credentials, hostile input, crashes, handing over. A relay in between delays, loses, doubles
//! and reorders packets.

use freo::app::demo::sample_assembly;
use freo::collab::auth::{Code, Table};
use freo::collab::client::{Client, Ev, Login, State, Target};
use freo::collab::entity::*;
use freo::collab::journal::Blobs;
use freo::collab::meta::*;
use freo::collab::project::{self, *};
use freo::collab::proto::*;
use freo::collab::replica::*;
use freo::collab::roles::{self, all, one};
use freo::collab::server::{archive_state, saved, Archive, Options, Server, Setup};
use freo::model::features::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn options() -> Options {
    Options { port: 0, bind: "127.0.0.1".parse().unwrap(), public: false, announce: false }
}

fn session(approval: bool) -> Session {
    Session { name: "Flugzeug".into(), host: "chef".into(), paused: false, chat: true, voice: true, strict: true, default_role: "lead".into(), approval, max_people: 12, checkpoint_min: 0 }
}

fn chef() -> Person {
    Person { id: "chef".into(), name: "Chef".into(), color: COLORS[0], role: roles::HOST.into(), state: PersonState::Member, team: String::new(), joined: 1, seen: 1 }
}

fn project() -> Project {
    // placements as the solver leaves them
    let mut a = sample_assembly();
    let r = freo::model::assembly::regen(&a, &mut Default::default(), &Default::default());
    for c in &mut a.components {
        c.placement = r.placements[&c.id];
        c.constraints.iter_mut().zip(&r.signs[&c.id]).for_each(|(k, s)| k.sign = *s);
    }
    Project::new(Root::Asm(a), vec![])
}

struct Host {
    s: Server,
    sid: Uid,
    token: String,
    print: Vec<u8>,
    dir: tempfile::TempDir,
    table: Table,
}

impl Host {
    fn new(ses: Session, password: Option<&str>) -> Host {
        Host::with(&project(), ses, password)
    }
    fn with(p: &Project, ses: Session, password: Option<&str>) -> Host {
        let dir = tempfile::tempdir().unwrap();
        let table = Table::new().unwrap();
        let mut s = Server::start(options(), &table).unwrap();
        let print = table.print().to_vec();
        let (sid, token) = s.open(p, Setup { session: ses, host: chef(), password: password.map(String::from), keep: Some(dir.path().into()) }, table.clone()).unwrap();
        Host { s, sid, token, print, dir, table }
    }
    fn target(&self, name: &str, login: Login) -> Target {
        Target { addrs: vec![self.s.addr], print: Some(self.print.clone()), session: Some(self.sid.clone()), login, name: name.into(), color: None, team: String::new() }
    }
    fn chef(&self) -> Node {
        Node::new(self.target("Chef", Login::Return { user: "chef".into(), token: self.token.clone() }))
    }
    fn join(&self, name: &str) -> Node {
        Node::new(self.target(name, Login::Open))
    }
    fn invite(&self, role: &str, uses: u32) -> Login {
        let r = role.to_string();
        let r = self.s.with(&self.sid, move |c| c.command(Admin::Invite { role: r, minutes: 5, uses, direct: true })).unwrap().unwrap();
        let Reply::Invite { long, .. } = r else { panic!("{r:?}") };
        let c = Code::parse(&long).unwrap();
        Login::Invite { id: c.id, secret: c.secret }
    }
    fn state(&self) -> (u64, Sum) {
        self.s.with(&self.sid, |c| (c.auth.seq, c.auth.store.sum())).unwrap()
    }
    fn folder(&self) -> PathBuf {
        self.s.dir(&self.sid).unwrap()
    }
}

/// A participant as the program would be one, without a window.
struct Node {
    c: Client,
    r: Replica,
    t: Target,
    state: State,
    me: Uid,
    token: Option<String>,
    refused: Vec<Draft>,
    replies: HashMap<u64, Reply>,
    signals: Vec<(Uid, Signal)>,
    peers: Vec<Peer>,
    locks: usize,
    seen: HashMap<u16, Presence>,
    leases: Vec<Vec<u64>>,
    fetched: Vec<(String, Result<(), String>)>,
    archive: Option<String>,
    moved: bool,
    req: u64,
}

impl Node {
    fn new(t: Target) -> Node {
        let c = Client::start(t.clone(), Arc::new(Blobs::temporary().unwrap()), || {}).unwrap();
        Node { c, r: Replica::new("", None), t, state: State::Connecting, me: String::new(), token: None, refused: vec![], replies: HashMap::new(), signals: vec![], peers: vec![], locks: 0, seen: HashMap::new(), leases: vec![], fetched: vec![], archive: None, moved: false, req: 0 }
    }
    fn on(&self) -> bool {
        self.state == State::Online && self.r.synced
    }
    /// Handles what arrives within `t`.
    fn run(&mut self, t: Duration) {
        let end = Instant::now() + t;
        while let Some(e) = self.c.wait(end.saturating_duration_since(Instant::now())) {
            self.take(e);
        }
    }
    fn take(&mut self, e: Ev) {
        match e {
            Ev::State(s) => {
                if s == State::Online {
                    self.r.synced = false;
                    self.c.send(Up::Sync { have: self.r.have() });
                }
                self.state = s;
            }
            Ev::Joined { user, token, .. } => {
                self.r.me = user.clone();
                self.me = user;
                self.token = token.or(self.token.take());
            }
            Ev::Blob(h, r) => self.fetched.push((h, r)),
            Ev::Failed(id, e) => panic!("{id}: {e}"),
            Ev::Choose(_) => {}
            Ev::Down(m) => {
                let fx = self.r.apply(&m);
                assert!(!fx.resync, "{}: Stand passt nicht nach {m:?}", self.t.name);
                self.refused.extend(fx.refused);
                match *m {
                    Down::Synced { .. } if self.r.synced => self.r.unanswered().into_iter().for_each(|t| self.c.send(Up::Txn(t))),
                    Down::Reply { req, r } => drop(self.replies.insert(req, r)),
                    Down::Signal { from, sig } => self.signals.push((from, sig)),
                    Down::Peers(p) => self.peers = p,
                    Down::Locks(l) => self.locks = l.len(),
                    Down::Presence(l) => self.seen.extend(l),
                    Down::Lease { ids, .. } => self.leases.push(ids),
                    Down::TakeOver { archive } => self.archive = Some(archive),
                    Down::Moved { .. } => self.moved = true,
                    _ => {}
                }
            }
        }
    }
    fn until(&mut self, what: &str, f: impl Fn(&Node) -> bool) {
        let t = Instant::now();
        while !f(self) {
            assert!(t.elapsed() < Duration::from_secs(60), "{}: {what} blieb aus ({:?}, Eintrag {}, offen {})", self.t.name, self.state, self.r.seq, self.r.pending.len());
            self.run(Duration::from_millis(15));
        }
    }
    fn up(mut self) -> Node {
        self.until("die Verbindung", Node::on);
        self
    }
    fn edit(&mut self, label: &str, l: Vec<Edit>) {
        if let Some(t) = self.r.edit(label, l, &HashMap::new(), &self.c.blobs, false).unwrap() {
            if self.on() {
                self.c.send(Up::Txn(t));
            }
        }
    }
    fn meta(&mut self, key: &str, v: Value) {
        self.edit("Eintrag", vec![Edit { key: key.into(), val: Some(v), after: None, soft: false }]);
    }
    fn uid(&self, name: &str) -> Uid {
        docs(&self.r.view).into_iter().find(|(_, h)| h["name"] == name).unwrap_or_else(|| panic!("{name} fehlt")).0
    }
    fn part(&self, doc: &str) -> ModelData {
        part_from(&self.r.view, doc, &|v| self.c.blobs.resolve(v)).unwrap()
    }
    fn change(&mut self, doc: &str, label: &str, f: impl FnOnce(&mut ModelData)) {
        let old = self.part(doc);
        let mut new = old.clone();
        f(&mut new);
        let mut l = diff_part(&old, &new);
        // `diff_part` names the main document; a part of an assembly has a plain header
        let root = project::root_doc(&self.r.view).unwrap();
        for e in l.iter_mut().filter(|e| e.key.starts_with("D/") && e.key != format!("D/{root}")) {
            e.val.as_mut().unwrap().as_object_mut().unwrap().remove("root");
        }
        self.edit(label, l);
    }
    fn ask(&mut self, f: impl FnOnce(u64) -> Up) -> Reply {
        self.req += 1;
        let q = self.req;
        self.c.send(f(q));
        self.until("die Antwort", |n| n.replies.contains_key(&q));
        self.replies.remove(&q).unwrap()
    }
    fn admin(&mut self, cmd: Admin) -> Reply {
        self.ask(|req| Up::Admin { req, cmd })
    }
}

fn depth(m: &mut ModelData, id: u64, v: f64) {
    if let FeatureKind::Extrude(e) = &mut m.features.iter_mut().find(|f| f.id == id).unwrap().kind {
        e.depth = Dim::v(v);
    }
}

/// Lets everybody work until all have what the host has.
fn converge(h: &Host, nodes: &mut [Node]) {
    let t = Instant::now();
    loop {
        for n in nodes.iter_mut() {
            n.run(Duration::from_millis(5));
        }
        let (seq, sum) = h.state();
        let busy = h.s.with(&h.sid, |c| c.auth.busy()).unwrap();
        if !busy && nodes.iter().all(|n| n.on() && n.r.pending.is_empty() && n.r.seq == seq) {
            for n in nodes.iter() {
                assert_eq!(n.r.base.sum(), sum, "{}", n.t.name);
                assert_eq!(n.r.view.sum(), sum, "{}", n.t.name);
                assert!(n.r.view.verify());
            }
            return;
        }
        assert!(t.elapsed() < Duration::from_secs(120), "kein gemeinsamer Stand: Host {seq}, {:?}", nodes.iter().map(|n| (n.t.name.clone(), n.state.clone(), n.r.seq, n.r.pending.len())).collect::<Vec<_>>());
    }
}

/// UDP in between, with the faults of a bad line.
struct Relay {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    /// nothing gets through at all
    dead: Arc<AtomicBool>,
}

impl Relay {
    fn new(to: SocketAddr, delay_ms: u64, loss: u64, twice: u64) -> Relay {
        let front = UdpSocket::bind("127.0.0.1:0").unwrap();
        front.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let addr = front.local_addr().unwrap();
        let (stop, dropped, dead): (Arc<AtomicBool>, Arc<AtomicU64>, Arc<AtomicBool>) = Default::default();
        let (s, d, x) = (stop.clone(), dropped.clone(), dead.clone());
        std::thread::spawn(move || {
            let mut backs: HashMap<SocketAddr, UdpSocket> = HashMap::new();
            let mut wait: Vec<(Instant, bool, SocketAddr, Vec<u8>)> = vec![];
            let mut r = 88172645463325252u64;
            let mut dice = || {
                r ^= r << 13;
                r ^= r >> 7;
                r ^= r << 17;
                r
            };
            let mut b = [0u8; 65536];
            while !s.load(Relaxed) {
                let mut got = vec![];
                while let Ok((n, from)) = front.recv_from(&mut b) {
                    got.push((true, from, b[..n].to_vec()));
                    if got.len() > 200 {
                        break;
                    }
                }
                for (from, k) in &backs {
                    while let Ok(n) = k.recv(&mut b) {
                        got.push((false, *from, b[..n].to_vec()));
                    }
                }
                for (fwd, from, p) in got {
                    if x.load(Relaxed) || dice() % 100 < loss {
                        d.fetch_add(1, Relaxed);
                        continue;
                    }
                    // an uneven delay also changes the order
                    let at = || Instant::now() + Duration::from_millis(delay_ms);
                    if dice() % 100 < twice {
                        wait.push((at() + Duration::from_millis(dice() % 20), fwd, from, p.clone()));
                    }
                    wait.push((at() + Duration::from_millis(dice() % (delay_ms / 2 + 1)), fwd, from, p));
                }
                let now = Instant::now();
                wait.retain(|(at, fwd, from, p)| {
                    if *at > now {
                        return true;
                    }
                    if *fwd {
                        let k = backs.entry(*from).or_insert_with(|| {
                            let k = UdpSocket::bind("127.0.0.1:0").unwrap();
                            k.connect(to).unwrap();
                            k.set_nonblocking(true).unwrap();
                            k
                        });
                        let _ = k.send(p);
                    } else {
                        let _ = front.send_to(p, *from);
                    }
                    false
                });
            }
        });
        Relay { addr, stop, dropped, dead }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

#[test]
fn five_people_at_once_end_with_the_same_project() {
    let h = Host::new(session(false), None);
    let mut n: Vec<Node> = vec![h.chef()];
    for i in 1..=5 {
        n.push(h.join(&format!("Person {i}")));
    }
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let names = ["BASE_PLATE", "PILLOW_BLOCK", "SHAFT", "BOLT_M10"];
    for round in 0..6 {
        for (i, p) in n.iter_mut().enumerate() {
            let doc = p.uid(names[i % 4]);
            p.change(&doc, "Tiefe", |m| depth(m, 10, 10.0 + (round * 6 + i) as f64));
            p.meta(&format!("m/msg/{round}-{i}"), json!(Message { id: format!("{round}-{i}"), chan: GLOBAL.into(), by: p.me.clone(), time: now_ms(), text: "weiter".into(), ..Default::default() }));
        }
    }
    converge(&h, &mut n);
    let s = &n[0].r.view;
    assert_eq!(all::<Message>(s, "msg").iter().filter(|m| m.text == "weiter").count(), 36);
    // what several changed at once was decided, not mixed: each value is one somebody entered
    Project::from_store(s, &|v| n[0].c.blobs.resolve(v)).unwrap();
}

#[test]
fn a_bad_line_delays_but_loses_nothing() {
    let h = Host::new(session(false), None);
    let relay = Relay::new(h.s.addr, 40, 4, 5);
    let mut n = vec![h.chef()];
    for i in 1..=3 {
        let mut t = h.target(&format!("Fern {i}"), Login::Open);
        t.addrs = vec![relay.addr];
        n.push(Node::new(t));
    }
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    for round in 0..15 {
        for (i, p) in n.iter_mut().enumerate() {
            p.meta(&format!("m/msg/{round}-{i}"), json!(Message { id: format!("{round}-{i}"), chan: GLOBAL.into(), by: p.me.clone(), time: now_ms(), text: "x".repeat(200), ..Default::default() }));
            p.run(Duration::from_millis(3));
        }
    }
    converge(&h, &mut n);
    assert_eq!(all::<Message>(&n[3].r.view, "msg").iter().filter(|m| !m.system).count(), 60);
    assert!(relay.dropped.load(Relaxed) > 0, "die Leitung war nicht schlecht genug");
}

#[test]
fn an_interruption_in_the_middle_of_work() {
    let h = Host::new(session(false), None);
    let relay = Relay::new(h.s.addr, 1, 0, 0);
    let mut t = h.target("Unterwegs", Login::Open);
    t.addrs = vec![relay.addr];
    let mut n = vec![h.chef(), Node::new(t)];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let doc = n[1].uid("SHAFT");
    // sent, but the answer never comes: the line is cut right after
    n[1].change(&doc, "Tiefe", |m| depth(m, 10, 123.0));
    n[1].c.cut();
    n[1].until("die Unterbrechung", |n| matches!(n.state, State::Lost { .. }));
    // work goes on without a connection
    n[1].change(&doc, "Parameter", |m| m.parameters.push(Parameter { name: "LANG".into(), expr: "5".into(), note: String::new(), kind: Default::default(), unit: String::new() }));
    assert!(!n[1].r.pending.is_empty());
    n[0].change(&doc, "Farbe", |m| m.appearance.color = [0.1, 0.2, 0.3]);
    n[1].until("die Rückkehr", Node::on);
    converge(&h, &mut n);
    let m = n[0].part(&doc);
    assert_eq!(m.parameters.iter().filter(|p| p.name == "LANG").count(), 1);
    assert_eq!(m.appearance.color, [0.1, 0.2, 0.3]);
    // sent twice, done once
    let labels = h.s.with(&h.sid, |c| c.auth.journal.heads.iter().map(|h| h.label.clone()).collect::<Vec<_>>()).unwrap();
    assert_eq!(labels.iter().filter(|l| *l == "Tiefe").count(), 1, "{labels:?}");
    // a dead line is noticed by itself
    relay.dead.store(true, Relaxed);
    n[1].until("das Bemerken der toten Leitung", |n| matches!(n.state, State::Lost { .. }));
    relay.dead.store(false, Relaxed);
    n[1].until("die zweite Rückkehr", Node::on);
    converge(&h, &mut n);
}

#[test]
fn only_who_may_gets_in() {
    let mut h = Host::new(session(false), Some("richtig geheim"));
    let refused = |mut n: Node| -> String {
        n.until("die Ablehnung", |n| matches!(n.state, State::Refused(_)));
        let State::Refused(t) = n.state.clone() else { unreachable!() };
        t
    };
    assert!(refused(h.join("Ohne")).contains("Passwort"));
    assert!(!refused(Node::new(h.target("Falsch", Login::Password("falsch geheim".into())))).is_empty());
    let mut ok = Node::new(h.target("Richtig", Login::Password("richtig geheim".into()))).up();
    // the way back needs no password, but the right token
    let token = ok.token.clone().unwrap();
    let me = ok.me.clone();
    drop(ok);
    assert!(!refused(Node::new(h.target("", Login::Return { user: me.clone(), token: "erfunden".into() }))).is_empty());
    ok = Node::new(h.target("", Login::Return { user: me.clone(), token })).up();
    assert_eq!(ok.me, me);
    // an invitation for one person works once
    let i = h.invite("reviewer", 1);
    let mut p = Node::new(h.target("Prüferin", i.clone())).up();
    assert_eq!(one::<Person>(&p.r.view, "user", &p.me).unwrap().role, "reviewer");
    assert!(!refused(Node::new(h.target("Zweiter", i))).is_empty());
    // somebody in between has another certificate
    let mut t = h.target("Vorsichtig", Login::Password("richtig geheim".into()));
    t.print = Some(vec![7; 32]);
    assert!(refused(Node::new(t)).contains("nicht der erwartete Host"));
    // the same name twice
    assert!(refused(Node::new(h.target("richtig", Login::Password("richtig geheim".into())))).contains("schon dabei"));
    // removed is removed
    let mut c = h.chef().up();
    assert!(matches!(c.admin(Admin::Kick { user: p.me.clone(), ban: true }), Reply::Ok(_)));
    p.until("das Ende", |n| matches!(n.state, State::Ended(_) | State::Refused(_)));
    assert!(!refused(Node::new(h.target("", Login::Return { user: p.me.clone(), token: p.token.clone().unwrap() }))).is_empty());
    // guessing is slowed down
    let t = Instant::now();
    let mut wait = false;
    for k in 0..12 {
        if refused(Node::new(h.target("Rater", Login::Password(format!("versuch {k}"))))).contains("Sekunden warten") {
            wait = true;
            break;
        }
    }
    assert!(wait, "nach 12 Fehlversuchen in {:?} keine Sperre", t.elapsed());
    // no secret ends up in readable files
    let dir = h.folder();
    h.s.stop(&h.sid);
    for f in ["server.log", "audit.log", "auth.bin", "journal.log"] {
        let b = std::fs::read(dir.join(f)).unwrap();
        assert!(!b.windows(14).any(|w| w == b"richtig geheim"), "{f}");
    }
}

#[test]
fn waiting_room_and_limit() {
    let mut s = session(true);
    s.max_people = 3;
    let h = Host::new(s, None);
    let mut c = h.chef().up();
    let mut w = h.join("Wartet");
    w.until("das Warten", |n| n.state == State::Waiting);
    w.run(Duration::from_millis(300));
    assert!(w.r.base.is_empty(), "wer wartet, sieht schon etwas");
    c.until("die Anfrage", |n| all::<Person>(&n.r.view, "user").iter().any(|p| p.state == PersonState::Waiting));
    let p = all::<Person>(&c.r.view, "user").into_iter().find(|p| p.state == PersonState::Waiting).unwrap();
    c.meta(&format!("m/user/{}", p.id), json!(Person { state: PersonState::Member, ..p }));
    w.until("den Einlass", Node::on);
    let _third = Node::new(h.target("Dritte", h.invite("engineer", 1))).up();
    let mut full = Node::new(h.target("Zuviel", h.invite("engineer", 1)));
    full.until("die Ablehnung", |n| matches!(n.state, State::Refused(_)));
    assert!(matches!(&full.state, State::Refused(t) if t.contains("voll")));
}

#[test]
fn forged_messages_change_nothing() {
    let h = Host::new(session(false), None);
    let mut c = h.chef().up();
    let mut g = Node::new(h.target("Gast", h.invite(roles::GUEST, 1))).up();
    let (_, before) = h.state();
    let send = |g: &mut Node, ops: Vec<Op>| {
        let n = g.refused.len();
        let t = Txn { id: new_uid(), seen: g.r.seq, label: "gefälscht".into(), ops, force: true, merge: None };
        let from = vec![None; t.ops.len()];
        g.r.queue(t.clone(), from, false);
        g.c.send(Up::Txn(t));
        g.until("die Ablehnung", |g| g.refused.len() > n);
    };
    let put = |key: String, val: Value| Op::Put { key, val: Arc::new(val), base: Base::New, after: None, soft: false };
    let doc = c.uid("SHAFT");
    // geometry, somebody's role, a message in another name, a made-up kind, a name out of bounds
    send(&mut g, vec![Op::Del { key: format!("D/{doc}"), base: Base::Ver(0) }]);
    let me = g.me.clone();
    send(&mut g, vec![put(format!("m/user/{me}"), json!({"id": me, "name": "Gast", "color": [0, 0, 0], "role": "admin", "state": "Member", "joined": 0, "seen": 0}))]);
    send(&mut g, vec![put("m/msg/1".into(), json!(Message { id: "1".into(), chan: GLOBAL.into(), by: "chef".into(), text: "Ich kündige".into(), ..Default::default() }))]);
    send(&mut g, vec![put("m/quatsch/1".into(), json!(1))]);
    send(&mut g, vec![put("../../etc/passwd".into(), json!(1))]);
    for cmd in [Admin::End, Admin::Backup, Admin::Stats, Admin::Audit, Admin::Password(None), Admin::HandOver { user: me.clone() }, Admin::Kick { user: "chef".into(), ban: true }, Admin::Invite { role: "admin".into(), minutes: 5, uses: 5, direct: true }] {
        let t = format!("{cmd:?}");
        assert!(matches!(g.admin(cmd), Reply::Error(_)), "{t}");
    }
    c.run(Duration::from_millis(300));
    assert_eq!(h.state().1, before);
    // a person who manages is not above the host either
    let mut a = Node::new(h.target("Verwalter", h.invite("admin", 1))).up();
    assert!(matches!(a.admin(Admin::Kick { user: "chef".into(), ban: true }), Reply::Error(_)));
}

/// Random and half-right bytes on real connections; the host has to stay up and correct.
#[test]
fn hostile_input_does_not_stop_the_host() {
    let h = Host::new(session(false), Some("geheimnis"));
    let addr = h.s.addr;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async move {
        #[derive(Debug)]
        struct Any(Arc<rustls::crypto::CryptoProvider>);
        impl rustls::client::danger::ServerCertVerifier for Any {
            fn verify_server_cert(&self, _: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
                Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
            }
            fn verify_tls13_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
                Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
            }
            fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
                self.0.signature_verification_algorithms.supported_schemes()
            }
        }
        let p = provider();
        let mut c = rustls::ClientConfig::builder_with_provider(p.clone()).with_protocol_versions(&[&rustls::version::TLS13]).unwrap().dangerous().with_custom_certificate_verifier(Arc::new(Any(p))).with_no_client_auth();
        c.alpn_protocols = vec![ALPN.to_vec()];
        let c = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(c).unwrap()));
        let ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut x = 424242u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let hello = frame(&Hello::Client { proto: (1, 1), app: "x".into(), kernel: KERNEL, docs: DOCS, caps: vec![], session: None }).unwrap();
        for i in 0..120 {
            let Ok(Ok(c)) = tokio::time::timeout(Duration::from_secs(5), ep.connect_with(c.clone(), addr, "solidwork.local").unwrap()).await else { continue };
            let Ok((mut w, mut r)) = c.open_bi().await else { continue };
            let mut b = match i % 6 {
                // a length far beyond what is allowed
                0 => vec![0x7f, 0xff, 0xff, 0xff],
                1 => (0..next() % 400).map(|_| next() as u8).collect(),
                // the right beginning, then nonsense
                2 | 3 => {
                    let mut b = hello.clone();
                    b.extend((0..next() % 300).map(|_| next() as u8));
                    b
                }
                // out of order: work without having logged in
                4 => {
                    let mut b = hello.clone();
                    b.extend(frame(&Up::Undo { id: "a".into(), redo: false, target: None }).unwrap());
                    b
                }
                // a proof for a login that was never asked for
                _ => frame(&Hello::Proof([1; 32])).unwrap(),
            };
            if i % 7 == 0 && !b.is_empty() {
                let k = (next() as usize) % b.len();
                b[k] ^= 0x55;
            }
            let _ = w.write_all(&b).await;
            let _ = c.send_datagram(b[..b.len().min(900)].to_vec().into());
            let _ = w.finish();
            let _ = tokio::time::timeout(Duration::from_millis(20), r.read_to_end(1 << 20)).await;
            c.close(0u32.into(), b"");
        }
    });
    // too many connections from one address are turned away for a moment, not for good
    let mut ok = Node::new(h.target("Ehrlich", Login::Password("geheimnis".into())));
    ok.until("die Verbindung", Node::on);
    assert!(h.s.running(&h.sid));
    assert!(h.s.with(&h.sid, |c| c.auth.store.verify()).unwrap());
}

#[test]
fn the_host_crashes_and_comes_back() {
    let mut h = Host::new(session(false), None);
    let mut n = vec![h.chef(), h.join("Anna"), h.join("Ben")];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let doc = n[1].uid("SHAFT");
    n[1].change(&doc, "Tiefe", |m| depth(m, 10, 77.0));
    converge(&h, &mut n);
    let (state, dir, addr) = (h.state(), h.folder(), h.s.addr);
    // killed without a goodbye, and the last bytes of the journal are torn
    let table = h.table.clone();
    let old = std::mem::replace(&mut h.s, Server::start(options(), &table).unwrap());
    old.kill();
    let mut j = std::fs::OpenOptions::new().append(true).open(dir.join("journal.log")).unwrap();
    std::io::Write::write_all(&mut j, &[9, 9, 9, 200, 1, 2]).unwrap();
    drop(j);
    n[1].until("die Unterbrechung", |n| matches!(n.state, State::Lost { .. }));
    n[1].change(&doc, "Farbe", |m| m.appearance.color = [0.5, 0.5, 0.5]);
    h.s = Server::start(Options { port: addr.port(), ..options() }, &table).unwrap();
    h.s.resume(&dir, &table, None).unwrap();
    assert_eq!(h.state(), state, "nach dem Absturz fehlt etwas");
    n.iter_mut().for_each(|n| {
        n.c.retry();
        n.until("die Rückkehr", Node::on);
    });
    converge(&h, &mut n);
    assert_eq!(n[2].part(&doc).appearance.color, [0.5, 0.5, 0.5]);
}

#[test]
fn another_computer_becomes_the_host() {
    let h = Host::new(session(false), None);
    let mut n = vec![h.chef(), h.join("Neue")];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    n[0].meta("m/msg/1", json!(Message { id: "1".into(), chan: GLOBAL.into(), by: "chef".into(), text: "vorher".into(), ..Default::default() }));
    converge(&h, &mut n);
    let new = n[1].me.clone();
    assert!(matches!(n[1].admin(Admin::HandOver { user: new.clone() }), Reply::Error(_)), "nur der Host darf übergeben");
    assert!(matches!(n[0].admin(Admin::HandOver { user: new.clone() }), Reply::Ok(_)));
    n[1].until("die Übergabe", |n| n.archive.is_some());
    let a = n[1].archive.clone().unwrap();
    n[1].c.fetch(&a);
    n[1].until("das Archiv", |n| n.fetched.iter().any(|f| f.0 == a));
    // the archive belongs to the new host alone
    let b = n[1].c.blobs.get(&a).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let table = Table::new().unwrap();
    let (folder, _) = Archive::restore(&b, dir.path()).unwrap();
    let mut s = Server::start(options(), &table).unwrap();
    let (sid, _) = s.resume(&folder, &table, Some(&new)).unwrap();
    assert_eq!(sid, h.sid);
    let (seq, sum) = archive_state(&b).unwrap();
    n[1].c.send(Up::TookOver { addrs: vec![s.addr.to_string()], print: table.print().to_vec(), seq, sum });
    for p in &mut n {
        p.until("den Umzug", |n| n.moved);
        p.until("die Verbindung zum neuen Host", Node::on);
    }
    n[0].meta("m/msg/2", json!(Message { id: "2".into(), chan: GLOBAL.into(), by: "chef".into(), text: "nachher".into(), ..Default::default() }));
    n[1].until("die Nachricht", |n| all::<Message>(&n.r.view, "msg").iter().any(|m| m.text == "nachher"));
    let l = &n[1].r.view;
    assert!(all::<Message>(l, "msg").iter().any(|m| m.text == "vorher"));
    assert_eq!(one::<Person>(l, "user", &new).unwrap().role, roles::HOST);
    assert_eq!(one::<Person>(l, "user", "chef").unwrap().role, "admin");
}

/// The new host cannot start: everything goes on where it was.
#[test]
fn a_failed_handover_changes_nothing() {
    let h = Host::new(session(false), None);
    let mut n = vec![h.chef(), h.join("Neue")];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let before = h.state();
    let new = n[1].me.clone();
    for (addrs, print, seq, sum) in [(vec![], vec![], 0, [0; 4]), (vec!["127.0.0.1:9".to_string()], vec![1; 32], before.0, [1, 2, 3, 4])] {
        assert!(matches!(n[0].admin(Admin::HandOver { user: new.clone() }), Reply::Ok(_)));
        n[1].until("die Übergabe", |n| n.archive.is_some());
        n[1].archive = None;
        n[1].c.send(Up::TookOver { addrs, print, seq, sum });
        n[1].run(Duration::from_millis(300));
        assert!(!n[1].moved);
        assert_eq!(h.state(), before);
    }
    let doc = n[0].uid("SHAFT");
    n[0].change(&doc, "Tiefe", |m| depth(m, 10, 99.0));
    converge(&h, &mut n);
    assert_eq!(one::<Person>(&n[1].r.view, "user", "chef").unwrap().role, roles::HOST);
}

#[test]
fn a_backup_is_complete_and_the_end_is_clean() {
    let mut h = Host::new(session(false), None);
    let mut n = vec![h.chef(), h.join("Anna")];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let doc = n[1].uid("SHAFT");
    n[1].change(&doc, "Tiefe", |m| depth(m, 10, 88.0));
    converge(&h, &mut n);
    let state = h.state();
    assert!(matches!(n[0].admin(Admin::Backup), Reply::Ok(_)));
    let folder = h.folder();
    let mut files = vec![];
    fn walk(d: &Path, l: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.path().is_dir() { walk(&e.path(), l) } else { l.push(e.path()) }
        }
    }
    walk(h.dir.path(), &mut files);
    let b = files.iter().filter(|p| p.to_string_lossy().contains("backup")).find_map(|p| std::fs::read(p).ok().filter(|b| archive_state(b).is_ok())).unwrap_or_else(|| panic!("keine Sicherung in {files:?}"));
    assert_eq!(archive_state(&b).unwrap(), state);
    // the end: everybody hears of it, nothing accepted is lost
    let r = h.s.with(&h.sid, |c| c.command(Admin::End)).unwrap();
    assert!(matches!(r, Some(Reply::Ok(_))));
    n[1].until("das Ende", |n| matches!(n.state, State::Ended(_)));
    let sid = h.sid.clone();
    h.s.stop(&sid);
    let l = saved(h.dir.path());
    assert!(l.iter().any(|s| s.dir == folder && s.ended && s.seq == state.0), "{l:?}");
    // elsewhere, from the backup alone
    let other = tempfile::tempdir().unwrap();
    let (d, _) = Archive::restore(&b, other.path()).unwrap();
    let mut s = Server::start(options(), &h.table).unwrap();
    let (id, _) = s.resume(&d, &h.table, None).unwrap();
    assert_eq!(s.with(&id, |c| c.auth.store.sum()).unwrap(), state.1);
}

#[test]
fn speech_reaches_only_its_channel() {
    let h = Host::new(session(false), None);
    let mut n = vec![h.join("Anna"), h.join("Ben"), h.join("Cem")];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let ear = |n: &Node| {
        let (a, b) = std::sync::mpsc::channel();
        *n.c.voice_in.lock().unwrap() = Some(a);
        b
    };
    let ears: Vec<_> = n.iter().map(ear).collect();
    // only Anna and Ben are in the channel
    for p in &n[..2] {
        p.c.send(Up::Voice { chan: Some(GLOBAL.into()), muted: false, deaf: false });
    }
    let id = n[0].me.clone();
    n[1].until("Anna im Kanal", |n| n.peers.iter().any(|p| p.user == id && p.voice.is_some()));
    let me = n[1].me.clone();
    n[0].until("Ben im Kanal", |n| n.peers.iter().any(|p| p.user == me && p.voice.is_some()));
    let talk = |n: &Node, from: u32| {
        for i in 0..20 {
            n.c.speak(Speech { who: 999, n: from + i, end: false, data: &[1, 2, 3] }.pack());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    talk(&n[0], 0);
    std::thread::sleep(Duration::from_millis(200));
    let got: Vec<Vec<u8>> = ears[1].try_iter().collect();
    assert!(got.len() >= 15, "{} Pakete", got.len());
    // the host says who speaks: a forged number does not count
    let num = n[1].peers.iter().find(|p| p.user == id).unwrap().num;
    assert!(got.iter().all(|b| Speech::read(b).unwrap().who == num));
    assert_eq!(ears[2].try_iter().count(), 0, "wer nicht im Kanal ist, hört mit");
    assert_eq!(ears[0].try_iter().count(), 0, "eigenes Echo");
    // from outside nobody can speak into it
    talk(&n[2], 0);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(ears[1].try_iter().count(), 0);
    // silenced for everybody
    let who = id.clone();
    h.s.with(&h.sid, move |c| c.command(Admin::Gag { user: who, on: true }));
    talk(&n[0], 100);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(ears[1].try_iter().count(), 0);
}

#[test]
fn cameras_and_pointers_come_and_go() {
    let h = Host::new(session(false), None);
    let mut n = vec![h.join("Anna"), h.join("Ben")];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let seq = h.state().0;
    for i in 0..50 {
        n[0].c.presence(Presence { doc: "x".into(), cursor: Some([i as f64, 0.0, 0.0]), ..Default::default() });
        std::thread::sleep(Duration::from_millis(4));
    }
    n[1].until("den letzten Zeiger", |n| n.seen.values().any(|p| p.cursor == Some([49.0, 0.0, 0.0])));
    assert_eq!(h.state().0, seq, "Zeiger gehören nicht in das Protokoll");
    let l = n[0].me.clone();
    n[0].c.send(Up::Signal { to: None, sig: Signal::Typing(GLOBAL.into()) });
    n[1].until("das Zeichen", |n| n.signals.iter().any(|s| s.0 == l));
}

#[test]
fn large_objects_and_earlier_states() {
    let h = Host::new(session(false), None);
    let mut n = vec![h.chef(), h.join("Anna")];
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let first = h.state();
    // several megabytes that do not get smaller by packing
    let mut x = 99u64;
    let data: Vec<u8> = (0..5_000_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    let hash = n[1].c.blobs.put(&data).unwrap();
    let m = Message { id: "datei".into(), chan: GLOBAL.into(), by: n[1].me.clone(), time: now_ms(), text: "siehe Anhang".into(), links: vec![Link { label: "Bild.png".into(), ver: 0, rev: 0, view: None, to: freo::collab::meta::Target::File { hash: hash.clone(), name: "Bild.png".into(), size: data.len() as u64 } }], ..Default::default() };
    n[1].meta("m/msg/datei", json!(m));
    converge(&h, &mut n);
    n[0].c.fetch(&hash);
    n[0].until("die Datei", |n| n.fetched.iter().any(|f| f.0 == hash));
    assert!(n[0].c.blobs.get(&hash).unwrap() == data);
    // what two people sent each other is not handed out to a third, even when he knows the name
    let (a, b) = (n[0].me.clone(), n[1].me.clone());
    let secret = n[1].c.blobs.put(b"nur fuer den Chef").unwrap();
    let chan = direct_id(&a, &b);
    n[1].meta(&format!("m/chan/{chan}"), json!(Channel { id: chan.clone(), name: "Direktnachricht".into(), kind: ChanKind::Direct, members: vec![a, b], about: None, pinned: vec![], voice: true }));
    let anna = n[1].me.clone();
    n[1].meta("m/msg/geheim", json!(Message { id: "geheim".into(), chan, by: anna, time: now_ms(), text: "vertraulich".into(), links: vec![Link { label: "x".into(), ver: 0, rev: 0, view: None, to: freo::collab::meta::Target::File { hash: secret.clone(), name: "x".into(), size: 17 } }], ..Default::default() }));
    n.push(h.join("Cem").up());
    converge(&h, &mut n);
    let has = |n: &Node| n.r.view.get("m/msg/geheim").is_some_and(|e| e.val["text"] == "vertraulich");
    assert!(has(&n[0]) && has(&n[1]) && !has(&n[2]));
    for i in [0, 2] {
        n[i].c.fetch(&secret);
        n[i].until("die Antwort", |n| n.fetched.iter().any(|f| f.0 == secret));
    }
    let got = |n: &Node| n.fetched.iter().find(|f| f.0 == secret).unwrap().1.is_ok();
    assert!(got(&n[0]) && !got(&n[2]));
    // history and an earlier state
    let doc = n[1].uid("SHAFT");
    n[1].change(&doc, "Tiefe", |m| depth(m, 10, 66.0));
    converge(&h, &mut n);
    let Reply::History(l) = n[0].ask(|req| Up::History { req, before: u64::MAX, count: 50 }) else { panic!() };
    assert!(l[0].label == "Tiefe" && l[0].is_cad());
    let Reply::State(old) = n[0].ask(|req| Up::State { req, seq: first.0 }) else { panic!() };
    let old = freo::collab::compare::store(old);
    let d = freo::collab::compare::diff(&old, &n[0].r.view, roles::ALL);
    assert_eq!(d.len(), 1, "{:?}", d.iter().map(|d| &d.label).collect::<Vec<_>>());
    n[0].c.send(Up::Restore { id: new_uid(), seq: first.0, scope: roles::ALL.into() });
    n[0].run(Duration::from_millis(500));
    converge(&h, &mut n);
    assert!(freo::collab::compare::diff(&old, &n[1].r.view, roles::ALL).is_empty());
}

/// Finding a session in the network by itself. Not part of the normal run: build machines often
/// have no network with multicast. `cargo test --test collab_net -- --ignored found`
#[test]
#[ignore = "braucht ein Netzwerk mit Multicast"]
fn a_session_is_found_in_the_network() {
    let dir = tempfile::tempdir().unwrap();
    let table = Table::new().unwrap();
    let mut s = Server::start(Options { port: 0, announce: true, ..Default::default() }, &table).unwrap();
    let (sid, _) = s.open(&project(), Setup { session: session(false), host: chef(), password: None, keep: Some(dir.path().into()) }, table.clone()).unwrap();
    let b = freo::collab::discovery::Browser::new(|| {}).unwrap();
    let t = Instant::now();
    let f = loop {
        if let Some(f) = b.list().into_iter().find(|f| f.id == sid) {
            break f;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "nicht gefunden: {:?}", b.list());
        std::thread::sleep(Duration::from_millis(50));
    };
    println!("gefunden nach {:.1} s unter {:?}", t.elapsed().as_secs_f64(), f.addrs);
    assert!(f.addrs.iter().all(|a| !a.ip().is_loopback()));
    assert_eq!((f.name.as_str(), f.print.clone()), ("Flugzeug", table.print().to_vec()));
    // over the address of the network, not the shortcut inside the computer
    let n = Node::new(Target { addrs: f.addrs.clone(), print: Some(f.print), session: Some(sid.clone()), login: Login::Open, name: "Gast".into(), color: None, team: String::new() }).up();
    drop(n);
    s.stop(&sid);
    let t = Instant::now();
    while b.list().iter().any(|f| f.id == sid) {
        assert!(t.elapsed() < Duration::from_secs(20), "die beendete Sitzung steht noch in der Liste");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Numbers for the documentation: `cargo test --release --test collab_net -- --ignored --nocapture`.
#[test]
#[ignore = "misst nur"]
fn load() {
    for people in [2usize, 5, 10, 20, 40] {
        let mut s = session(false);
        s.max_people = 60;
        let h = Host::new(s, None);
        let mem = freo::collab::server::memory().unwrap_or(0);
        let t = Instant::now();
        let mut n: Vec<Node> = (0..people).map(|i| h.join(&format!("P{i}"))).collect();
        n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
        let joined = t.elapsed();
        // everybody moves the camera and writes; one after the other changes geometry
        let doc: Vec<Uid> = ["BASE_PLATE", "PILLOW_BLOCK", "SHAFT", "BOLT_M10"].iter().map(|d| n[0].uid(d)).collect();
        let mut lat = vec![];
        let t = Instant::now();
        for round in 0..40u64 {
            for (i, p) in n.iter_mut().enumerate() {
                p.c.presence(Presence { doc: doc[0].clone(), cursor: Some([round as f64, i as f64, 0.0]), ..Default::default() });
            }
            let i = round as usize % people;
            let d = doc[round as usize % 4].clone();
            n[i].change(&d, "Tiefe", |m| depth(m, 10, 20.0 + round as f64));
            let (t, seq) = (Instant::now(), n[i].r.seq);
            n[i].until("die Bestätigung", |n| n.r.seq > seq && n.r.pending.is_empty());
            lat.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let work = t.elapsed().as_secs_f64();
        converge(&h, &mut n);
        lat.sort_by(|a, b| a.total_cmp(b));
        let bytes = std::fs::metadata(h.folder().join("journal.log")).unwrap().len();
        println!("{people:3} Teilnehmer: Beitritt aller {:.2} s, Änderung bestätigt nach {:.1} ms (Mitte) {:.1} ms (95 %), {:.1} Änderungen/s, Protokoll {} KB, Speicher +{} MB", joined.as_secs_f64(), lat[lat.len() / 2], lat[lat.len() * 95 / 100], 40.0 / work, bytes / 1000, (freo::collab::server::memory().unwrap_or(0).saturating_sub(mem)) / 1_000_000);
    }
}

/// Long work: the memory of host and participants has to level off. Minutes in LAUFZEIT.
#[test]
#[ignore = "läuft lange"]
fn long_run() {
    let min: f64 = std::env::var("LAUFZEIT").ok().and_then(|s| s.parse().ok()).unwrap_or(5.0);
    let h = Host::new(session(false), None);
    let mut n: Vec<Node> = (0..5).map(|i| h.join(&format!("P{i}"))).collect();
    n.iter_mut().for_each(|n| n.until("die Verbindung", Node::on));
    let docs: Vec<Uid> = ["BASE_PLATE", "PILLOW_BLOCK", "SHAFT", "BOLT_M10"].iter().map(|d| n[0].uid(d)).collect();
    let t = Instant::now();
    let (mut k, mut marks, mut refused) = (0u64, vec![], 0);
    while t.elapsed().as_secs_f64() < min * 60.0 {
        k += 1;
        let i = k as usize % 5;
        let d = docs[k as usize % 4].clone();
        n[i].change(&d, "Tiefe", |m| depth(m, 10, 20.0 + (k % 50) as f64));
        for p in &mut n {
            p.c.presence(Presence { doc: d.clone(), cursor: Some([k as f64, 0.0, 0.0]), ..Default::default() });
            p.run(Duration::from_millis(2));
            // refused drafts wait for a person's decision; here nobody decides
            refused += p.refused.drain(..).count();
        }
        if k % 97 == 0 {
            n[(k / 97) as usize % 5].c.cut();
        }
        if t.elapsed().as_secs_f64() * 10.0 / (min * 60.0) > marks.len() as f64 {
            converge(&h, &mut n);
            marks.push(freo::collab::server::memory().unwrap_or(0) / 1_000_000);
        }
    }
    converge(&h, &mut n);
    println!("{k} Änderungen in {min} Minuten ({refused} als Konflikt abgelehnt), Speicher in MB: {marks:?}");
    let (mid, end) = (marks[marks.len() / 2], marks[marks.len() - 1]);
    assert!(end <= mid + mid / 4 + 20, "der Speicher wächst: {marks:?}");
}
