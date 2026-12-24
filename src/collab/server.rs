//! The host: one QUIC endpoint for any number of sessions. Each session has a thread that owns
//! its `Authority`; the network runs on another thread and passes speech and pointers on without
//! waiting for it, so neither ever waits for geometry or the disk.

use super::auth::{self, Challenge, Entry, Method, Table};
use super::authority::{Authority, Event};
use super::entity::*;
use super::journal::{hex, Blobs, MAX_BLOB};
use super::meta::*;
use super::policy::{sees, Seen};
use super::proto::*;
use super::roles::{self, all, allowed, one, Perm};
use super::validate::{Job, Shape, Validator};
use bytes::Bytes;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tmpsc;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug)]
pub struct Options {
    pub port: u16,
    /// address to listen on; all interfaces by default
    pub bind: IpAddr,
    /// also accept connections that do not come from the local network
    pub public: bool,
    /// announce the sessions in the local network
    pub announce: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { port: PORT, bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED), public: false, announce: true }
    }
}

/// Addresses of a private network: the ones a session is for.
pub fn local_addr(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(a) => local_addr(IpAddr::V4(a)),
            None => a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00 || (a.segments()[0] & 0xffc0) == 0xfe80,
        },
    }
}

/// This machine's addresses in private networks.
pub fn own_addrs() -> Vec<Ipv4Addr> {
    let mut v: Vec<Ipv4Addr> = mdns_sd_ifaces().into_iter().filter(|a| !a.is_loopback() && local_addr(IpAddr::V4(*a))).collect();
    // home and office networks first, link-local last
    v.sort_by_key(|a| (a.is_link_local(), a.octets()[0] == 172, a.octets()));
    v.dedup();
    v
}

fn mdns_sd_ifaces() -> Vec<Ipv4Addr> {
    if_addrs::get_if_addrs().unwrap_or_default().into_iter().filter_map(|i| if let IpAddr::V4(a) = i.ip() { Some(a) } else { None }).collect()
}

/// Folder of all hosted sessions.
pub fn sessions_dir() -> Option<PathBuf> {
    super::home().map(|d| d.join("sessions"))
}

// ---------------------------------------------------------------- what network and session share

struct Conn {
    user: Uid,
    num: u16,
    out: tmpsc::UnboundedSender<Bytes>,
    queued: Arc<AtomicUsize>,
    quic: quinn::Connection,
    /// speech and pointers go to and from it
    live: bool,
    /// it has the state up to now: commits follow
    ready: bool,
    voice: Option<String>,
    muted: bool,
    deaf: bool,
    gagged: bool,
    /// may speak, and in which channels
    channels: HashSet<String>,
    presence: Option<Presence>,
    presence_n: u64,
    sent: HashMap<u16, u64>,
    presence_ok: bool,
}

#[derive(Default)]
struct Shared {
    conns: BTreeMap<u64, Conn>,
    /// numbers of the participants in datagrams
    nums: HashMap<Uid, u16>,
    in_bytes: AtomicU64,
    out_bytes: AtomicU64,
}

/// Unsent bytes at which a connection counts as too slow; it then comes back and is brought up
/// to date in one go.
const MAX_QUEUED: usize = 96 << 20;

impl Shared {
    fn send(&self, id: u64, m: &Down) {
        let Some(c) = self.conns.get(&id) else { return };
        match frame(m) {
            Ok(b) => self.send_raw(c, Bytes::from(b)),
            Err(_) => c.quic.close(4u32.into(), "Nachricht zu groß".as_bytes()),
        }
    }
    fn send_raw(&self, c: &Conn, b: Bytes) {
        if c.queued.fetch_add(b.len(), Relaxed) > MAX_QUEUED {
            c.quic.close(3u32.into(), "Die Verbindung ist zu langsam.".as_bytes());
            return;
        }
        self.out_bytes.fetch_add(b.len() as u64, Relaxed);
        let _ = c.out.send(b);
    }
    fn to_user(&self, user: &str, m: &Down) {
        for (id, c) in &self.conns {
            if c.user == user {
                self.send(*id, m);
            }
        }
    }
    fn peers(&self) -> Vec<Peer> {
        self.conns
            .values()
            .filter(|c| c.live)
            .map(|c| Peer { user: c.user.clone(), num: c.num, online: true, rtt_ms: c.quic.rtt().as_millis() as u32, voice: c.voice.clone(), muted: c.muted, deaf: c.deaf, gagged: c.gagged })
            .collect()
    }
}

enum In {
    /// somebody was let in by his credentials
    Login { conn: u64, entry: Entry, hello: Hello, quic: quinn::Connection, out: tmpsc::UnboundedSender<Bytes>, queued: Arc<AtomicUsize>, answer: tokio::sync::oneshot::Sender<Result<(Uid, Option<String>, bool), String>> },
    Msg(u64, Box<Up>),
    Gone(u64),
    Shapes(u64, Vec<Shape>),
    /// a finished background task's answer
    Answer(u64, u64, Reply),
    Backup(Result<PathBuf, String>),
    Stop(Sender<()>),
    /// for the window of the hosting program
    Do(Box<dyn FnOnce(&mut Core) + Send>),
}

/// A session as the network sees it.
struct Handle {
    tx: Sender<In>,
    shared: Arc<Mutex<Shared>>,
    auth: Arc<Mutex<Table>>,
    blobs: Arc<Blobs>,
    info: Arc<Mutex<Info>>,
    dir: Option<PathBuf>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// large objects a person may fetch
    grants: Arc<Mutex<HashMap<String, HashSet<Uid>>>>,
}

// ---------------------------------------------------------------- one session

pub struct Core {
    pub auth: Authority,
    id: Uid,
    dir: Option<PathBuf>,
    table: Arc<Mutex<Table>>,
    shared: Arc<Mutex<Shared>>,
    info: Arc<Mutex<Info>>,
    grants: Arc<Mutex<HashMap<String, HashSet<Uid>>>>,
    tx: Sender<In>,
    validator: Arc<Validator>,
    log: VecDeque<String>,
    audit: Option<std::fs::File>,
    started: Instant,
    limits: HashMap<u64, Bucket>,
    rejected: u64,
    conflicts: u64,
    last_backup: Option<u64>,
    last_checkpoint: Instant,
    rate: (Instant, u64, u64, u64, u64),
    cpu: (Instant, f64, f32),
    handover: Option<Handover>,
    port: u16,
    ended: bool,
    differs: HashSet<(Uid, u64)>,
}

struct Handover {
    to: Uid,
    until: Instant,
    seq: u64,
    sum: Sum,
    archive: String,
}

/// A budget that refills with time: messages and bytes a connection may send.
struct Bucket {
    n: f64,
    bytes: f64,
    at: Instant,
}

impl Bucket {
    fn new() -> Bucket {
        Bucket { n: 400.0, bytes: 64e6, at: Instant::now() }
    }
    fn take(&mut self, n: f64, bytes: f64) -> bool {
        let dt = self.at.elapsed().as_secs_f64();
        self.at = Instant::now();
        self.n = (self.n + dt * 200.0).min(400.0);
        self.bytes = (self.bytes + dt * 16e6).min(64e6);
        if self.n < n || self.bytes < bytes {
            return false;
        }
        self.n -= n;
        self.bytes -= bytes;
        true
    }
}

const KEEP_BACKUPS: usize = 10;

impl Core {
    fn say(&mut self, text: impl AsRef<str>) {
        let t = now_ms();
        let line = format!("{} {}", stamp(t), text.as_ref());
        if let Some(d) = &self.dir {
            let p = d.join("server.log");
            if std::fs::metadata(&p).is_ok_and(|m| m.len() > 4 << 20) {
                let _ = std::fs::rename(&p, d.join("server.1.log"));
            }
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{line}");
            }
        }
        self.log.push_back(line);
        if self.log.len() > 2000 {
            self.log.pop_front();
        }
    }

    /// Who did what to the session itself; changes to the project are in the journal.
    fn note(&mut self, who: &str, what: &str) {
        let name = one::<Person>(&self.auth.store, "user", who).map(|p| p.name).unwrap_or_default();
        if let Some(f) = &mut self.audit {
            let _ = writeln!(f, "{}", json!({"time": now_ms(), "who": who, "name": name, "what": what}));
        }
        self.say(format!("{}: {what}", if name.is_empty() { "Host" } else { &name }));
    }

    fn save_table(&mut self) {
        let Some(d) = &self.dir else { return };
        let r = lock(&self.table).save(&d.join("auth.bin"));
        if let Err(e) = r {
            self.say(format!("Anmeldedaten nicht gespeichert: {e}"));
        }
    }

    fn run(mut self, rx: Receiver<In>) {
        let mut tick = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(In::Stop(done)) => {
                    self.close("Der Host hat die Sitzung angehalten.", true);
                    let _ = done.send(());
                    return;
                }
                Ok(m) => {
                    self.auth.now = now_ms();
                    self.handle(m);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if tick.elapsed() > Duration::from_secs(1) {
                tick = Instant::now();
                self.tick();
            }
            self.pump();
            if self.ended {
                return;
            }
        }
    }

    /// Stops accepting changes, saves the state and says goodbye.
    fn close(&mut self, text: &str, again: bool) {
        self.auth.freeze(true);
        self.pump();
        let r = self.auth.journal.snapshot(&self.auth.store, self.auth.seq, self.auth.rev);
        if let Err(e) = r {
            self.say(e);
        }
        self.save_table();
        self.say(format!("Sitzung angehalten bei Änderung {}: {text}", self.auth.seq));
        let sh = lock(&self.shared);
        for id in sh.conns.keys() {
            sh.send(*id, &Down::Bye { text: text.into(), again });
        }
    }

    fn tick(&mut self) {
        self.auth.tick(now_ms());
        let min = self.auth.session().map_or(0, |s| s.checkpoint_min);
        if min > 0 && self.last_checkpoint.elapsed() > Duration::from_secs(min * 60) {
            self.last_checkpoint = Instant::now();
            if self.auth.checkpoint(&format!("Sicherungspunkt {}", stamp(now_ms()))) {
                self.backup(None);
            }
        }
        if self.handover.as_ref().is_some_and(|h| h.until < Instant::now()) {
            self.abort_handover("Der neue Host hat nicht rechtzeitig geantwortet.");
        }
        let peers = lock(&self.shared).peers();
        let sh = lock(&self.shared);
        for (id, _) in sh.conns.iter().filter(|c| c.1.live) {
            sh.send(*id, &Down::Peers(peers.clone()));
        }
        drop(sh);
        let (i, o) = {
            let s = lock(&self.shared);
            (s.in_bytes.load(Relaxed), s.out_bytes.load(Relaxed))
        };
        let dt = self.rate.0.elapsed().as_secs_f64().max(0.1);
        self.rate = (Instant::now(), i, o, ((i - self.rate.1) as f64 / dt) as u64, ((o - self.rate.2) as f64 / dt) as u64);
        if let Some(c) = cpu_seconds() {
            let dt = self.cpu.0.elapsed().as_secs_f64().max(0.1);
            self.cpu = (Instant::now(), c, ((c - self.cpu.1) / dt * 100.0) as f32);
        }
        self.publish();
    }

    /// Name and number of people for the list of sessions.
    fn publish(&self) {
        let Some(s) = self.auth.session() else { return };
        let mut i = lock(&self.info);
        i.name = s.name;
        i.project = super::project::doc_name(&self.auth.store, &self.auth.root).unwrap_or_default();
        i.people = lock(&self.shared).conns.values().filter(|c| c.live).map(|c| &c.user).collect::<HashSet<_>>().len();
        i.max = s.max_people;
        i.approval = s.approval;
        i.password = lock(&self.table).has_password();
    }

    /// Passes on what the authority decided.
    fn pump(&mut self) {
        loop {
            let ev = self.auth.events();
            if ev.is_empty() {
                return;
            }
            for e in ev {
                match e {
                    Event::Commit(c) => self.committed(&c),
                    Event::Ack { user, id, seq } => lock(&self.shared).to_user(&user, &Down::Ack { id, seq }),
                    Event::Reject { user, reject } => {
                        self.rejected += 1;
                        if reject.why == super::authority::Why::Conflict {
                            self.conflicts += 1;
                        }
                        let who = one::<Person>(&self.auth.store, "user", &user).map(|p| p.name).unwrap_or_default();
                        self.say(format!("Abgelehnt ({}) von {who}: {}", reject.why.label(), reject.text));
                        lock(&self.shared).to_user(&user, &Down::Reject(reject));
                    }
                    Event::Job(j) => self.job(j),
                    Event::Notice { to, text, key } => {
                        let sh = lock(&self.shared);
                        to.iter().for_each(|u| sh.to_user(u, &Down::Notice { text: text.clone(), key: key.clone() }));
                    }
                    Event::Locks => {
                        let l = self.auth.lock_list();
                        let sh = lock(&self.shared);
                        sh.conns.iter().filter(|c| c.1.live).for_each(|(id, _)| sh.send(*id, &Down::Locks(l.clone())));
                    }
                }
            }
        }
    }

    fn job(&self, j: Job) {
        let (v, tx) = (self.validator.clone(), self.tx.clone());
        let id = j.id;
        let r = std::thread::Builder::new().name("collab-regen".into()).stack_size(64 << 20).spawn(move || {
            let s = v.run(&j);
            let _ = tx.send(In::Shapes(j.id, s));
        });
        if r.is_err() {
            // no thread to be had: the change is checked again later as not fitting
            let _ = self.tx.send(In::Shapes(id, vec![]));
        }
    }

    /// The part of a commit a person may see.
    fn cut(&self, c: &Commit, user: &str) -> Commit {
        let s = &self.auth.store;
        let mut out = c.clone();
        out.changes.retain_mut(|x| {
            x.old = None;
            let Some(v) = &x.new else { return !is_meta(&x.key) || known(&x.key) };
            match sees(s, user, &x.key, v) {
                Seen::Yes => true,
                Seen::Hidden(h) => {
                    x.new = Some(Arc::new(h));
                    true
                }
                Seen::No => false,
            }
        });
        out
    }

    fn committed(&mut self, c: &Arc<Commit>) {
        let kinds: HashSet<&str> = c.changes.iter().filter(|x| is_meta(&x.key)).filter_map(|x| x.key.split('/').nth(1)).collect();
        // rules about who sees what may have changed
        let rules = kinds.iter().any(|k| matches!(*k, "user" | "role" | "grant" | "area"));
        let hide = self.hides();
        let chans: Vec<Channel> = c.changes.iter().filter(|x| x.key.starts_with("m/chan/")).filter_map(|x| x.new.as_ref().and_then(|v| roles::read(v))).filter(|c: &Channel| !c.members.is_empty()).collect();
        let users: Vec<(u64, Uid)> = lock(&self.shared).conns.iter().filter(|c| c.1.live && c.1.ready).map(|(i, c)| (*i, c.user.clone())).collect();
        for (id, u) in users {
            if (rules && hide) || chans.iter().any(|ch| ch.members.contains(&u) && c.changes.iter().any(|x| x.key == format!("m/chan/{}", ch.id) && x.old.as_ref().is_some_and(|o| !o.val["members"].as_array().is_some_and(|m| m.iter().any(|m| *m == *u))))) {
                self.whole(id, &u);
                continue;
            }
            let m = Down::Commit(self.cut(c, &u));
            lock(&self.shared).send(id, &m);
        }
        if rules || kinds.contains("chan") || kinds.contains("session") {
            self.rights();
        }
        if kinds.contains("user") {
            self.people(c);
        }
        lock(&self.grants).clear();
    }

    /// Whether anything is kept from anybody at all.
    fn hides(&self) -> bool {
        let s = &self.auth.store;
        all::<Grant>(s, "grant").iter().any(|g| g.deny.contains(&Perm::View)) || all::<Role>(s, "role").iter().any(|r| !r.perms.contains(&Perm::View))
    }

    /// People who were let in, removed or renamed.
    fn people(&mut self, c: &Commit) {
        for x in c.changes.iter().filter(|x| x.key.starts_with("m/user/")) {
            let Some(p) = x.new.as_ref().and_then(|v| roles::read::<Person>(v)) else { continue };
            let was = x.old.as_ref().and_then(|o| roles::read::<Person>(&o.val)).map(|p| p.state);
            if was == Some(p.state) {
                continue;
            }
            match p.state {
                PersonState::Member => {
                    let ids: Vec<u64> = {
                        let mut sh = lock(&self.shared);
                        sh.conns.iter_mut().filter(|c| c.1.user == p.id && !c.1.live).map(|(i, c)| (*i, c.live = true).0).collect()
                    };
                    for i in ids {
                        // the client then asks for the state itself
                        lock(&self.shared).send(i, &Down::Admitted);
                    }
                    self.rights();
                }
                PersonState::Removed => {
                    lock(&self.table).drop_token(&p.id);
                    self.save_table();
                    let sh = lock(&self.shared);
                    for (i, _) in sh.conns.iter().filter(|c| c.1.user == p.id) {
                        sh.send(*i, &Down::Bye { text: "Du wurdest aus der Sitzung entfernt.".into(), again: false });
                    }
                }
                PersonState::Waiting => {}
            }
        }
    }

    /// Tells the network thread who may speak where.
    fn rights(&self) {
        let s = &self.auth.store;
        let ses = self.auth.session();
        let chans: Vec<Channel> = all(s, "chan");
        for c in lock(&self.shared).conns.values_mut() {
            let voice = ses.as_ref().is_some_and(|x| x.voice) && allowed(s, &c.user, Perm::Voice, None);
            c.channels = chans.iter().filter(|h| voice && h.voice && h.sees(&c.user)).map(|h| h.id.clone()).collect();
            if c.voice.as_ref().is_some_and(|v| !c.channels.contains(v)) {
                c.voice = None;
            }
            c.presence_ok = allowed(s, &c.user, Perm::View, None);
        }
    }

    /// Sends the whole state, or what is missing since `have`.
    fn bring(&mut self, conn: u64, user: &str, have: Option<(u64, Sum)>) {
        let seq = self.auth.seq;
        if let Some(c) = lock(&self.shared).conns.get_mut(&conn) {
            c.ready = true;
        }
        if let Some((n, _)) = have.filter(|(n, _)| *n <= seq && seq - n <= 5000 && !self.hides()) {
            let mut list = vec![];
            let mut ok = true;
            for q in n + 1..=seq {
                match self.auth.journal.commit(q) {
                    Ok(c) => {
                        // somebody who was added to a conversation gets its past with everything
                        ok &= !c.changes.iter().any(|x| x.key.starts_with("m/chan/") && x.old.is_some() && x.new.as_ref().is_some_and(|v| v["members"].as_array().is_some_and(|m| !m.is_empty())));
                        list.push(self.cut(&c, user));
                    }
                    Err(_) => ok = false,
                }
            }
            if ok {
                let sh = lock(&self.shared);
                list.into_iter().for_each(|c| sh.send(conn, &Down::Commit(c)));
                sh.send(conn, &Down::Synced { seq });
                return;
            }
        }
        self.whole(conn, user);
    }

    fn whole(&self, conn: u64, user: &str) {
        self.state(user, &self.auth.store, |m| lock(&self.shared).send(conn, &m));
        lock(&self.shared).send(conn, &Down::Synced { seq: self.auth.seq });
    }

    fn visible(&self, user: &str, st: &Store) -> Vec<(Key, Ent)> {
        let s = &self.auth.store;
        let mut out = vec![];
        for (k, e) in st.iter() {
            match sees(s, user, k, &e.val) {
                Seen::Yes => out.push((k.clone(), e.clone())),
                Seen::Hidden(h) => out.push((k.clone(), Ent { val: Arc::new(h), ..e.clone() })),
                Seen::No => {}
            }
        }
        out
    }

    fn state(&self, user: &str, st: &Store, mut put: impl FnMut(Down)) {
        let list = self.visible(user, st);
        // pieces of about a megabyte, so other messages are not held up
        let mut part = vec![];
        let (mut size, mut first) = (0, true);
        let n = list.len();
        let mk = |ents, first, last| Down::State { seq: self.auth.seq, rev: self.auth.rev, sum: st.sum(), first, last, ents };
        for (i, (k, e)) in list.into_iter().enumerate() {
            size += 120 + weight(&e.val);
            part.push((k, e));
            if size > 1 << 20 && i + 1 < n {
                put(mk(std::mem::take(&mut part), first, false));
                (size, first) = (0, false);
            }
        }
        put(mk(part, first, true));
    }

    fn handle(&mut self, m: In) {
        match m {
            In::Login { conn, entry, hello, quic, out, queued, answer } => {
                let r = self.login(entry, hello);
                if let Ok((user, _, waiting)) = &r {
                    let mut sh = lock(&self.shared);
                    let next = sh.nums.len() as u16 + 1;
                    let num = *sh.nums.entry(user.clone()).or_insert(next);
                    // one place at a time: an old connection of the same person makes way
                    let old: Vec<u64> = sh.conns.iter().filter(|c| c.1.user == *user).map(|c| *c.0).collect();
                    for o in old {
                        sh.send(o, &Down::Bye { text: "Du bist von einem anderen Fenster aus beigetreten.".into(), again: false });
                        sh.conns.remove(&o);
                    }
                    sh.conns.insert(
                        conn,
                        Conn {
                            user: user.clone(),
                            num,
                            out,
                            queued,
                            quic,
                            live: !waiting,
                            ready: false,
                            voice: None,
                            muted: false,
                            deaf: false,
                            gagged: false,
                            channels: HashSet::new(),
                            presence: None,
                            presence_n: 0,
                            sent: HashMap::new(),
                            presence_ok: false,
                        },
                    );
                    drop(sh);
                    self.limits.insert(conn, Bucket::new());
                    self.rights();
                    self.publish();
                }
                let _ = answer.send(r);
            }
            In::Gone(conn) => {
                self.limits.remove(&conn);
                let gone = lock(&self.shared).conns.remove(&conn);
                if let Some(c) = gone {
                    if !lock(&self.shared).conns.values().any(|x| x.user == c.user) {
                        self.auth.left(&c.user);
                        if let Some(mut p) = one::<Person>(&self.auth.store, "user", &c.user).filter(|p| p.state != PersonState::Removed) {
                            p.seen = now_ms();
                            self.auth.system("Verbindung getrennt", vec![(format!("m/user/{}", c.user), Some(json!(p)))]);
                        }
                        self.note(&c.user, "getrennt");
                        if self.handover.as_ref().is_some_and(|h| h.to == c.user) {
                            self.abort_handover("Der neue Host hat die Verbindung verloren.");
                        }
                    }
                }
                self.publish();
            }
            In::Shapes(j, s) => self.auth.finish(j, s),
            In::Answer(conn, req, r) => lock(&self.shared).send(conn, &Down::Reply { req, r }),
            In::Backup(r) => match r {
                Ok(p) => {
                    self.last_backup = Some(now_ms());
                    self.say(format!("Sicherung: {}", p.display()));
                }
                Err(e) => self.say(format!("Sicherung fehlgeschlagen: {e}")),
            },
            In::Do(f) => f(self),
            In::Stop(_) => {}
            In::Msg(conn, m) => {
                let Some((user, live)) = lock(&self.shared).conns.get(&conn).map(|c| (c.user.clone(), c.live)) else { return };
                if live {
                    self.up(conn, &user, *m);
                }
            }
        }
    }

    fn login(&mut self, entry: Entry, hello: Hello) -> Result<(Uid, Option<String>, bool), String> {
        let s = &self.auth.store;
        let ses = self.auth.session().ok_or("Die Sitzung ist nicht bereit.")?;
        let now = now_ms();
        if self.auth_frozen() {
            return Err("Die Sitzung wird gerade übergeben. Bitte gleich noch einmal versuchen.".into());
        }
        let (role, direct) = match entry {
            Entry::Person(u) => {
                let p: Person = one(s, "user", &u).ok_or("Dich kennt diese Sitzung nicht mehr.")?;
                self.save_table();
                return match p.state {
                    PersonState::Removed => Err("Du wurdest aus dieser Sitzung entfernt.".into()),
                    st => {
                        self.note(&u, "verbunden");
                        Ok((u, None, st == PersonState::Waiting))
                    }
                };
            }
            Entry::New { role, direct } => (role, direct),
        };
        let Hello::Join { name, color, team } = hello else { return Err("Unerwartete Nachricht.".into()) };
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
        if name.is_empty() {
            return Err("Bitte einen Namen angeben.".into());
        }
        let people: Vec<Person> = all(s, "user");
        if people.iter().filter(|p| p.state == PersonState::Member).count() >= ses.max_people {
            return Err(format!("Die Sitzung ist voll ({} Teilnehmer).", ses.max_people));
        }
        if people.iter().filter(|p| p.state == PersonState::Waiting).count() >= 50 {
            return Err("Es warten schon zu viele auf Einlass.".into());
        }
        if people.iter().any(|p| p.state != PersonState::Removed && p.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("„{name}“ ist schon dabei. Bitte einen anderen Namen wählen."));
        }
        let used: Vec<[u8; 3]> = people.iter().map(|p| p.color).collect();
        let color = color.filter(|c| !used.contains(c)).or_else(|| COLORS.iter().find(|c| !used.contains(c)).copied()).unwrap_or(COLORS[people.len() % COLORS.len()]);
        let waiting = ses.approval && !direct;
        let role = role.filter(|r| one::<Role>(s, "role", r).is_some_and(|r| r.id != roles::HOST)).unwrap_or(ses.default_role);
        let p = Person { id: new_uid(), name, color, role, state: if waiting { PersonState::Waiting } else { PersonState::Member }, team: team.chars().take(60).collect(), joined: now, seen: now };
        if !self.auth.system(if waiting { "Bittet um Einlass" } else { "Beigetreten" }, vec![(format!("m/user/{}", p.id), Some(json!(p)))]) {
            return Err("Der Host konnte dich nicht eintragen (kein Speicherplatz?).".into());
        }
        let t = lock(&self.table).token(&p.id, now);
        self.save_table();
        self.note(&p.id, if waiting { "bittet um Einlass" } else { "beigetreten" });
        Ok((p.id, Some(t), waiting))
    }

    fn auth_frozen(&self) -> bool {
        self.handover.is_some()
    }

    fn up(&mut self, conn: u64, user: &str, m: Up) {
        let ok = |s: &mut Core, req, r: Reply| lock(&s.shared).send(conn, &Down::Reply { req, r });
        match m {
            Up::Sync { have } => {
                self.bring(conn, user, have);
                let l = self.auth.lock_list();
                let sh = lock(&self.shared);
                sh.send(conn, &Down::Locks(l));
                sh.send(conn, &Down::Peers(sh.peers()));
            }
            Up::Txn(t) => self.auth.submit(user, t),
            Up::Undo { id, redo, target } => self.auth.undo(user, id, redo, target),
            Up::Restore { id, seq, scope } => {
                self.note(user, &format!("stellt Änderung {seq} wieder her ({scope})"));
                self.auth.restore(user, id, seq, &scope);
            }
            Up::Lock { key, kind } => {
                if let Err(text) = self.auth.lock(user, &key, kind) {
                    lock(&self.shared).send(conn, &Down::LockNo { key, text });
                }
            }
            Up::Unlock { key } => self.auth.unlock(user, &key),
            Up::AskLock { key } => self.auth.ask_lock(user, &key),
            Up::MoveLock { key, to } => match self.auth.move_lock(user, &key, &to) {
                Ok(()) => self.note(user, &format!("Sperre {key} → {}", if to.is_empty() { "aufgehoben" } else { &to })),
                Err(text) => lock(&self.shared).send(conn, &Down::LockNo { key, text }),
            },
            Up::Lease { doc, comps, n } => {
                let ids = self.auth.lease(user, &doc, comps, n);
                lock(&self.shared).send(conn, &Down::Lease { doc, comps, ids });
            }
            Up::History { req, before, count } => {
                let hide = self.hides();
                let s = &self.auth.store;
                let list = self.auth.journal.heads.iter().rev().filter(|h| h.seq < before).take(count.min(500));
                let list = list
                    .map(|h| {
                        let mut h = h.clone();
                        h.keys.retain(|k| if is_meta(k) { known(k) } else { !hide || allowed(s, user, Perm::View, Some(k)) });
                        h.keys.truncate(200);
                        h
                    })
                    .collect();
                ok(self, req, Reply::History(list));
            }
            Up::Commit { req, seq } => {
                let r = match self.auth.journal.commit(seq) {
                    Ok(c) => {
                        let s = &self.auth.store;
                        let old = c.changes.iter().filter_map(|x| x.old.as_ref().map(|o| (x.key.clone(), o.clone()))).filter(|(k, o)| matches!(sees(s, user, k, &o.val), Seen::Yes)).collect::<HashMap<_, _>>();
                        let cut = self.cut(&c, user);
                        let old = cut.changes.iter().map(|x| old.get(&x.key).cloned()).collect();
                        Reply::Commit(Box::new(cut), old)
                    }
                    Err(e) => Reply::Error(e),
                };
                ok(self, req, r);
            }
            Up::State { req, seq } => {
                let r = match self.auth.journal.state_at(seq) {
                    Ok(st) => Reply::State(self.visible(user, &st).into_iter().filter(|(k, _)| !is_meta(k)).collect()),
                    Err(e) => Reply::Error(e),
                };
                ok(self, req, r);
            }
            Up::HasBlobs { req, hashes } => {
                let miss = hashes.into_iter().take(10_000).filter(|h| !self.auth.blobs.has(h)).collect();
                ok(self, req, Reply::Missing(miss));
            }
            Up::Presence(p) => {
                if let Some(c) = lock(&self.shared).conns.get_mut(&conn) {
                    c.presence = Some(*p);
                    c.presence_n += 1;
                }
            }
            Up::Voice { chan, muted, deaf } => {
                if let Some(c) = lock(&self.shared).conns.get_mut(&conn) {
                    c.voice = chan.filter(|h| c.channels.contains(h));
                    (c.muted, c.deaf) = (muted, deaf);
                }
                let sh = lock(&self.shared);
                let p = sh.peers();
                sh.conns.iter().filter(|c| c.1.live).for_each(|(i, _)| sh.send(*i, &Down::Peers(p.clone())));
            }
            Up::Signal { to, sig } => {
                let sh = lock(&self.shared);
                for (i, c) in sh.conns.iter().filter(|(i, c)| **i != conn && c.live) {
                    if to.as_ref().is_none_or(|t| *t == c.user) {
                        sh.send(*i, &Down::Signal { from: user.into(), sig: sig.clone() });
                    }
                }
            }
            Up::Admin { req, cmd } => {
                if let Some(r) = self.admin(conn, req, user, cmd) {
                    ok(self, req, r);
                }
            }
            Up::TookOver { addrs, print, seq, sum } => self.taken(user, addrs, print, seq, sum),
            Up::Differs { doc, seq, volume, faces } => {
                if self.differs.insert((doc.clone(), seq)) && self.differs.len() < 1000 {
                    let name = super::project::doc_name(&self.auth.store, &doc).unwrap_or_default();
                    self.note(user, &format!("„{name}“ regeneriert dort anders als beim Host (Volumen {volume:.6}, {faces} Flächen, Änderung {seq})"));
                }
            }
            Up::Bye => {
                if let Some(c) = lock(&self.shared).conns.get(&conn) {
                    c.quic.close(0u32.into(), b"");
                }
            }
        }
    }

    /// A command typed at the console of a host without a window. Answers that take a while
    /// (backup) end up in the log.
    pub fn command(&mut self, cmd: Admin) -> Option<Reply> {
        let host = self.auth.session()?.host;
        self.auth.now = now_ms();
        self.admin(0, 0, &host, cmd)
    }
    pub fn everybody(&self) -> Vec<(Person, bool)> {
        let sh = lock(&self.shared);
        all::<Person>(&self.auth.store, "user").into_iter().map(|p| { let on = sh.conns.values().any(|c| c.live && c.user == p.id); (p, on) }).collect()
    }
    /// Lets somebody in who is waiting.
    pub fn admit(&mut self, name: &str) -> bool {
        let Some(p) = all::<Person>(&self.auth.store, "user").into_iter().find(|p| p.state == PersonState::Waiting && p.name == name) else { return false };
        self.auth.now = now_ms();
        self.auth.system("Eingelassen", vec![(format!("m/user/{}", p.id), Some(json!(Person { state: PersonState::Member, ..p })))]);
        self.note("", &format!("{name} eingelassen"));
        true
    }

    fn admin(&mut self, conn: u64, req: u64, user: &str, cmd: Admin) -> Option<Reply> {
        let s = &self.auth.store;
        let need = if matches!(cmd, Admin::Invite { .. }) { Perm::Invite } else { Perm::ManageSession };
        if !allowed(s, user, need, None) {
            self.note(user, "Verwaltungsbefehl ohne Berechtigung abgelehnt");
            return Some(Reply::Error(format!("Dafür fehlt das Recht „{}“.", need.label())));
        }
        Some(match cmd {
            Admin::Invite { role, minutes, uses, direct } => {
                let mine = roles::role_of(s, user).map_or(0, |r| r.rank);
                match one::<Role>(s, "role", &role) {
                    Some(r) if r.id != roles::HOST && r.rank <= mine => {}
                    _ => return Some(Reply::Error("Diese Rolle kannst du nicht vergeben.".into())),
                }
                let until = now_ms() + minutes.clamp(1, 60 * 24 * 30) as u64 * 60_000;
                let (id, secret, print) = {
                    let mut t = lock(&self.table);
                    let (i, k) = t.invite(&role, until, uses.clamp(1, 250), direct && allowed(s, user, Perm::ManageSession, None));
                    (i, k, t.print())
                };
                self.save_table();
                self.note(user, &format!("Einladung {id} als {role} erstellt"));
                let c = auth::Code { id, secret, port: self.port, hosts: own_addrs().into_iter().take(3).collect(), print: Some(print[..16].try_into().unwrap()) };
                Reply::Invite { short: c.short(), long: c.long(), until }
            }
            Admin::Kick { user: who, ban } => {
                // through the same rules as any change of a person
                let Some(e) = s.get(&format!("m/user/{who}")) else { return Some(Reply::Error("Diesen Teilnehmer gibt es nicht.".into())) };
                let ctx = super::policy::Ctx { s, user, now: now_ms(), rev: self.auth.rev, seq: self.auth.seq };
                let mut v = (*e.val).clone();
                v["state"] = json!(PersonState::Removed);
                match super::policy::check(&ctx, &format!("m/user/{who}"), Some(&e.val), Some(&v)) {
                    Err(e) => Reply::Error(e),
                    Ok(_) if ban => {
                        self.auth.system("Teilnehmer entfernt", vec![(format!("m/user/{who}"), Some(v))]);
                        self.note(user, &format!("hat {who} entfernt"));
                        Reply::Ok("Entfernt.".into())
                    }
                    Ok(_) => {
                        lock(&self.shared).to_user(&who, &Down::Bye { text: "Der Host hat deine Verbindung getrennt.".into(), again: false });
                        self.note(user, &format!("hat {who} getrennt"));
                        Reply::Ok("Getrennt.".into())
                    }
                }
            }
            Admin::Password(p) => {
                if p.as_ref().is_some_and(|p| p.chars().count() < 6) {
                    return Some(Reply::Error("Das Passwort braucht mindestens sechs Zeichen.".into()));
                }
                lock(&self.table).set_password(p.as_deref());
                self.save_table();
                self.note(user, if p.is_some() { "Passwort geändert" } else { "Passwort entfernt" });
                self.publish();
                Reply::Ok("Gespeichert.".into())
            }
            Admin::Backup => {
                self.note(user, "Sicherung angefordert");
                self.backup(Some((conn, req)));
                return None;
            }
            Admin::Stats => {
                let st = self.stats();
                let (blobs, dir, tx) = (self.auth.blobs.clone(), self.dir.clone(), self.tx.clone());
                // walking the folder may take a moment
                let _ = std::thread::Builder::new().name("collab-stats".into()).spawn(move || {
                    let mut st = st;
                    st.blob_bytes = blobs.bytes();
                    st.free_bytes = dir.as_deref().and_then(free_space);
                    st.memory_bytes = memory();
                    let _ = tx.send(In::Answer(conn, req, Reply::Stats(Box::new(st))));
                });
                return None;
            }
            Admin::Log => Reply::Lines(self.log.iter().cloned().collect()),
            Admin::Audit => {
                self.note(user, "Prüfprotokoll ausgegeben");
                Reply::Lines(self.audit_lines())
            }
            Admin::Gag { user: who, on } => {
                for c in lock(&self.shared).conns.values_mut().filter(|c| c.user == who) {
                    c.gagged = on;
                }
                self.note(user, &format!("Mikrofon von {who} {}", if on { "gesperrt" } else { "freigegeben" }));
                Reply::Ok(String::new())
            }
            Admin::HandOver { user: to } => match self.start_handover(user, &to) {
                Ok(()) => Reply::Ok("Übergabe läuft.".into()),
                Err(e) => Reply::Error(e),
            },
            Admin::End => {
                self.note(user, "Sitzung beendet");
                self.close("Die Sitzung wurde beendet.", false);
                if let Some(d) = &self.dir {
                    let _ = std::fs::write(d.join("ended"), b"");
                }
                self.ended = true;
                Reply::Ok(String::new())
            }
        })
    }

    /// Everything that happened, for people who have to prove it: administration and commits.
    fn audit_lines(&self) -> Vec<String> {
        let names: HashMap<Uid, String> = all::<Person>(&self.auth.store, "user").into_iter().map(|p| (p.id, p.name)).collect();
        let name = |u: &str| names.get(u).cloned().unwrap_or_else(|| "Host".into());
        let mut out: Vec<(u64, String)> = self
            .auth
            .journal
            .heads
            .iter()
            .filter(|h| h.is_cad() || h.keys.iter().any(|k| !k.starts_with("m/msg/")))
            .map(|h| (h.time, json!({"time": h.time, "seq": h.seq, "rev": h.rev, "who": h.by, "name": name(&h.by), "what": h.label, "keys": h.keys.iter().filter(|k| known(k)).collect::<Vec<_>>()}).to_string()))
            .collect();
        if let Some(t) = self.dir.as_ref().and_then(|d| std::fs::read_to_string(d.join("audit.log")).ok()) {
            out.extend(t.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok().map(|v| (v["time"].as_u64().unwrap_or(0), l.to_string()))));
        }
        out.sort_by_key(|x| x.0);
        out.into_iter().map(|x| x.1).collect()
    }

    fn stats(&self) -> Stats {
        let sh = lock(&self.shared);
        Stats {
            uptime_s: self.started.elapsed().as_secs(),
            seq: self.auth.seq,
            rev: self.auth.rev,
            entities: self.auth.store.len(),
            pending: self.auth.pending(),
            journal_bytes: self.auth.journal.bytes(),
            blob_bytes: 0,
            free_bytes: None,
            memory_bytes: None,
            cpu_percent: self.cpu.2,
            in_bytes_s: self.rate.3,
            out_bytes_s: self.rate.4,
            conflicts: self.conflicts,
            rejected: self.rejected,
            links: sh
                .conns
                .values()
                .map(|c| {
                    let s = c.quic.stats();
                    (c.user.clone(), c.quic.remote_address().to_string(), c.quic.rtt().as_millis() as u32, s.udp_rx.bytes, s.udp_tx.bytes)
                })
                .collect(),
            last_backup: self.last_backup,
            recovered: self.auth.journal.report.clone(),
        }
    }

    /// A copy of the whole session in one file, written in the background.
    fn backup(&mut self, ask: Option<(u64, u64)>) {
        let Some(d) = self.dir.clone() else {
            if let Some((c, r)) = ask {
                lock(&self.shared).send(c, &Down::Reply { req: r, r: Reply::Error("Diese Sitzung wird nicht gespeichert.".into()) });
            }
            return;
        };
        let a = self.archive();
        let (blobs, tx) = (self.auth.blobs.clone(), self.tx.clone());
        let _ = std::thread::Builder::new().name("collab-backup".into()).spawn(move || {
            let dir = d.join("backups");
            let p = dir.join(format!("{}.swsession", stamp(now_ms()).replace([':', ' '], "-")));
            let r = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| a.pack(&blobs)).and_then(|b| auth::write_private(&p, &b)).map(|_| p);
            // the last ones stay
            let mut l: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "swsession")).collect();
            l.sort();
            for old in l.iter().rev().skip(KEEP_BACKUPS) {
                let _ = std::fs::remove_file(old);
            }
            if let Some((c, req)) = ask {
                let _ = tx.send(In::Answer(c, req, match &r {
                    Ok(p) => Reply::Ok(p.display().to_string()),
                    Err(e) => Reply::Error(e.clone()),
                }));
            }
            let _ = tx.send(In::Backup(r));
        });
    }

    fn archive(&self) -> Archive {
        Archive {
            id: self.id.clone(),
            seq: self.auth.seq,
            sum: self.auth.store.sum(),
            journal: self.dir.as_ref().and_then(|d| std::fs::read(d.join("journal.log")).ok()).unwrap_or_default(),
            snaps: self.dir.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).filter_map(|e| Some((e.file_name().into_string().ok().filter(|n| n.starts_with("snap-") && n.ends_with(".bin"))?, std::fs::read(e.path()).ok()?))).collect(),
            audit: self.dir.as_ref().and_then(|d| std::fs::read(d.join("audit.log")).ok()).unwrap_or_default(),
            auth: lock(&self.table).clone(),
            blobs: vec![],
        }
    }

    // ------------------------------------------------------------ another host

    fn start_handover(&mut self, by: &str, to: &str) -> Result<(), String> {
        if self.handover.is_some() {
            return Err("Es läuft schon eine Übergabe.".into());
        }
        if self.dir.is_none() {
            return Err("Diese Sitzung wird nicht gespeichert und lässt sich nicht übergeben.".into());
        }
        if roles::role_of(&self.auth.store, by).is_none_or(|r| r.id != roles::HOST) {
            return Err("Nur der Host kann die Sitzung übergeben.".into());
        }
        let me = lock(&self.shared).conns.values().any(|c| c.user == to && c.live);
        if !me || to == by {
            return Err("Der neue Host muss verbunden sein.".into());
        }
        if self.auth.busy() {
            return Err("Es werden noch Änderungen geprüft: bitte gleich noch einmal versuchen.".into());
        }
        self.auth.freeze(true);
        // everything up to here is in the archive; nothing more is accepted
        let r = self.auth.journal.snapshot(&self.auth.store, self.auth.seq, self.auth.rev).and_then(|_| self.archive().pack(&self.auth.blobs)).and_then(|b| self.auth.blobs.put(&b));
        let archive = match r {
            Ok(h) => h,
            Err(e) => {
                self.auth.freeze(false);
                return Err(e);
            }
        };
        lock(&self.grants).entry(archive.clone()).or_default().insert(to.into());
        self.handover = Some(Handover { to: to.into(), until: Instant::now() + Duration::from_secs(120), seq: self.auth.seq, sum: self.auth.store.sum(), archive: archive.clone() });
        self.note(by, &format!("übergibt die Sitzung an {to}"));
        lock(&self.shared).to_user(to, &Down::TakeOver { archive });
        Ok(())
    }

    fn abort_handover(&mut self, why: &str) {
        if self.handover.take().is_some() {
            self.auth.freeze(false);
            self.note("", &format!("Übergabe abgebrochen: {why}"));
            let sh = lock(&self.shared);
            for (i, _) in sh.conns.iter().filter(|c| c.1.live) {
                sh.send(*i, &Down::Notice { text: format!("Die Übergabe wurde abgebrochen: {why} Die Sitzung läuft hier weiter."), key: None });
            }
        }
    }

    /// The new host runs: only when it holds exactly this state does everybody move there.
    fn taken(&mut self, user: &str, addrs: Vec<String>, print: Vec<u8>, seq: u64, sum: Sum) {
        let Some(h) = self.handover.as_ref().filter(|h| h.to == user) else { return };
        if (seq, sum) != (h.seq, h.sum) || addrs.is_empty() || print.len() != 32 {
            return self.abort_handover("Der Stand beim neuen Host stimmt nicht überein.");
        }
        let _ = &h.archive;
        self.note(user, "hat die Sitzung übernommen");
        let sh = lock(&self.shared);
        for id in sh.conns.keys() {
            sh.send(*id, &Down::Moved { addrs: addrs.clone(), print: print.clone(), host: user.into() });
        }
        drop(sh);
        if let Some(d) = &self.dir {
            let _ = std::fs::write(d.join("moved"), addrs.join("\n"));
        }
        self.ended = true;
    }
}

/// Bytes a value has on the wire, roughly.
fn weight(v: &serde_json::Value) -> usize {
    use serde_json::Value::*;
    match v {
        Null | Bool(_) => 1,
        Number(_) => 9,
        String(s) => s.len() + 3,
        Array(a) => 3 + a.iter().map(weight).sum::<usize>(),
        Object(o) => 3 + o.iter().map(|(k, v)| k.len() + 1 + weight(v)).sum::<usize>(),
    }
}

/// Keys whose name alone tells nothing private.
fn known(key: &str) -> bool {
    !(key.starts_with("m/msg/") || key.starts_with("m/chan/dm."))
}

/// A session in one piece: backup and handing over.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Archive {
    pub id: Uid,
    pub seq: u64,
    pub sum: Sum,
    journal: Vec<u8>,
    snaps: Vec<(String, Vec<u8>)>,
    audit: Vec<u8>,
    auth: Table,
    blobs: Vec<Vec<u8>>,
}

impl Archive {
    fn pack(mut self, blobs: &Blobs) -> Result<Vec<u8>, String> {
        self.auth.key.clear();
        self.auth.cert.clear();
        for h in blobs.list() {
            self.blobs.push(blobs.get(&h)?);
        }
        super::journal::seal(&self)
    }
    /// Unpacks into a new folder of `root` and checks it completely.
    pub fn restore(b: &[u8], root: &Path) -> Result<(PathBuf, Uid), String> {
        let a: Archive = super::journal::unseal(b)?;
        if a.id.len() != 26 || !a.id.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err("Die Sicherung ist beschädigt.".into());
        }
        let dir = root.join(&a.id);
        if dir.exists() {
            // the one that is there is kept, not overwritten
            std::fs::rename(&dir, root.join(format!("{}.{}", a.id, now_ms()))).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let w = |n: &str, b: &[u8]| auth::write_private(&dir.join(n), b);
        w("journal.log", &a.journal)?;
        for (n, b) in &a.snaps {
            if n.strip_prefix("snap-").and_then(|n| n.strip_suffix(".bin")).is_none_or(|n| n.parse::<u64>().is_err()) {
                return Err("Die Sicherung ist beschädigt.".into());
            }
            w(n, b)?;
        }
        w("audit.log", &a.audit)?;
        let mut t = a.auth;
        t.renew()?;
        t.save(&dir.join("auth.bin"))?;
        let bl = Blobs::new(&dir.join("blobs"))?;
        for b in &a.blobs {
            bl.put(b)?;
        }
        let x = Authority::open(&dir)?;
        if (x.seq, x.store.sum()) != (a.seq, a.sum) {
            return Err("Der wiederhergestellte Stand stimmt nicht mit der Sicherung überein.".into());
        }
        Ok((dir, a.id))
    }
}

/// Commit and checksum an archive stands for.
pub fn archive_state(b: &[u8]) -> Result<(u64, Sum), String> {
    let a: Archive = super::journal::unseal(b)?;
    Ok((a.seq, a.sum))
}

/// The certificate of this computer as a host: the same for all its sessions.
pub fn host_table() -> Result<Table, String> {
    let p = super::home().ok_or("Kein Ordner für Sitzungen.")?.join("host.bin");
    if p.is_file() {
        if let Ok(t) = Table::load(&p) {
            return Ok(t);
        }
    }
    let t = Table::new()?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    t.save(&p)?;
    Ok(t)
}

/// Who hosts the session kept in `dir`.
pub fn host_of(dir: &Path) -> Result<Uid, String> {
    let (_, s, ..) = super::journal::Journal::peek(dir)?;
    all::<Person>(&s, "user").into_iter().find(|p| p.role == roles::HOST).map(|p| p.id).ok_or_else(|| "Der Sitzung fehlt der Host.".into())
}

/// A hosted session on this computer.
#[derive(Clone, Debug)]
pub struct Saved {
    pub dir: PathBuf,
    pub id: Uid,
    pub name: String,
    pub project: String,
    pub seq: u64,
    /// last change
    pub time: u64,
    /// ended on purpose (and not by a crash)
    pub ended: bool,
}

/// The sessions kept in `root`, newest first. Reads each of them; not for the window's thread.
pub fn saved(root: &Path) -> Vec<Saved> {
    let mut l: Vec<Saved> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("journal.log").is_file())
        .filter_map(|e| {
            let dir = e.path();
            let id = dir.file_name()?.to_str()?.to_string();
            if id.contains('.') {
                return None;
            }
            let (j, s, seq, _) = super::journal::Journal::peek(&dir).ok()?;
            let ses: Session = s.get(SESSION).and_then(|e| roles::read(&e.val))?;
            let project = super::project::root_doc(&s).and_then(|d| super::project::doc_name(&s, &d)).unwrap_or_default();
            Some(Saved { ended: dir.join("ended").is_file(), time: j.heads.last().map_or(0, |h| h.time), dir, id, name: ses.name, project, seq })
        })
        .collect();
    l.sort_by_key(|s| std::cmp::Reverse(s.time));
    l
}

pub fn stamp(ms: u64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms as i64).single().map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
}

#[cfg(unix)]
fn cpu_seconds() -> Option<f64> {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: getrusage only writes the structure it is given
    (unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) } == 0).then(|| (u.ru_utime.tv_sec + u.ru_stime.tv_sec) as f64 + (u.ru_utime.tv_usec + u.ru_stime.tv_usec) as f64 * 1e-6)
}
#[cfg(not(unix))]
fn cpu_seconds() -> Option<f64> {
    None
}

/// Memory this program uses now, with what the system has compressed or swapped out.
#[cfg(target_os = "macos")]
pub fn memory() -> Option<u64> {
    let mut i: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: the structure has the layout that belongs to the version asked for
    let r = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, (&raw mut i).cast()) };
    (r == 0).then_some(i.ri_phys_footprint)
}
#[cfg(all(unix, not(target_os = "macos")))]
pub fn memory() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/statm").ok()?;
    s.split_whitespace().nth(1)?.parse::<u64>().ok().map(|p| p * 4096)
}
#[cfg(not(unix))]
pub fn memory() -> Option<u64> {
    None
}

#[cfg(unix)]
fn free_space(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a terminated string and statvfs only writes the structure it is given
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
}
#[cfg(not(unix))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

// ---------------------------------------------------------------- the endpoint

/// How a new session is set up.
#[derive(Clone, Debug)]
pub struct Setup {
    pub session: Session,
    pub host: Person,
    pub password: Option<String>,
    /// keep it on the disk (off only for tests and tries)
    pub keep: Option<PathBuf>,
}

type Sessions = Arc<Mutex<HashMap<Uid, Arc<Handle>>>>;

/// A running host.
pub struct Server {
    sessions: Sessions,
    pub addr: SocketAddr,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    announce: Option<super::discovery::Announcer>,
    public: bool,
}

fn quic_config() -> quinn::TransportConfig {
    let mut t = quinn::TransportConfig::default();
    t.max_idle_timeout(Some(Duration::from_secs(12).try_into().unwrap()));
    t.keep_alive_interval(Some(Duration::from_secs(3)));
    t.max_concurrent_bidi_streams(8u32.into());
    t.max_concurrent_uni_streams(0u32.into());
    t.datagram_receive_buffer_size(Some(1 << 20));
    t.datagram_send_buffer_size(256 << 10);
    t.stream_receive_window((8u32 << 20).into());
    t.receive_window((32u32 << 20).into());
    t.send_window(32 << 20);
    t
}

fn endpoint(o: &Options, t: &Table) -> Result<quinn::Endpoint, String> {
    let provider = super::proto::provider();
    let mut c = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![t.cert.clone().into()], rustls::pki_types::PrivateKeyDer::Pkcs8(t.key.clone().into()))
        .map_err(|e| e.to_string())?;
    c.alpn_protocols = vec![ALPN.to_vec()];
    // no early data: it could be replayed
    c.max_early_data_size = 0;
    let c = quinn::crypto::rustls::QuicServerConfig::try_from(c).map_err(|e| e.to_string())?;
    let mut c = quinn::ServerConfig::with_crypto(Arc::new(c));
    c.transport_config(Arc::new(quic_config()));
    c.max_incoming(256);
    quinn::Endpoint::server(c, SocketAddr::new(o.bind, o.port)).map_err(|e| if e.kind() == std::io::ErrorKind::AddrInUse { format!("Der Port {} wird schon verwendet.", o.port) } else { format!("Der Port {} lässt sich nicht öffnen: {e}", o.port) })
}

impl Server {
    /// Starts listening. All sessions of one host share its certificate (`id_dir` keeps it).
    pub fn start(o: Options, table: &Table) -> Result<Server, String> {
        let sessions: Sessions = Default::default();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (ready, up) = channel();
        let (s2, o2, t2) = (sessions.clone(), o.clone(), table.clone());
        let thread = std::thread::Builder::new()
            .name("collab-net".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(r) => r,
                    Err(e) => return drop(ready.send(Err(e.to_string()))),
                };
                rt.block_on(async move {
                    match endpoint(&o2, &t2) {
                        Ok(ep) => {
                            let _ = ready.send(ep.local_addr().map_err(|e| e.to_string()));
                            tokio::select! {
                                _ = accept(ep.clone(), s2.clone(), o2.public) => {}
                                _ = relay(s2) => {}
                                _ = stopped => {}
                            }
                            // goodbyes are still on their way
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            ep.close(0u32.into(), b"");
                            let _ = tokio::time::timeout(Duration::from_secs(1), ep.wait_idle()).await;
                        }
                        Err(e) => drop(ready.send(Err(e))),
                    }
                });
            })
            .map_err(|e| e.to_string())?;
        let addr = up.recv().map_err(|_| "Der Server ist nicht gestartet.".to_string())??;
        let announce = if o.announce { super::discovery::Announcer::new().ok() } else { None };
        Ok(Server { sessions, addr, stop: Some(stop), thread: Some(thread), announce, public: o.public })
    }

    /// Hosts a project as a new session; returns its id and the host's own token.
    pub fn open(&mut self, p: &super::project::Project, setup: Setup, mut table: Table) -> Result<(Uid, String), String> {
        let id = new_uid();
        let dir = setup.keep.as_ref().map(|k| k.join(&id));
        let auth = Authority::create(p, setup.session, setup.host.clone(), dir.clone())?;
        table.set_password(setup.password.as_deref());
        let token = table.token(&setup.host.id, now_ms());
        self.run(id.clone(), auth, dir, table)?;
        Ok((id, token))
    }

    /// Goes on with a saved session. `host`: the person who hosts it now gets a fresh token.
    pub fn resume(&mut self, dir: &Path, cert: &Table, host: Option<&str>) -> Result<(Uid, Option<String>), String> {
        let id = dir.file_name().and_then(|n| n.to_str()).ok_or("Ungültiger Ordner.")?.to_string();
        let mut table = Table::load(&dir.join("auth.bin"))?;
        (table.cert, table.key) = (cert.cert.clone(), cert.key.clone());
        let mut auth = Authority::open(dir)?;
        let _ = std::fs::remove_file(dir.join("ended"));
        let mut token = None;
        if let Some(h) = host {
            let now = one::<Person>(&auth.store, "user", h).ok_or("Der Host gehört nicht zu dieser Sitzung.")?;
            let took = now.role != roles::HOST;
            if took {
                // taking over: the one before becomes administrator
                let mut l = vec![];
                for mut p in all::<Person>(&auth.store, "user").into_iter().filter(|p| p.role == roles::HOST || p.id == h) {
                    p.role = if p.id == h { roles::HOST } else { "admin" }.into();
                    l.push((format!("m/user/{}", p.id), Some(json!(p))));
                }
                if let Some(mut s) = auth.session() {
                    s.host = h.into();
                    l.push((SESSION.into(), Some(json!(s))));
                }
                auth.system("Host übergeben", l);
            }
            // whoever takes over is connected with a token already, and goes on using it
            if !(took && table.knows(h)) {
                token = Some(table.token(h, now_ms()));
            }
        }
        self.run(id.clone(), auth, Some(dir.into()), table)?;
        Ok((id, token))
    }

    fn run(&mut self, id: Uid, auth: Authority, dir: Option<PathBuf>, table: Table) -> Result<(), String> {
        if lock(&self.sessions).contains_key(&id) {
            return Err("Diese Sitzung läuft schon.".into());
        }
        let (tx, rx) = channel();
        let shared: Arc<Mutex<Shared>> = Default::default();
        let info = Arc::new(Mutex::new(Info { id: id.clone(), name: String::new(), project: String::new(), people: 0, max: 0, password: false, approval: false }));
        let table = Arc::new(Mutex::new(table));
        let blobs = auth.blobs.clone();
        let grants: Arc<Mutex<HashMap<String, HashSet<Uid>>>> = Default::default();
        let audit = dir.as_ref().and_then(|d| std::fs::OpenOptions::new().create(true).append(true).open(d.join("audit.log")).ok());
        let mut core = Core {
            auth,
            id: id.clone(),
            dir: dir.clone(),
            table: table.clone(),
            shared: shared.clone(),
            info: info.clone(),
            grants: grants.clone(),
            tx: tx.clone(),
            validator: Default::default(),
            log: VecDeque::new(),
            audit,
            started: Instant::now(),
            limits: HashMap::new(),
            rejected: 0,
            conflicts: 0,
            last_backup: None,
            last_checkpoint: Instant::now(),
            rate: (Instant::now(), 0, 0, 0, 0),
            cpu: (Instant::now(), cpu_seconds().unwrap_or(0.0), 0.0),
            handover: None,
            port: self.addr.port(),
            ended: false,
            differs: HashSet::new(),
        };
        core.save_table();
        let rep = core.auth.journal.report.clone();
        core.say(format!("Sitzung gestartet bei Änderung {} auf Port {}", core.auth.seq, self.addr.port()));
        rep.iter().for_each(|r| core.say(r));
        core.publish();
        if let Some(a) = &self.announce {
            a.add(&lock(&info), self.addr.port(), &hex(&lock(&table).print()));
        }
        let thread = std::thread::Builder::new().name("collab-core".into()).stack_size(64 << 20).spawn(move || core.run(rx)).map_err(|e| e.to_string())?;
        lock(&self.sessions).insert(id, Arc::new(Handle { tx, shared, auth: table, blobs, info, dir, thread: Some(thread), grants }));
        Ok(())
    }

    /// Where others reach this host.
    pub fn addresses(&self) -> Vec<String> {
        if self.addr.ip().is_unspecified() { reachable(self.addr.port()) } else { vec![self.addr.to_string()] }
    }
    pub fn ids(&self) -> Vec<Uid> {
        lock(&self.sessions).keys().cloned().collect()
    }
    pub fn is_public(&self) -> bool {
        self.public
    }
    /// The blob store of a session, so the hosting program does not fetch its own data.
    pub fn blobs(&self, id: &str) -> Option<Arc<Blobs>> {
        lock(&self.sessions).get(id).map(|h| h.blobs.clone())
    }
    pub fn dir(&self, id: &str) -> Option<PathBuf> {
        lock(&self.sessions).get(id).and_then(|h| h.dir.clone())
    }
    /// Whether the session still runs (it ends by command or after handing over).
    pub fn running(&self, id: &str) -> bool {
        lock(&self.sessions).get(id).is_some_and(|h| h.thread.as_ref().is_some_and(|t| !t.is_finished()))
    }
    /// Runs something on the session's thread and waits for the answer.
    pub fn with<T: Send + 'static>(&self, id: &str, f: impl FnOnce(&mut Core) -> T + Send + 'static) -> Option<T> {
        let tx = lock(&self.sessions).get(id)?.tx.clone();
        let (a, b) = channel();
        tx.send(In::Do(Box::new(move |c| {
            let _ = a.send(f(c));
        })))
        .ok()?;
        b.recv_timeout(Duration::from_secs(20)).ok()
    }
    /// Ends a session cleanly: everything accepted is on the disk afterwards.
    pub fn stop(&mut self, id: &str) {
        if let Some(a) = &self.announce {
            a.remove(id);
        }
        let Some(h) = lock(&self.sessions).remove(id) else { return };
        let (a, b) = channel();
        if h.tx.send(In::Stop(a)).is_ok() {
            let _ = b.recv_timeout(Duration::from_secs(20));
        }
        if let Some(mut h) = Arc::into_inner(h) {
            if let Some(t) = h.thread.take() {
                let _ = t.join();
            }
        }
    }
    /// For tests: everything stops at once, as when the program is killed.
    pub fn kill(mut self) {
        for (_, h) in lock(&self.sessions).drain() {
            let _ = h.tx.send(In::Do(Box::new(|c| c.ended = true)));
            if let Some(t) = Arc::into_inner(h).and_then(|mut h| h.thread.take()) {
                let _ = t.join();
            }
        }
        self.stop.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        for id in self.ids() {
            self.stop(&id);
        }
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Connections from one address at the same time.
const PER_IP: usize = 40;

async fn accept(ep: quinn::Endpoint, sessions: Sessions, public: bool) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let per: Arc<Mutex<HashMap<IpAddr, usize>>> = Default::default();
    while let Some(inc) = ep.accept().await {
        let ip = inc.remote_address().ip();
        if !public && !local_addr(ip) {
            inc.ignore();
            continue;
        }
        // proves that the address is not made up before anything is kept for it
        if !inc.remote_address_validated() && per_ip(&per, ip) > PER_IP / 2 {
            let _ = inc.retry();
            continue;
        }
        if per_ip(&per, ip) >= PER_IP {
            inc.refuse();
            continue;
        }
        *lock(&per).entry(ip).or_default() += 1;
        let (s, per) = (sessions.clone(), per.clone());
        let id = NEXT.fetch_add(1, Relaxed);
        tokio::spawn(async move {
            if let Ok(Ok(c)) = tokio::time::timeout(Duration::from_secs(10), async { inc.accept().map_err(|e| e.to_string())?.await.map_err(|e| e.to_string()) }).await {
                if let Err(e) = talk(id, c.clone(), s).await {
                    c.close(1u32.into(), e.as_bytes());
                }
            }
            let mut p = lock(&per);
            if let Some(n) = p.get_mut(&ip) {
                *n -= 1;
                if *n == 0 {
                    p.remove(&ip);
                }
            }
        });
    }
}

fn per_ip(p: &Mutex<HashMap<IpAddr, usize>>, ip: IpAddr) -> usize {
    lock(p).get(&ip).copied().unwrap_or(0)
}

pub async fn read_frame<T: serde::de::DeserializeOwned>(r: &mut quinn::RecvStream, max: usize, unpacked: usize) -> Result<(T, usize), String> {
    let mut h = [0u8; 4];
    r.read_exact(&mut h).await.map_err(|e| e.to_string())?;
    let (n, z) = frame_len(h, max)?;
    let mut b = vec![0; n];
    r.read_exact(&mut b).await.map_err(|e| e.to_string())?;
    Ok((unframe(&b, z, unpacked)?, n + 4))
}

async fn say<T: serde::Serialize>(w: &mut quinn::SendStream, m: &T) -> Result<(), String> {
    w.write_all(&frame(m)?).await.map_err(|e| e.to_string())
}

/// One connection from the first message to its end.
async fn talk(id: u64, c: quinn::Connection, sessions: Sessions) -> Result<(), String> {
    let ip = c.remote_address().ip();
    let wait = Duration::from_secs(20);
    let late = |_| "Zeitüberschreitung bei der Anmeldung".to_string();
    let (mut w, mut r) = tokio::time::timeout(wait, c.accept_bi()).await.map_err(late)?.map_err(|e| e.to_string())?;
    w.set_priority(10).ok();
    let hello: Hello = tokio::time::timeout(wait, read_frame(&mut r, SMALL, SMALL)).await.map_err(late)??.0;
    let list = || -> Vec<Info> { lock(&sessions).values().map(|h| lock(&h.info).clone()).collect() };
    macro_rules! no {
        ($e:expr) => {{
            say(&mut w, &Welcome::No($e)).await?;
            let _ = w.finish();
            let _ = tokio::time::timeout(Duration::from_secs(3), w.stopped()).await;
            return Ok(());
        }};
    }
    let h: Arc<Handle> = match hello {
        Hello::List { .. } => {
            say(&mut w, &Welcome::Sessions(list())).await?;
            let _ = w.finish();
            let _ = tokio::time::timeout(Duration::from_secs(3), w.stopped()).await;
            return Ok(());
        }
        Hello::Client { proto, kernel, docs, caps, session, app } => {
            let Some(v) = common(proto) else { no!(format!("Der Host spricht eine andere Protokollversion ({PROTO_MIN}–{PROTO}); bitte überall dieselbe Version von SolidWork verwenden (hier {}).", env!("CARGO_PKG_VERSION"))) };
            if kernel != KERNEL || docs != DOCS {
                no!(format!("Der Host verwendet SolidWork {}, du {app}. Geometriekern oder Dateiformat passen nicht zusammen: bitte überall dieselbe Version verwenden.", env!("CARGO_PKG_VERSION")));
            }
            let h = {
                let s = lock(&sessions);
                match &session {
                    Some(i) => s.get(i).cloned(),
                    None if s.len() == 1 => s.values().next().cloned(),
                    None => None,
                }
            };
            let Some(h) = h else {
                if session.is_none() {
                    say(&mut w, &Welcome::Sessions(list())).await?;
                    let _ = w.finish();
                    let _ = tokio::time::timeout(Duration::from_secs(3), w.stopped()).await;
                    return Ok(());
                }
                no!("Diese Sitzung läuft hier nicht mehr.".to_string())
            };
            let info = lock(&h.info).clone();
            say(&mut w, &Welcome::Session { proto: v, info, caps: CAPS.iter().filter(|c| caps.iter().any(|x| x == *c)).map(|c| c.to_string()).collect(), app: env!("CARGO_PKG_VERSION").into() }).await?;
            h
        }
        _ => return Err("Unerwartete Nachricht".into()),
    };
    // who are you?
    let left = lock(&h.auth).blocked(ip, now_ms());
    if left > 0 {
        no!(format!("Zu viele Fehlversuche: bitte {} Sekunden warten.", left.div_ceil(1000)));
    }
    let login: Hello = tokio::time::timeout(wait, read_frame(&mut r, SMALL, SMALL)).await.map_err(late)??.0;
    let Hello::Login { method, id: name, nonce } = login else { return Err("Unerwartete Nachricht".into()) };
    if name.len() > 64 || nonce.len() > 64 {
        return Err("Unerwartete Nachricht".into());
    }
    let entry = if method == Method::Open {
        if lock(&h.auth).has_password() {
            no!("Diese Sitzung ist durch ein Passwort geschützt.".to_string());
        }
        Entry::New { role: None, direct: false }
    } else {
        let ch: Challenge = lock(&h.auth).challenge(method, &name, now_ms());
        say(&mut w, &Welcome::Challenge(ch.clone())).await?;
        let Hello::Proof(p) = tokio::time::timeout(wait, read_frame(&mut r, SMALL, SMALL)).await.map_err(late)??.0 else { return Err("Unerwartete Nachricht".into()) };
        let bind = binding(&c)?;
        let v = lock(&h.auth).verify(ip, method, &name, &nonce, &ch, &bind, &p, now_ms());
        match v {
            Ok((e, sig)) => {
                say(&mut w, &Welcome::Proven(sig)).await?;
                e
            }
            Err(e) => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                no!(e)
            }
        }
    };
    let hello = if matches!(entry, Entry::Person(_)) { Hello::List { proto: (1, 1) } } else { tokio::time::timeout(wait, read_frame::<Hello>(&mut r, SMALL, SMALL)).await.map_err(late)??.0 };
    let (out, mut rx) = tmpsc::unbounded_channel::<Bytes>();
    let queued = Arc::new(AtomicUsize::new(0));
    let (answer, got) = tokio::sync::oneshot::channel();
    h.tx.send(In::Login { conn: id, entry, hello, quic: c.clone(), out, queued: queued.clone(), answer }).map_err(|_| "Die Sitzung ist beendet.")?;
    let user = match got.await.map_err(|_| "Die Sitzung ist beendet.")? {
        Ok((user, token, waiting)) => {
            say(&mut w, &Welcome::In { user: user.clone(), token, waiting }).await?;
            user
        }
        Err(e) => no!(e),
    };
    // from here on: messages out, messages in, large objects and datagrams side by side
    let (tx, shared) = (h.tx.clone(), h.shared.clone());
    let writer = {
        let c = c.clone();
        async move {
            while let Some(b) = rx.recv().await {
                let n = b.len();
                if w.write_chunk(b).await.is_err() {
                    break;
                }
                queued.fetch_sub(n, Relaxed);
            }
            let _ = w.finish();
            let _ = tokio::time::timeout(Duration::from_secs(2), w.stopped()).await;
            c.close(0u32.into(), b"");
        }
    };
    let reader = {
        let (tx, shared) = (tx.clone(), shared.clone());
        async move {
            let mut b = Bucket::new();
            loop {
                match read_frame::<Up>(&mut r, LARGE, UNPACKED).await {
                    Ok((m, n)) => {
                        lock(&shared).in_bytes.fetch_add(n as u64, Relaxed);
                        // too much too fast: read slower instead of dropping work
                        while !b.take(1.0, n as f64) {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                        if tx.send(In::Msg(id, Box::new(m))).is_err() {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        }
    };
    let blobs = {
        let (c, h, user) = (c.clone(), h.clone(), user.clone());
        async move {
            let busy = Arc::new(tokio::sync::Semaphore::new(4));
            while let Ok((w, r)) = c.accept_bi().await {
                let Ok(p) = busy.clone().acquire_owned().await else { return };
                let (h, user) = (h.clone(), user.clone());
                tokio::spawn(async move {
                    let _ = blob_stream(w, r, &h, &user).await;
                    drop(p);
                });
            }
        }
    };
    let speech = {
        let (c, shared) = (c.clone(), shared.clone());
        async move {
            let mut b = Bucket { n: 200.0, bytes: 1e6, at: Instant::now() };
            while let Ok(d) = c.read_datagram().await {
                // 50 packets a second and some reserve
                if !b.take(1.0, d.len() as f64) {
                    continue;
                }
                match d.first() {
                    Some(&DG_VOICE) => pass_speech(&shared, id, &d),
                    Some(&DG_PRESENCE) => {
                        if let Ok(p) = unframe::<Presence>(&d[1..], false, SMALL) {
                            if let Some(c) = lock(&shared).conns.get_mut(&id) {
                                c.presence = Some(p);
                                c.presence_n += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    };
    tokio::select! {
        _ = writer => {}
        _ = reader => {}
        _ = blobs => {}
        _ = speech => {}
        _ = c.closed() => {}
    }
    let _ = tx.send(In::Gone(id));
    Ok(())
}

/// Ties the login to this very TLS connection.
pub fn binding(c: &quinn::Connection) -> Result<[u8; 32], String> {
    let mut b = [0; 32];
    c.export_keying_material(&mut b, b"EXPORTER-Channel-Binding", b"").map_err(|_| "Keine sichere Verbindung.".to_string())?;
    Ok(b)
}

/// Speech goes unopened to everybody in the same channel.
fn pass_speech(shared: &Mutex<Shared>, from: u64, d: &Bytes) {
    let sh = lock(shared);
    let (Some(me), Some(p)) = (sh.conns.get(&from), Speech::read(d)) else { return };
    let Some(ch) = me.voice.as_ref().filter(|_| me.live && !me.muted && !me.gagged) else { return };
    let b = Bytes::from(Speech { who: me.num, ..p }.pack());
    sh.in_bytes.fetch_add(d.len() as u64, Relaxed);
    for (_, c) in sh.conns.iter().filter(|(i, c)| **i != from && c.live && !c.deaf && c.voice.as_ref() == Some(ch)) {
        if c.quic.send_datagram(b.clone()).is_ok() {
            sh.out_bytes.fetch_add(b.len() as u64, Relaxed);
        }
    }
}

/// Fifteen times a second everybody gets the newest pointers and cameras of the others.
async fn relay(sessions: Sessions) {
    let mut t = tokio::time::interval(Duration::from_millis(66));
    t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        t.tick().await;
        let list: Vec<Arc<Handle>> = lock(&sessions).values().cloned().collect();
        for h in list {
            let mut sh = lock(&h.shared);
            let now: Vec<(u16, u64, Vec<u8>)> = sh.conns.values().filter(|c| c.live).filter_map(|c| c.presence.as_ref().map(|p| (c.num, c.presence_n, super::journal::pack(&(c.num, p)).unwrap_or_default()))).collect();
            let mut sent = 0;
            for c in sh.conns.values_mut().filter(|c| c.live && c.presence_ok) {
                for (num, n, b) in &now {
                    if *num == c.num || c.sent.get(num) == Some(n) {
                        continue;
                    }
                    let mut d = vec![DG_PRESENCE];
                    d.extend(b);
                    let max = c.quic.max_datagram_size().unwrap_or(0);
                    if d.len() <= max {
                        // no room now: the next round carries something newer anyway
                        if c.quic.datagram_send_buffer_space() > d.len() && c.quic.send_datagram(d.into()).is_ok() {
                            c.sent.insert(*num, *n);
                            sent += b.len() as u64;
                        }
                    } else if let Ok((k, p)) = super::journal::unpack::<(u16, Presence)>(b) {
                        // too large for a datagram: with the messages
                        if let Ok(f) = frame(&Down::Presence(vec![(k, p)])) {
                            if c.queued.load(Relaxed) < 1 << 20 {
                                c.queued.fetch_add(f.len(), Relaxed);
                                sent += f.len() as u64;
                                let _ = c.out.send(f.into());
                            }
                            c.sent.insert(*num, *n);
                        }
                    }
                }
            }
            sh.out_bytes.fetch_add(sent, Relaxed);
        }
    }
}

/// Sends or takes one large object; after an interruption it goes on where it stopped.
async fn blob_stream(mut w: quinn::SendStream, mut r: quinn::RecvStream, h: &Handle, user: &str) -> Result<(), String> {
    w.set_priority(-10).ok();
    let head: Blob = tokio::time::timeout(Duration::from_secs(20), read_frame(&mut r, SMALL, SMALL)).await.map_err(|_| "zu langsam")??.0;
    macro_rules! no {
        ($e:expr) => {{
            say(&mut w, &Blob::No($e.into())).await?;
            let _ = w.finish();
            return Ok(());
        }};
    }
    match head {
        Blob::Put { hash, size, packed } => {
            if !super::journal::is_hash(&hash) || size > MAX_BLOB || packed > MAX_BLOB {
                no!("Die Datei ist zu groß.");
            }
            if h.blobs.has(&hash) {
                say(&mut w, &Blob::Done).await?;
                let _ = w.finish();
                return Ok(());
            }
            // each person's unfinished part is his own
            let p = h.blobs.part(&hash, user);
            let have = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0).min(packed);
            say(&mut w, &Blob::At(have)).await?;
            let r2 = receive(&mut r, &p, have, packed).await;
            if r2.is_err() {
                return r2;
            }
            match h.blobs.adopt(&p, &hash) {
                Ok(()) => say(&mut w, &Blob::Done).await?,
                Err(e) => no!(e),
            }
        }
        Blob::Get { hash, from } => {
            let may = {
                let g = lock(&h.grants).get(&hash).is_some_and(|u| u.contains(user));
                g || may_fetch(h, user, &hash).await
            };
            if !may {
                no!("Diese Daten sind nicht für dich.");
            }
            let (Some(p), Ok(size)) = (h.blobs.file(&hash), h.blobs.get(&hash).map(|b| b.len() as u64)) else { no!("Die Daten fehlen beim Host.") };
            let packed = std::fs::metadata(&p).map_err(|e| e.to_string())?.len();
            say(&mut w, &Blob::Here { size, packed }).await?;
            send_file(&mut w, &p, from.min(packed)).await?;
        }
        _ => return Err("Unerwartete Nachricht".into()),
    }
    let _ = w.finish();
    Ok(())
}

pub async fn receive(r: &mut quinn::RecvStream, p: &Path, have: u64, packed: u64) -> Result<(), String> {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).map_err(|e| e.to_string())?;
    let mut n = have;
    while n < packed {
        let Some(c) = tokio::time::timeout(Duration::from_secs(30), r.read_chunk(256 << 10, true)).await.map_err(|_| "Die Übertragung steht.")?.map_err(|e| e.to_string())? else { return Err("Die Übertragung wurde unterbrochen.".into()) };
        n += c.bytes.len() as u64;
        if n > packed {
            return Err("Unerwartete Daten".into());
        }
        f.write_all(&c.bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub async fn send_file(w: &mut quinn::SendStream, p: &Path, from: u64) -> Result<(), String> {
    use std::io::{Read, Seek};
    let mut f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    f.seek(std::io::SeekFrom::Start(from)).map_err(|e| e.to_string())?;
    let mut b = vec![0; 256 << 10];
    loop {
        let n = f.read(&mut b).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        w.write_all(&b[..n]).await.map_err(|e| e.to_string())?;
    }
}

/// Whether something the person sees refers to the object; asked of the session's thread and
/// remembered until the next change.
async fn may_fetch(h: &Handle, user: &str, hash: &str) -> bool {
    let (a, b) = tokio::sync::oneshot::channel();
    let (u, x) = (user.to_string(), hash.to_string());
    let ok = h.tx.send(In::Do(Box::new(move |c| {
        let s = &c.auth.store;
        let (mut hit, mut secret) = (false, false);
        for (k, e) in s.iter().filter(|(_, e)| super::journal::blobs_in(&e.val).contains(&x)) {
            let seen = matches!(sees(s, &u, k, &e.val), Seen::Yes);
            hit |= seen;
            secret |= !seen;
        }
        // attachments of conversations between others, and the archive for a new host
        secret |= c.handover.as_ref().is_some_and(|h| h.archive == x && h.to != u);
        // objects of earlier revisions: for people nothing is kept from
        let _ = a.send(hit || !secret && !c.hides() && allowed(s, &u, Perm::View, None));
    })));
    let ok = ok.is_ok() && b.await.unwrap_or(false);
    if ok {
        lock(&h.grants).entry(hash.into()).or_default().insert(user.into());
    }
    ok
}

/// Addresses to give to others for a host listening on `port`.
pub fn reachable(port: u16) -> Vec<String> {
    let mut v: Vec<String> = own_addrs().into_iter().map(|a| SocketAddr::new(IpAddr::V4(a), port).to_string()).collect();
    if v.is_empty() {
        v.push(SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port).to_string());
    }
    v
}
