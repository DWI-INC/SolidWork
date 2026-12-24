//! The session this window takes part in: finds out what was changed here, sends it, and brings
//! what the others changed into the open model.

use super::super::assembly::AsmSession;
use super::super::*;
use crate::collab::authority::{Reject, Why};
use crate::collab::client::{Client, Ev, Login, State, Target};
use crate::collab::entity::*;
use crate::collab::journal::{blobs_in, Blobs};
use crate::collab::locks::{Lock, LockKind};
use crate::collab::meta::*;
use crate::collab::project::{self, Edit, Project, Root};
use crate::collab::proto::*;
use crate::collab::replica::{Choice, Draft, Replica};
use crate::collab::roles::{self, Perm};
use crate::collab::server::{Archive, Options, Server, Setup};
use crate::collab::voice::Voice;
use crate::model::drawing::DrawingData;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// An interruption shorter than this is bridged silently: what was changed meanwhile is sent
/// afterwards and checked by the host like any other change. After it, changes are drafts that
/// the person looks at before they go into the project.
pub const GRACE: Duration = Duration::from_secs(15);
/// ids asked for at a time
const BLOCK: usize = 64;

/// Something the person should notice.
#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub kind: MsgKind,
    pub at: Instant,
    pub act: Option<Act>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// shows an entity
    Show(Key),
    View(Box<ViewState>),
    Follow(Uid),
    /// goes into a voice channel
    Talk(String),
    Page(super::Page),
    Chat(String),
    Conflicts,
    /// gives the lock on something to somebody
    HandLock(Key, Uid),
}

/// What is remembered of a session one takes part in, to come back to it.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, Default)]
pub struct Card {
    pub sid: Uid,
    pub me: Uid,
    pub token: String,
    pub name: String,
    pub addrs: Vec<std::net::SocketAddr>,
    pub print: Vec<u8>,
    pub session: String,
    pub project: String,
    pub time: u64,
    /// this computer hosted it
    #[serde(default)]
    pub hosted: bool,
}

pub struct Started {
    pub server: Server,
    pub sid: Uid,
    pub me: Uid,
    pub token: String,
    pub print: Vec<u8>,
    pub project: Option<Project>,
}

pub struct Live {
    pub client: Client,
    pub rep: Replica,
    pub server: Option<Server>,
    pub sid: Uid,
    pub me: Uid,
    pub state: State,
    pub info: Option<Info>,
    pub addr: Option<std::net::SocketAddr>,
    pub print: Vec<u8>,
    dir: Option<PathBuf>,
    pub peers: Vec<Peer>,
    pub presences: HashMap<u16, (Presence, Instant)>,
    pub locks: Vec<Lock>,
    /// refused, offline and recovered work
    pub drafts: Vec<Draft>,
    pub replies: HashMap<u64, Reply>,
    req: u64,
    pub toasts: Vec<Toast>,
    /// who is typing where
    pub typing: HashMap<Uid, (String, Instant)>,
    /// what the window shows, as it was last compared
    shadow: Option<Root>,
    drawings: BTreeMap<Uid, DrawingData>,
    /// entries others changed that the window does not show yet: as it still shows them
    stale: HashMap<Key, Option<Ent>>,
    /// the project was put into the window
    pub opened: bool,
    /// the window shows the project now (and not some other file)
    pub attached: bool,
    touched: Option<String>,
    looked: Instant,
    cost: Duration,
    leases: HashMap<(Uid, bool), VecDeque<(u64, u64)>>,
    asked: HashMap<(Uid, bool), Instant>,
    waiting: Vec<Draft>,
    pub lost: Option<Instant>,
    /// lock of the open editor and when it was renewed
    held: Option<(Key, Instant)>,
    pub voice: Option<Voice>,
    pub talk: Option<String>,
    pub follow: Option<Uid>,
    pub presents: bool,
    pub tool: String,
    sent_presence: Option<Presence>,
    pub cursor: Option<V3>,
    pub active_at: Instant,
    saved: (Instant, u64),
    /// transactions on their way, for the state of an entry
    pub rtt: Option<Duration>,
    job: Option<Receiver<Result<(Started, Vec<String>, u64, Sum), String>>>,
    archive: Option<String>,
    /// last seen message per channel
    pub seen: BTreeMap<String, u64>,
    pub over: Option<String>,
    /// the kernel here gave another result than the host's: said once per document
    differs: HashSet<Uid>,
    /// remote changes that were taken in, for tests and the diagnosis
    pub taken: u64,
    /// what is not geometry, ready to show
    pub lists: Lists,
    /// activity, oldest first
    pub history: Vec<crate::collab::journal::Head>,
    /// whether approvals still fit, by review and revision
    pub review_cache: std::cell::RefCell<HashMap<(Uid, u64, usize), bool>>,
}

/// Messages, tasks and the like as values, read again only when they change.
#[derive(Default)]
pub struct Lists {
    dirty: HashSet<String>,
    all: bool,
    pub notes: Vec<Note>,
    pub tasks: Vec<Task>,
    pub reviews: Vec<Review>,
    pub versions: Vec<Version>,
    pub branches: Vec<Branch>,
    pub areas: Vec<Area>,
    pub own: Vec<Ownership>,
    pub chans: Vec<Channel>,
    /// by conversation, oldest first
    pub msgs: BTreeMap<String, Vec<crate::collab::meta::Message>>,
    pub pages: Vec<crate::collab::meta::Page>,
    pub reports: Vec<Report>,
    pub views: Vec<Bookmark>,
    pub freezes: Vec<Freeze>,
    pub templates: Vec<Template>,
    pub roles: Vec<Role>,
    pub grants: Vec<Grant>,
}

impl Lists {
    fn mark(&mut self, key: &str) {
        if let Some(k) = key.strip_prefix("m/").and_then(|k| k.split('/').next()) {
            if !self.dirty.contains(k) {
                self.dirty.insert(k.into());
            }
        }
    }
    fn refresh(&mut self, s: &Store) {
        use crate::collab::meta as m;
        if self.dirty.is_empty() && !self.all {
            return;
        }
        let on = |k: &str| self.all || self.dirty.contains(k);
        if on("note") {
            self.notes = roles::all(s, "note");
            self.notes.sort_by_key(|n| n.time);
        }
        if on("task") {
            self.tasks = roles::all(s, "task");
            self.tasks.sort_by_key(|t| t.no);
        }
        if on("review") {
            self.reviews = roles::all(s, "review");
            self.reviews.sort_by_key(|r| std::cmp::Reverse(r.no));
        }
        if on("ver") {
            self.versions = roles::all(s, "ver");
            self.versions.sort_by_key(|v| std::cmp::Reverse((v.seq, v.time)));
        }
        if on("branch") {
            self.branches = roles::all(s, "branch");
            self.branches.sort_by_key(|b| b.time);
        }
        if on("area") {
            self.areas = roles::all(s, "area");
            self.areas.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if on("own") {
            self.own = roles::all(s, "own");
        }
        if on("chan") {
            self.chans = roles::all(s, "chan");
            self.chans.sort_by_key(|c| (ChanKind::ALL.iter().position(|k| *k == c.kind), c.name.clone()));
        }
        if on("msg") {
            self.msgs.clear();
            let mut l: Vec<m::Message> = roles::all(s, "msg");
            l.sort_by(|a, b| (a.time, &a.id).cmp(&(b.time, &b.id)));
            for x in l {
                self.msgs.entry(x.chan.clone()).or_default().push(x);
            }
        }
        if on("page") {
            self.pages = roles::all(s, "page");
            self.pages.sort_by(|a, b| a.title.cmp(&b.title));
        }
        if on("report") {
            self.reports = roles::all(s, "report");
            self.reports.sort_by_key(|r| std::cmp::Reverse(r.time));
        }
        if on("view") {
            self.views = roles::all(s, "view");
            self.views.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if on("freeze") {
            self.freezes = roles::all(s, "freeze");
        }
        if on("tmpl") {
            self.templates = roles::all(s, "tmpl");
        }
        if on("role") {
            self.roles = roles::all(s, "role");
            self.roles.sort_by_key(|r| std::cmp::Reverse(r.rank));
        }
        if on("grant") {
            self.grants = roles::all(s, "grant");
        }
        self.dirty.clear();
        self.all = false;
    }
}

use crate::collab::server::host_table;

fn sessions(kind: &str) -> Option<PathBuf> {
    crate::collab::home().map(|h| h.join(kind))
}

/// Starts hosting; takes a moment for large models, so it runs on a thread of its own.
pub fn host(root: Root, drawings: Vec<DrawingData>, session: Session, me: Person, password: Option<String>, o: Options) -> Receiver<Result<Started, String>> {
    let (tx, rx) = channel();
    let _ = std::thread::Builder::new().name("collab-start".into()).stack_size(64 << 20).spawn(move || {
        let run = || -> Result<Started, String> {
            let p = Project::new(root, drawings);
            let t = host_table()?;
            let mut server = Server::start(o, &t)?;
            let id = me.id.clone();
            let print = t.print().to_vec();
            let (sid, token) = server.open(&p, Setup { session, host: me, password, keep: sessions("sessions") }, t)?;
            Ok(Started { server, sid, me: id, token, print, project: Some(p) })
        };
        let _ = tx.send(run());
    });
    rx
}

/// Goes on with a session this computer hosted before (or a backup of one).
pub fn resume(dir: PathBuf, o: Options) -> Receiver<Result<Started, String>> {
    let (tx, rx) = channel();
    let _ = std::thread::Builder::new().name("collab-start".into()).stack_size(64 << 20).spawn(move || {
        let _ = tx.send(take_up(&dir, None, o));
    });
    rx
}

fn take_up(dir: &Path, as_host: Option<&str>, o: Options) -> Result<Started, String> {
    let t = host_table()?;
    let who = match as_host {
        Some(h) => h.to_string(),
        None => crate::collab::server::host_of(dir)?,
    };
    let mut server = Server::start(o, &t)?;
    let (sid, token) = server.resume(dir, &t, Some(&who))?;
    Ok(Started { server, sid, me: who, token: token.unwrap_or_default(), print: t.print().to_vec(), project: None })
}

impl Live {
    /// The window's own connection to the host it just started.
    pub fn hosting(s: Started, name: &str, wake: impl Fn() + Send + Sync + 'static) -> Result<Live, String> {
        let port = s.server.addr.port();
        let addr = std::net::SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), port);
        let blobs = s.server.blobs(&s.sid).ok_or("Die Sitzung läuft nicht.")?;
        let t = Target { addrs: vec![addr], print: Some(s.print.clone()), session: Some(s.sid.clone()), login: Login::Return { user: s.me.clone(), token: s.token.clone() }, name: name.into(), color: None, team: String::new() };
        let client = Client::start(t, blobs, wake)?;
        let mut l = Live::with(client);
        l.sid = s.sid;
        l.become_user(&s.me);
        l.print = s.print;
        l.server = Some(s.server);
        if let Some(p) = s.project {
            l.shadow = Some(p.root);
            l.drawings = p.drawings.into_iter().map(|d| (d.uid.clone(), d)).collect();
            l.opened = true;
            l.attached = true;
        }
        Ok(l)
    }

    pub fn join(t: Target, wake: impl Fn() + Send + Sync + 'static) -> Result<Live, String> {
        let base = sessions("joined").ok_or("Kein Ordner für Sitzungen.")?;
        // one store for all sessions: libraries and imported bodies come up again and again
        let blobs = Arc::new(Blobs::new(&base.join("blobs"))?);
        let me = if let Login::Return { user, .. } = &t.login { user.clone() } else { String::new() };
        let sid = t.session.clone().unwrap_or_default();
        let client = Client::start(t, blobs, wake)?;
        let mut l = Live::with(client);
        l.sid = sid;
        if !me.is_empty() {
            l.become_user(&me);
        }
        Ok(l)
    }

    fn with(client: Client) -> Live {
        let now = Instant::now();
        Live {
            client,
            rep: Replica::default(),
            server: None,
            sid: String::new(),
            me: String::new(),
            state: State::Connecting,
            info: None,
            addr: None,
            print: vec![],
            dir: None,
            peers: vec![],
            presences: HashMap::new(),
            locks: vec![],
            drafts: vec![],
            replies: HashMap::new(),
            req: 0,
            toasts: vec![],
            typing: HashMap::new(),
            shadow: None,
            drawings: BTreeMap::new(),
            stale: HashMap::new(),
            opened: false,
            attached: false,
            touched: None,
            looked: now,
            cost: Duration::ZERO,
            leases: HashMap::new(),
            asked: HashMap::new(),
            waiting: vec![],
            lost: None,
            held: None,
            voice: None,
            talk: None,
            follow: None,
            presents: false,
            tool: String::new(),
            sent_presence: None,
            cursor: None,
            active_at: now,
            saved: (now, 0),
            rtt: None,
            job: None,
            archive: None,
            seen: BTreeMap::new(),
            over: None,
            differs: HashSet::new(),
            taken: 0,
            lists: Lists { all: true, ..Default::default() },
            history: vec![],
            review_cache: Default::default(),
        }
    }

    /// Known now: loads the copy and the unanswered changes of an earlier visit.
    fn become_user(&mut self, me: &str) {
        if self.me == me {
            return;
        }
        self.me = me.into();
        // two windows of one computer can be in the same session as different people
        self.dir = sessions("joined").filter(|_| id_ok(&self.sid) && id_ok(me)).map(|d| d.join(format!("{}-{me}", self.sid)));
        let pend = self.dir.as_ref().map(|d| d.join("pending"));
        self.rep = Replica::new(me, pend.clone());
        if let Some(d) = &self.dir {
            self.rep.load(&d.join("cache.bin"));
            if let Ok(b) = std::fs::read(d.join("seen.json")) {
                self.seen = serde_json::from_slice(&b).unwrap_or_default();
            }
        }
        if let Some(p) = pend {
            self.drafts = Replica::leftovers(&p);
        }
    }

    pub fn is_host(&self) -> bool {
        self.server.is_some()
    }
    pub fn online(&self) -> bool {
        self.state == State::Online && self.rep.synced
    }
    fn offline(&self) -> bool {
        self.lost.is_some_and(|t| t.elapsed() > GRACE)
    }
    pub fn person(&self, id: &str) -> Option<Person> {
        roles::one(&self.rep.view, "user", id)
    }
    pub fn name_of(&self, id: &str) -> String {
        self.person(id).map_or_else(|| if id.is_empty() { "Host".into() } else { "Unbekannt".into() }, |p| p.name)
    }
    pub fn people(&self) -> Vec<Person> {
        let mut l: Vec<Person> = roles::all(&self.rep.view, "user");
        l.sort_by_key(|p| (p.joined, p.id.clone()));
        l
    }
    pub fn may(&self, p: Perm, key: Option<&str>) -> bool {
        roles::allowed(&self.rep.view, &self.me, p, key)
    }
    pub fn session(&self) -> Option<Session> {
        self.rep.view.get(SESSION).and_then(|e| roles::read(&e.val))
    }
    pub fn root(&self) -> Option<Uid> {
        project::root_doc(&self.rep.view)
    }
    pub fn toast(&mut self, text: impl Into<String>, kind: MsgKind, act: Option<Act>) {
        let text = text.into();
        if self.toasts.last().is_some_and(|t| t.text == text && t.at.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.toasts.push(Toast { text, kind, at: Instant::now(), act });
        if self.toasts.len() > 60 {
            self.toasts.remove(0);
        }
    }

    /// A question to the host; the answer appears in `replies` under the number.
    pub fn ask(&mut self, f: impl FnOnce(u64) -> Up) -> u64 {
        self.req += 1;
        self.client.send(f(self.req));
        self.req
    }

    /// Writes entries that are not geometry (messages, tasks, rights …).
    pub fn put(&mut self, label: &str, l: Vec<(Key, Option<Value>)>) -> Option<Uid> {
        self.edit(label, l.into_iter().map(|(key, val)| Edit { key, val, after: None, soft: false }).collect())
    }
    pub fn put_one<T: serde::Serialize>(&mut self, label: &str, key: String, v: &T) -> Option<Uid> {
        let v = serde_json::to_value(v).ok()?;
        self.put(label, vec![(key, Some(v))])
    }

    fn edit(&mut self, label: &str, l: Vec<Edit>) -> Option<Uid> {
        if l.is_empty() || self.over.is_some() {
            return None;
        }
        let off = self.offline();
        l.iter().for_each(|e| self.lists.mark(&e.key));
        match self.rep.edit(label, l, &self.stale, &self.client.blobs, off) {
            Ok(Some(t)) => {
                let id = t.id.clone();
                if self.state == State::Online && self.rep.synced && !off {
                    self.client.send(Up::Txn(t));
                }
                Some(id)
            }
            Ok(None) => None,
            Err(e) => {
                self.toast(format!("Die Änderung lässt sich nicht senden: {e}"), MsgKind::Error, None);
                None
            }
        }
    }

    /// Sends a change that was not made in the window (a draft, a merge) and shows it there.
    pub fn send_txn(&mut self, t: Txn, from: Vec<Option<Ent>>) {
        let old: HashMap<Key, Option<Ent>> = t.ops.iter().map(|o| (o.key().to_string(), self.rep.view.get(o.key()).cloned())).collect();
        let keys: Vec<Key> = old.keys().cloned().collect();
        self.rep.queue(t.clone(), from, false);
        self.changed(&keys, &old);
        if self.online() {
            self.client.send(Up::Txn(t));
        }
    }

    /// The window shows something else from now on.
    pub fn detach(&mut self) {
        self.attached = false;
        self.let_go();
    }

    /// A free number from the end of the reservation.
    pub fn take_id(&mut self, doc: &str, comps: bool) -> Option<u64> {
        let k = (doc.to_string(), comps);
        if let Some(r) = self.leases.entry(k.clone()).or_default().back_mut().filter(|r| r.1 > r.0 + 1) {
            r.1 -= 1;
            return Some(r.1);
        }
        if self.asked.get(&k).is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.asked.insert(k, Instant::now());
            self.client.send(Up::Lease { doc: doc.into(), comps, n: BLOCK });
        }
        None
    }

    /// Notes which entries the window has to take in.
    fn changed(&mut self, keys: &[Key], old: &HashMap<Key, Option<Ent>>) {
        keys.iter().for_each(|k| self.lists.mark(k));
        for k in keys.iter().filter(|k| !is_meta(k)) {
            self.stale.entry(k.clone()).or_insert_with(|| old.get(k).cloned().flatten());
        }
    }

    fn renew_ids(&mut self, doc: &str, comps: bool, next: &mut u64) {
        let k = (doc.to_string(), comps);
        let l = self.leases.entry(k.clone()).or_default();
        while l.front().is_some_and(|(_, to)| *next >= *to && l.len() > 1 || *to == 0) {
            l.pop_front();
        }
        if let Some((from, to)) = l.front() {
            if *next < *from || *next > *to {
                *next = *from;
            }
        }
        let left: u64 = l.iter().map(|(a, b)| b.saturating_sub((*next).max(*a))).sum();
        let known = self.rep.base.get(&format!("D/{doc}")).is_some();
        if left < BLOCK as u64 / 4 && known && self.state == State::Online && self.asked.get(&k).is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.asked.insert(k, Instant::now());
            self.client.send(Up::Lease { doc: doc.into(), comps, n: BLOCK });
        }
    }

    fn save_copy(&mut self, now: bool) {
        let due = self.saved.1 != self.rep.seq && (now || self.saved.0.elapsed() > Duration::from_secs(60));
        let Some(d) = self.dir.clone().filter(|_| due && self.rep.synced && !self.me.is_empty()) else { return };
        self.saved = (Instant::now(), self.rep.seq);
        let r = self.rep.confirmed();
        let run = move || {
            let _ = std::fs::create_dir_all(&d);
            // a missing copy only costs a complete transfer next time
            let _ = r.save(&d.join("cache.bin"));
        };
        if now {
            run();
        } else {
            let _ = std::thread::Builder::new().name("collab-cache".into()).spawn(run);
        }
    }

    pub fn save_seen(&self) {
        if let (Some(d), Ok(b)) = (&self.dir, serde_json::to_vec(&self.seen)) {
            let _ = std::fs::create_dir_all(d);
            let _ = crate::model::fileio::write_atomic(d.join("seen.json"), b);
        }
    }

    /// The transactions the host has not answered.
    pub fn pending(&self) -> usize {
        self.rep.pending.len()
    }

    /// Who holds something that keeps this one from being edited.
    pub fn lock_of(&self, key: &str) -> Option<&Lock> {
        self.locks.iter().find(|l| l.by != self.me && crate::collab::locks::blocks(&self.rep.view, &l.key, key))
    }

    /// Starts editing: true when allowed; the host confirms the lock or takes it away.
    pub fn grab(&mut self, key: &str) {
        if self.held.as_ref().is_some_and(|h| h.0 == key && h.1.elapsed() < Duration::from_secs(10)) {
            return;
        }
        if self.held.as_ref().is_some_and(|h| h.0 != key) {
            self.let_go();
        }
        self.held = Some((key.into(), Instant::now()));
        self.client.send(Up::Lock { key: key.into(), kind: LockKind::Auto });
    }
    pub fn let_go(&mut self) {
        if let Some((k, _)) = self.held.take() {
            self.client.send(Up::Unlock { key: k });
        }
    }
    pub(super) fn presence_sent(&self) -> Option<&Presence> {
        self.sent_presence.as_ref()
    }
    pub(super) fn remember_presence(&mut self, p: Presence) {
        self.sent_presence = Some(p);
    }
    pub fn holding(&self) -> Option<&str> {
        self.held.as_ref().map(|h| h.0.as_str())
    }
}

/// A name from the network that may become one of a folder.
fn id_ok(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Sessions this computer knows, newest first.
pub fn cards() -> Vec<Card> {
    let mut l: Vec<Card> = sessions("joined")
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path().join("card.json")).ok()?).ok())
        .collect();
    l.sort_by_key(|c| std::cmp::Reverse(c.time));
    l
}

/// The project that is open in the window, for starting a session with it.
pub fn open_project(app: &App) -> (Root, Vec<DrawingData>) {
    let root = match &app.asm {
        Some(a) => {
            let mut d = a.data.clone();
            if a.editing.is_some() {
                put_live(&mut d, &app.data);
            }
            Root::Asm(d)
        }
        None => Root::Part(app.data.clone()),
    };
    (root, app.drw.iter().map(|d| d.data.clone()).collect())
}

/// The assembly with the part that is open for editing as it is now.
fn put_live(a: &mut crate::model::assembly::AssemblyData, m: &ModelData) {
    let Some(p) = a.parts.iter_mut().find(|p| p.data.uid == m.uid) else { return };
    let old = std::mem::replace(&mut p.data, m.clone()).name;
    if old != m.name {
        a.components.iter_mut().filter(|c| c.part == old).for_each(|c| c.part = m.name.clone());
    }
}

/// Puts a project into the window.
pub fn show_project(app: &mut App, p: Project) {
    app.editor = None;
    app.sketch = None;
    app.context = None;
    app.preview = None;
    app.undo.clear();
    app.redo.clear();
    app.selection.clear();
    app.tree_selection.clear();
    app.path = None;
    app.saved = None;
    match p.root {
        Root::Part(m) => {
            app.asm = None;
            app.data = m;
        }
        Root::Asm(a) => {
            app.data = a.skeleton.clone();
            app.asm = Some(AsmSession::new(a));
        }
    }
    if app.drw.as_ref().is_some_and(|d| !d.active) {
        app.drw = None;
    }
    app.creo.home = false;
    app.tab = Tab::Model;
    app.regenerate(false);
    app.dirty = false;
    app.fit_pending = true;
}

impl App {
    /// A change was made here: it is compared and sent with the next frame.
    pub fn collab_touched(&mut self, label: &str) {
        if let Some(l) = &mut self.collab.live {
            l.touched = Some(match l.touched.take() {
                Some(t) if !t.is_empty() && t != label => format!("{t} {label}").chars().take(200).collect(),
                _ => label.to_string(),
            });
        }
    }

    /// Everything the session needs, once per frame. True when something changed on the screen.
    pub fn collab_tick(&mut self) -> bool {
        let mut hot = self.collab_jobs() | self.collab_compare_tick();
        let Some(mut l) = self.collab.live.take() else { return hot };
        while let Some(e) = l.client.poll() {
            hot = true;
            self.collab_event(&mut l, e);
        }
        self.collab_capture(&mut l);
        hot |= self.collab_apply(&mut l);
        self.collab_editor(&mut l);
        self.collab_ids(&mut l);
        self.collab_presence(&mut l);
        l.lists.refresh(&l.rep.view);
        l.rtt = l.client.rtt();
        l.save_copy(false);
        self.collab_takeover(&mut l);
        if let Some(why) = l.over.clone() {
            self.collab_close(l, &why);
            return true;
        }
        self.collab.live = Some(l);
        hot
    }

    /// Leaves the session. The project stays open as an own copy.
    fn collab_close(&mut self, mut l: Live, why: &str) {
        l.save_copy(true);
        l.save_seen();
        l.voice = None;
        self.say(why.to_string(), MsgKind::Info);
        if l.opened && l.attached {
            // from here on it is a file of one's own
            self.dirty = true;
        }
        self.collab.drafts_left = l.drafts.len() + l.pending();
        self.collab.last_end = Some(why.into());
        // everything accepted is on the disk; the window does not wait for the goodbye
        let h = std::thread::Builder::new().name("collab-stop".into()).spawn(move || {
            let (s, sid) = (l.server.take(), l.sid.clone());
            drop(l);
            if let Some(mut s) = s {
                s.stop(&sid);
            }
        });
        self.collab.stopping.retain(|h| !h.is_finished());
        self.collab.stopping.extend(h.ok());
    }

    /// The person leaves (`end`: closes the session for everybody).
    pub fn collab_leave(&mut self, end: bool) {
        let Some(mut l) = self.collab.live.take() else { return };
        self.collab_capture(&mut l);
        l.let_go();
        if end && l.is_host() {
            // what was just sent is still decided before the session ends
            let t = Instant::now();
            while !l.rep.pending.iter().all(|p| p.offline) && l.online() && t.elapsed() < Duration::from_secs(5) {
                if let Some(e) = l.client.wait(Duration::from_millis(50)) {
                    self.collab_event(&mut l, e);
                }
            }
            l.ask(|req| Up::Admin { req, cmd: Admin::End });
        }
        self.collab_close(l, if end { "Sitzung beendet. Das Projekt ist als eigene Kopie geöffnet." } else { "Sitzung verlassen. Das Projekt ist als eigene Kopie geöffnet." });
    }

    fn collab_event(&mut self, l: &mut Live, e: Ev) {
        match e {
            Ev::State(s) => {
                match &s {
                    State::Online => {
                        let first = l.lost.is_none() && !l.rep.synced;
                        l.rep.synced = false;
                        l.client.send(Up::Sync { have: l.rep.have() });
                        l.asked.clear();
                        l.leases.clear();
                        if !first {
                            l.toast("Verbindung wiederhergestellt.", MsgKind::Success, None);
                        }
                        l.held = None;
                        if l.talk.is_some() {
                            self.collab_voice_state(l);
                        }
                    }
                    State::Lost { since, tries, why, .. } => {
                        if l.lost.is_none() {
                            l.lost = Some(*since);
                            l.presences.clear();
                            l.peers.clear();
                        }
                        if *tries == 1 && !why.starts_with(crate::collab::client::MOVED) {
                            l.toast(format!("Verbindung unterbrochen: {why} Es wird weiter versucht; die Arbeit geht hier weiter."), MsgKind::Warning, None);
                        }
                    }
                    State::Refused(why) => {
                        // never been in, or no way back: the work stays here
                        l.over = Some(why.clone());
                        self.collab.join_error = Some(why.clone());
                    }
                    State::Ended(why) => {
                        // no way back into it; unanswered changes stay as drafts on the disk
                        if let Some(d) = &l.dir {
                            let _ = std::fs::remove_file(d.join("card.json"));
                        }
                        l.over = Some(why.clone());
                    }
                    State::Waiting => l.toast("Der Host wurde gefragt, ob du teilnehmen darfst.", MsgKind::Info, None),
                    State::Connecting => {}
                }
                l.state = s;
            }
            Ev::Choose(list) => {
                self.collab.choose = list;
                l.over = Some("Bitte die Sitzung wählen.".into());
            }
            Ev::Joined { info, user, token, print, addr, .. } => {
                l.sid = info.id.clone();
                l.become_user(&user);
                (l.print, l.addr) = (print.clone(), Some(addr));
                if let (Some(k), Some(d)) = (token, &l.dir) {
                    let c = Card { sid: info.id.clone(), me: user, token: k, name: self.collab.name.clone(), addrs: vec![addr], print, session: info.name.clone(), project: info.project.clone(), time: now_ms(), hosted: l.server.is_some() };
                    let r = std::fs::create_dir_all(d).map_err(|e| e.to_string()).and_then(|_| crate::collab::auth::write_private(&d.join("card.json"), &serde_json::to_vec(&c).unwrap_or_default()));
                    if let Err(e) = r {
                        l.toast(format!("Die Anmeldung lässt sich nicht merken: {e}"), MsgKind::Warning, None);
                    }
                }
                l.info = Some(info);
            }
            Ev::Blob(h, r) => {
                if let Err(e) = r {
                    l.toast(format!("Eine Datei konnte nicht geladen werden: {e}"), MsgKind::Warning, None);
                } else {
                    self.collab.arrived.push(h);
                }
            }
            Ev::Failed(id, e) => {
                let r = Reject { id, seq: l.rep.seq, why: Why::Storage, text: e, items: vec![] };
                self.collab_down(l, Down::Reject(r));
            }
            Ev::Down(m) => self.collab_down(l, *m),
        }
    }

    fn collab_down(&mut self, l: &mut Live, m: Down) {
        match m {
            Down::State { .. } | Down::Commit(_) | Down::Ack { .. } | Down::Reject(_) | Down::Synced { .. } => {
                // entries that are new with this commit
                let fresh: HashSet<Key> = if let Down::Commit(c) = &m { c.changes.iter().filter(|x| is_meta(&x.key) && l.rep.base.get(&x.key).is_none()).map(|x| x.key.clone()).collect() } else { HashSet::new() };
                let fx = l.rep.apply(&m);
                l.changed(&fx.keys, &fx.old);
                l.lists.all |= fx.all;
                if fx.resync {
                    l.rep.synced = false;
                    l.client.send(Up::Sync { have: None });
                    return;
                }
                if let Some(d) = fx.refused {
                    self.collab_refused(l, d);
                }
                if let Down::Synced { .. } = m {
                    self.collab_synced(l);
                }
                if let Down::Commit(c) = &m {
                    l.history.push(crate::collab::journal::Head::of(c, 0));
                    if l.history.len() > 3000 {
                        l.history.drain(..500);
                    }
                }
                if let (Down::Commit(c), Some((by, ..))) = (&m, &fx.by) {
                    self.collab_news(l, c, by, &fresh);
                }
            }
            Down::Admitted => {}
            Down::Locks(v) => {
                for k in &v {
                    let mine = k.by == l.me;
                    for a in k.asked.iter().filter(|_| mine) {
                        let new = !l.locks.iter().any(|o| o.key == k.key && o.asked.contains(a));
                        if new {
                            let (n, what) = (l.name_of(a), project::label(&l.rep.view, &k.key));
                            l.toast(format!("{n} möchte „{what}“ bearbeiten."), MsgKind::Prompt, Some(Act::HandLock(k.key.clone(), a.clone())));
                        }
                    }
                }
                l.locks = v;
            }
            Down::LockNo { key, text } => {
                if l.held.as_ref().is_some_and(|h| h.0 == key) {
                    l.held = None;
                    // nothing entered here can be kept: say so before it is lost
                    let by = l.lock_of(&key).map(|k| k.by.clone());
                    self.collab.lock_lost = Some((key, text, by));
                } else {
                    l.toast(text, MsgKind::Warning, None);
                }
            }
            Down::Lease { doc, comps, ids } => {
                l.asked.remove(&(doc.clone(), comps));
                if let (Some(a), Some(b)) = (ids.first(), ids.last()) {
                    l.leases.entry((doc, comps)).or_default().push_back((*a, *b + 1));
                }
            }
            Down::Peers(p) => {
                for q in &p {
                    if q.user != l.me && q.online && !l.peers.iter().any(|o| o.user == q.user && o.online) && !l.peers.is_empty() {
                        let n = l.name_of(&q.user);
                        l.toast(format!("{n} ist da."), MsgKind::Info, None);
                    }
                }
                l.presences.retain(|k, _| p.iter().any(|q| q.num == *k && q.online));
                l.peers = p;
            }
            Down::Presence(list) => {
                let now = Instant::now();
                for (k, p) in list {
                    l.presences.insert(k, (p, now));
                }
            }
            Down::Signal { from, sig } => {
                let n = l.name_of(&from);
                match sig {
                    Signal::Follow => l.toast(format!("{n} lädt dazu ein, der eigenen Ansicht zu folgen."), MsgKind::Prompt, Some(Act::Follow(from))),
                    Signal::Call(c) => l.toast(format!("{n} ruft an."), MsgKind::Prompt, Some(Act::Talk(c))),
                    Signal::Decline(_) => l.toast(format!("{n} hat den Anruf abgelehnt."), MsgKind::Info, None),
                    Signal::Show { key, view } => {
                        let what = project::label(&l.rep.view, &key);
                        l.toast(format!("{n} zeigt „{what}“."), MsgKind::Prompt, Some(Act::View(Box::new(view))));
                    }
                    Signal::Typing(c) => {
                        l.typing.insert(from, (c, Instant::now()));
                    }
                }
            }
            Down::Notice { text, key } => l.toast(text, MsgKind::Info, key.map(Act::Show)),
            Down::Reply { req, r: Reply::History(h) } if Some(req) == self.collab.history_req => {
                // the newest first, behind what is known already
                let first = l.history.first().map_or(u64::MAX, |h| h.seq);
                self.collab.history_end = h.is_empty();
                let mut h: Vec<_> = h.into_iter().filter(|h| h.seq < first).collect();
                h.reverse();
                h.append(&mut l.history);
                l.history = h;
                self.collab.history_req = None;
            }
            Down::Reply { req, r } => {
                l.replies.insert(req, r);
            }
            Down::TakeOver { archive } => {
                l.toast("Dieser Rechner übernimmt die Sitzung als Host.", MsgKind::Info, None);
                l.archive = Some(archive);
            }
            Down::Moved { host, print, .. } => {
                l.toast(format!("{} ist jetzt Host.", l.name_of(&host)), MsgKind::Info, None);
                if host == l.me {
                    // the own host is reached directly, whatever the network does
                    if let Some(s) = &l.server {
                        l.client.goto(vec![std::net::SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), s.addr.port())], print);
                    }
                } else {
                    if let Some(mut s) = l.server.take() {
                        let sid = l.sid.clone();
                        let _ = std::thread::Builder::new().name("collab-stop".into()).spawn(move || s.stop(&sid));
                    }
                }
            }
            Down::Bye { .. } => {}
        }
    }

    /// Everything up to now has arrived.
    fn collab_synced(&mut self, l: &mut Live) {
        if !l.rep.synced {
            // the host was ahead of what it sent: ask again
            return;
        }
        l.lost = None;
        for t in l.rep.unanswered() {
            l.client.send(Up::Txn(t));
        }
        // what was changed during a longer interruption is looked at first
        let (off, (keys, old)) = l.rep.take_offline();
        l.changed(&keys, &old);
        // found again on the disk, but the host had taken it in before the program ended
        let known: HashSet<Uid> = l.rep.base.iter().map(|(_, e)| e.txn.clone()).collect();
        let (done, left): (Vec<_>, Vec<_>) = std::mem::take(&mut l.drafts).into_iter().partition(|d| known.contains(d.id()));
        done.iter().for_each(|d| l.rep.discard(d));
        l.drafts = left;
        if !off.is_empty() {
            l.toast(if off.len() == 1 { "Eine ohne Verbindung gemachte Änderung wartet auf deine Entscheidung.".to_string() } else { format!("{} ohne Verbindung gemachte Änderungen warten auf deine Entscheidung.", off.len()) }, MsgKind::Warning, Some(Act::Conflicts));
            l.drafts.extend(off);
        } else if !l.drafts.is_empty() && !l.opened {
            l.toast(format!("{} nicht bestätigte Änderungen vom letzten Mal gefunden.", l.drafts.len()), MsgKind::Warning, Some(Act::Conflicts));
        }
    }

    fn collab_refused(&mut self, l: &mut Live, d: Draft) {
        let Some(r) = d.reject.clone() else { return };
        if d.pending.txn.ops.is_empty() {
            l.toast(r.text, MsgKind::Warning, None);
            return;
        }
        if Replica::taken(&d) {
            // two people numbered a new element alike: it gets another number, nobody notices
            l.waiting.push(d);
            return;
        }
        let only_meta = d.pending.txn.ops.iter().all(|o| is_meta(o.key()));
        l.toast(format!("„{}“ wurde nicht übernommen: {}", d.pending.txn.label, r.text), MsgKind::Error, (!only_meta).then_some(Act::Conflicts));
        if only_meta && r.why != Why::Conflict {
            // a refused message or task: the text stays in the draft list only when it is work
            l.rep.discard(&d);
        } else {
            l.drafts.push(d);
        }
    }

    /// New elements whose numbers were taken: sent again with numbers from the reservation.
    fn collab_renumber(&mut self, l: &mut Live) {
        for d in std::mem::take(&mut l.waiting) {
            let docs: HashSet<Uid> = d.pending.txn.ops.iter().filter_map(|o| doc_of(o.key()).map(str::to_string)).collect();
            let Some((mut t, from)) = l.rep.again(&d, &HashMap::new(), false) else {
                l.rep.discard(&d);
                continue;
            };
            let mut ok = true;
            for doc in docs {
                for comps in [false, true] {
                    let mut map = HashMap::new();
                    let p = format!("d/{doc}/{}/", if comps { "c" } else { "f" });
                    let new: Vec<u64> = d.pending.txn.ops.iter().zip(&d.pending.from).filter(|(o, w)| w.is_none() && matches!(o, Op::Put { .. })).filter_map(|(o, _)| o.key().strip_prefix(&p)?.parse().ok()).collect();
                    for id in new {
                        match l.take_id(&doc, comps) {
                            Some(n) => {
                                map.insert(id, n);
                            }
                            None => ok = false,
                        }
                    }
                    project::renumber(&mut t.ops, &doc, comps, &map);
                }
            }
            if !ok {
                // the reservation is on its way
                l.waiting.push(d);
                continue;
            }
            l.rep.discard(&d);
            l.send_txn(t, from);
        }
    }

    /// Settles a draft: sends it against the project as it is now, or throws it away.
    pub fn collab_resolve(&mut self, id: &str, choose: &HashMap<Key, Choice>, force: bool, drop: bool) {
        let Some(mut l) = self.collab.live.take() else { return };
        if let Some(i) = l.drafts.iter().position(|d| d.id() == id) {
            let d = l.drafts.remove(i);
            if drop {
                l.rep.discard(&d);
            } else if !l.online() {
                l.toast("Erst wieder verbinden, dann lässt sich der Entwurf übernehmen.", MsgKind::Warning, None);
                l.drafts.insert(i, d);
            } else {
                match l.rep.again(&d, choose, force) {
                    Some((t, from)) => {
                        l.rep.discard(&d);
                        l.send_txn(t, from);
                    }
                    None => {
                        l.rep.discard(&d);
                        l.toast("Nichts davon weicht vom gemeinsamen Stand ab.", MsgKind::Info, None);
                    }
                }
            }
        }
        self.collab.live = Some(l);
    }

    /// Compares the window with what it showed last and sends the difference.
    fn collab_capture(&mut self, l: &mut Live) {
        // while a component is being placed, its part is in the assembly only on trial
        if !l.opened || self.placing() || self.collab.branch.is_some() {
            return;
        }
        let due = l.touched.is_some() || l.looked.elapsed() > (l.cost * 40).max(Duration::from_millis(500));
        if !due {
            return;
        }
        let t0 = Instant::now();
        let label = l.touched.take().filter(|t| !t.is_empty()).unwrap_or_else(|| "Änderung".into());
        let Some(shadow) = &mut l.shadow else { return };
        let mut edits = vec![];
        l.attached = match shadow {
            Root::Part(old) => {
                let here = self.asm.is_none() && self.data.uid == old.uid;
                if here && *old != self.data {
                    edits = project::diff_part(old, &self.data);
                    *old = self.data.clone();
                }
                here
            }
            Root::Asm(old) => match &mut self.asm {
                Some(a) if a.data.uid == old.uid => {
                    let live = a.editing.is_some().then_some(&self.data);
                    // parts added here get their persistent id now
                    let mut seen = HashSet::new();
                    for p in &mut a.data.parts {
                        if p.data.uid.is_empty() || !seen.insert(p.data.uid.clone()) {
                            p.data.uid = new_uid();
                            seen.insert(p.data.uid.clone());
                        }
                    }
                    let gone = live.is_some_and(|m| !a.data.parts.iter().any(|p| p.data.uid == m.uid));
                    let same_live = live.is_none_or(|m| old.parts.iter().any(|p| p.data == *m));
                    if !gone && (!same_live || !same_but_live(old, &a.data, live.map(|m| m.uid.as_str()))) {
                        let st = &a.res.status;
                        edits = project::diff_asm(old, &a.data, live, &|id| project::is_full(st.get(&id)));
                        let mut new = a.data.clone();
                        if let Some(m) = live {
                            put_live(&mut new, m);
                        }
                        *old = new;
                    }
                    true
                }
                _ => false,
            },
        };
        if let Some(d) = self.drw.as_mut().filter(|_| l.attached) {
            if d.data.uid.is_empty() {
                d.data.uid = new_uid();
            }
            for s in &mut d.data.sheets {
                if s.uid.is_empty() {
                    s.uid = new_uid();
                }
            }
            let old = l.drawings.get(&d.data.uid);
            if old != Some(&d.data) {
                edits.extend(project::diff_drawing(old, &d.data));
                l.drawings.insert(d.data.uid.clone(), d.data.clone());
            }
        }
        l.looked = Instant::now();
        l.cost = t0.elapsed();
        if !edits.is_empty() {
            l.active_at = Instant::now();
            l.edit(&label, edits);
        }
        // undoing is done by the host
        self.undo.clear();
        self.redo.clear();
        if let Some(a) = &mut self.asm {
            a.undo.clear();
            a.redo.clear();
        }
    }

    /// Brings what others changed into the window.
    fn collab_apply(&mut self, l: &mut Live) -> bool {
        if !l.waiting.is_empty() && l.online() {
            self.collab_renumber(l);
        }
        if !l.opened {
            if !l.rep.synced {
                return false;
            }
            let v = &l.rep.view;
            let missing = v.iter().filter(|(k, _)| !is_meta(k)).flat_map(|(_, e)| blobs_in(&e.val)).any(|h| !l.client.blobs.has(&h));
            if missing {
                return false;
            }
            match Project::from_store(v, &|v| l.client.blobs.resolve(v)) {
                Ok(p) => {
                    l.shadow = Some(p.root.clone());
                    l.drawings = p.drawings.iter().map(|d| (d.uid.clone(), d.clone())).collect();
                    show_project(self, p);
                    self.collab_reshadow(l);
                    l.opened = true;
                    l.attached = true;
                    l.stale.clear();
                    self.say("Gemeinsames Projekt geöffnet.", MsgKind::Success);
                }
                Err(e) => l.over = Some(format!("Das gemeinsame Projekt lässt sich nicht öffnen: {e}")),
            }
            return true;
        }
        if l.stale.is_empty() || self.placing() || self.collab.branch.is_some() {
            return false;
        }
        if !l.attached {
            // another file is open: the project is read anew when it is shown again
            return false;
        }
        // own changes first, made from the values shown up to now
        l.touched.get_or_insert_with(String::new);
        self.collab_capture(l);
        let view = &l.rep.view;
        let blobs = l.client.blobs.clone();
        let resolve = |v: &Arc<Value>| blobs.resolve(v);
        let ready = |k: &Key| view.get(k).is_none_or(|e| blobs_in(&e.val).iter().all(|h| blobs.has(h)));
        if !l.stale.keys().all(ready) {
            return false;
        }
        let keys: Vec<Key> = std::mem::take(&mut l.stale).into_keys().collect();
        let sel: Vec<Kept> = self.selection.iter().filter_map(|p| self.keep_pick(*p)).collect();
        let mut regen = false;
        let mut leave = None;
        let r = match &mut self.asm {
            None => {
                let doc = self.data.uid.clone();
                regen = keys.iter().any(|k| doc_of(k) == Some(&doc));
                project::patch_part(&mut self.data, &doc, &keys, view, &resolve)
            }
            Some(a) => {
                let live = a.editing.is_some().then(|| self.data.uid.clone());
                let mut r = project::patch_asm(&mut a.data, &keys, view, &resolve, live.as_deref());
                match &live {
                    Some(u) => {
                        let mine: Vec<Key> = keys.iter().filter(|k| doc_of(k) == Some(u)).cloned().collect();
                        if view.get(&format!("D/{u}")).is_none() {
                            leave = Some(self.data.name.clone());
                        } else if !mine.is_empty() && r.is_ok() {
                            regen = true;
                            r = project::patch_part(&mut self.data, u, &mine, view, &resolve);
                        }
                    }
                    None => regen = keys.iter().any(|k| doc_of(k).is_some_and(|d| !l.drawings.contains_key(d))),
                }
                r
            }
        };
        if let Err(e) = r {
            // what the host accepted can always be read by the same version: a sign of damage
            l.toast(format!("Eine Änderung ließ sich nicht übernehmen ({e}). Der Stand wird neu geholt."), MsgKind::Error, None);
            l.opened = false;
            l.rep.synced = false;
            l.client.send(Up::Sync { have: None });
            return true;
        }
        let docs: HashSet<&str> = keys.iter().filter_map(|k| doc_of(k)).collect();
        let drawn: Vec<Uid> = project::docs(view).into_iter().filter(|(u, h)| h["kind"] == "drawing" && docs.contains(u.as_str())).map(|x| x.0).collect();
        for u in drawn {
            if let Ok(d) = project::drawing_from(view, &u, &resolve) {
                if let Some(w) = self.drw.as_mut().filter(|w| w.data.uid == u) {
                    let next = w.data.next_id.max(d.next_id);
                    w.data = d.clone();
                    w.data.next_id = next;
                    w.sheet = w.sheet.min(w.data.sheets.len().saturating_sub(1));
                    w.sel.clear();
                    w.cache.clear();
                }
                l.drawings.insert(u, d);
            }
        }
        l.drawings.retain(|u, _| view.get(&format!("D/{u}")).is_some());
        l.taken += keys.len() as u64;
        if let Some(n) = leave {
            self.editor = None;
            self.sketch = None;
            if let Some(o) = self.asm.as_mut().and_then(|a| a.editing.take()) {
                self.camera = o.camera;
                self.path = o.path;
                self.dirty = o.dirty;
            }
            l.toast(format!("„{n}“ wurde von jemand anderem gelöscht."), MsgKind::Warning, None);
            regen = true;
        }
        if regen {
            if let Some(ed) = &mut self.editor {
                // the feature being defined stays where it belongs
                match self.data.index_of(ed.feature.id) {
                    Some(i) if !ed.is_new => ed.index = i,
                    _ => ed.index = ed.index.min(self.data.features.len()),
                }
            }
            self.regenerate(false);
            self.selection = sel.into_iter().filter_map(|k| self.find_pick(k)).collect();
            self.collab_compare_shape(l);
        }
        self.collab_reshadow(l);
        self.dirty = true;
        true
    }

    /// The window as it is now is what the next comparison starts from.
    fn collab_reshadow(&mut self, l: &mut Live) {
        l.shadow = Some(match &self.asm {
            Some(a) => {
                let mut d = a.data.clone();
                if a.editing.is_some() {
                    put_live(&mut d, &self.data);
                }
                Root::Asm(d)
            }
            None => Root::Part(self.data.clone()),
        });
        if let Some(d) = &self.drw {
            if l.drawings.contains_key(&d.data.uid) {
                l.drawings.insert(d.data.uid.clone(), d.data.clone());
            }
        }
    }

    /// The same model must give the same body here as at the host.
    fn collab_compare_shape(&mut self, l: &mut Live) {
        if self.in_asm() || self.editor.is_some() || !l.rep.pending.is_empty() || !l.stale.is_empty() {
            return;
        }
        let doc = self.data.uid.clone();
        let Some((seq, g)) = l.rep.geo.get(&doc) else { return };
        let mine = crate::collab::validate::signature(&doc, &self.result);
        if !crate::collab::validate::same_shape(g, &mine) && l.differs.insert(doc.clone()) {
            l.client.send(Up::Differs { doc, seq: *seq, volume: mine.volume, faces: mine.faces });
            l.toast(format!("„{}“ sieht hier anders aus als beim Host. Der Host wurde informiert; maßgeblich ist sein Ergebnis.", self.data.name), MsgKind::Error, None);
        }
    }

    /// Reads the shared project into the window again, after another file was open there.
    pub fn collab_show(&mut self) {
        let Some(l) = &mut self.collab.live else { return };
        l.opened = false;
        l.shadow = None;
    }

    /// Reserves the lock of what is being edited, and gives it back afterwards.
    fn collab_editor(&mut self, l: &mut Live) {
        if !l.attached {
            return l.let_go();
        }
        let key = self.collab_editing(l);
        match key {
            Some(k) if l.online() && l.rep.base.get(&k).is_some() => l.grab(&k),
            Some(_) => {}
            None => l.let_go(),
        }
    }

    /// The entity open in an editor.
    fn collab_editing(&self, l: &Live) -> Option<Key> {
        if let Some(c) = self.place_editor() {
            return Some(format!("d/{}/c/{}", l.root()?, c.comp.id));
        }
        let e = self.editor.as_ref().filter(|e| !e.is_new)?;
        Some(format!("d/{}/f/{}", self.data.uid, e.feature.id))
    }

    /// Keeps the numbers for new elements inside the reservation.
    fn collab_ids(&mut self, l: &mut Live) {
        if !l.attached || !l.opened || self.busy() {
            return;
        }
        match &mut self.asm {
            Some(a) => {
                let root = a.data.uid.clone();
                l.renew_ids(&root, true, &mut a.data.next_id);
                let mut n = a.data.skeleton.next_id;
                l.renew_ids(&root, false, &mut n);
                a.data.skeleton.next_id = n;
                if a.editing.is_some() {
                    let u = self.data.uid.clone();
                    l.renew_ids(&u, false, &mut self.data.next_id);
                } else {
                    self.data.next_id = n;
                }
                // numbers are not part of the project: no reason to compare everything
                if let Some(Root::Asm(s)) = &mut l.shadow {
                    s.next_id = a.data.next_id;
                    s.skeleton.next_id = n;
                    if let Some(p) = s.parts.iter_mut().find(|p| p.data.uid == self.data.uid) {
                        p.data.next_id = self.data.next_id;
                    }
                }
            }
            None => {
                let u = self.data.uid.clone();
                l.renew_ids(&u, false, &mut self.data.next_id);
                if let Some(Root::Part(s)) = &mut l.shadow {
                    s.next_id = self.data.next_id;
                }
            }
        }
    }

    /// Host by handing over: the archive is here, so the session goes on on this computer.
    fn collab_takeover(&mut self, l: &mut Live) {
        if let Some(h) = l.archive.clone().filter(|h| l.client.blobs.has(h)) {
            l.archive = None;
            let (tx, rx) = channel();
            let (blobs, me, o) = (l.client.blobs.clone(), l.me.clone(), self.collab.options());
            l.job = Some(rx);
            let _ = std::thread::Builder::new().name("collab-start".into()).stack_size(64 << 20).spawn(move || {
                let run = || -> Result<(Started, Vec<String>, u64, Sum), String> {
                    let b = blobs.get(&h)?;
                    let root = sessions("sessions").ok_or("Kein Ordner für Sitzungen.")?;
                    let (dir, _) = Archive::restore(&b, &root)?;
                    let mut s = take_up(&dir, Some(&me), o)?;
                    let sid = s.sid.clone();
                    // the state before the new host was entered is what both sides compare
                    let (seq, sum) = crate::collab::server::archive_state(&b)?;
                    let addrs = s.server.addresses();
                    s.sid = sid;
                    Ok((s, addrs, seq, sum))
                };
                let _ = tx.send(run());
            });
        }
        let Some(r) = l.job.as_ref().and_then(|j| j.try_recv().ok()) else { return };
        l.job = None;
        match r {
            Ok((s, addrs, seq, sum)) => {
                l.client.send(Up::TookOver { addrs, print: s.print.clone(), seq, sum });
                l.server = Some(s.server);
            }
            Err(e) => {
                l.client.send(Up::TookOver { addrs: vec![], print: vec![], seq: 0, sum: [0; 4] });
                l.toast(format!("Die Übernahme ist gescheitert: {e}"), MsgKind::Error, None);
            }
        }
    }

    // ------------------------------------------------------------ undo

    /// Undo and redo go through the host while a session is open. True when they did.
    pub fn collab_undo(&mut self, redo: bool) -> bool {
        let Some(mut l) = self.collab.live.take() else { return false };
        if !l.attached || !l.opened {
            self.collab.live = Some(l);
            return false;
        }
        if self.busy() {
            self.say("Rückgängig ist erst nach Abschluss oder Abbruch der laufenden Bearbeitung möglich.", MsgKind::Warning);
            self.collab.live = Some(l);
            return true;
        }
        l.touched.get_or_insert_with(String::new);
        self.collab_capture(&mut l);
        if l.online() {
            l.client.send(Up::Undo { id: new_uid(), redo, target: None });
        } else if redo {
            l.toast("Wiederholen geht erst, wenn die Verbindung wieder steht.", MsgKind::Warning, None);
        } else if let Some((label, (keys, old))) = l.rep.undo_offline() {
            l.changed(&keys, &old);
            l.toast(format!("„{label}“ rückgängig gemacht."), MsgKind::Info, None);
        } else {
            l.toast("Ohne Verbindung lassen sich nur die Änderungen seit der Unterbrechung zurücknehmen.", MsgKind::Warning, None);
        }
        self.collab.live = Some(l);
        true
    }

    // ------------------------------------------------------------ before editing

    /// Whether something may be edited now; says why not.
    pub fn collab_may_edit(&mut self, id: u64, comp: bool) -> bool {
        let Some(l) = self.collab.live.as_ref().filter(|l| l.attached && l.opened) else { return true };
        let Some(root) = l.root() else { return true };
        let key = if comp { format!("d/{root}/c/{id}") } else { format!("d/{}/f/{id}", if self.in_asm() { &root } else { &self.data.uid }) };
        let need = if comp { [Perm::ModifyMates, Perm::EditComponents].as_slice() } else { &[Perm::EditComponents, Perm::ModifyDimensions, Perm::EditSketches] };
        let name = project::label(&l.rep.view, &key);
        if l.rep.view.get(&key).is_some() && !need.iter().any(|p| l.may(*p, Some(&key))) {
            let o = roles::owners(&l.rep.view, &key).iter().map(|o| l.name_of(o)).collect::<Vec<_>>().join(", ");
            let t = if o.is_empty() { format!("„{name}“ darfst du nur ansehen.") } else { format!("„{name}“ gehört {o}. Zugriff lässt sich im Bereich Teilnehmer anfragen.") };
            self.say(t, MsgKind::Warning);
            return false;
        }
        if let Some(k) = l.lock_of(&key).cloned() {
            let who = l.name_of(&k.by);
            self.collab.lock_lost = None;
            self.collab.locked = Some((k.key.clone(), k.by.clone()));
            self.say(format!("{who} bearbeitet „{}“ gerade.", project::label(&self.collab.live.as_ref().unwrap().rep.view, &k.key)), MsgKind::Warning);
            return false;
        }
        true
    }

    /// Whether the shared project may be written to a file here. Somebody who may look at it has
    /// its data; this keeps honest people from doing it by accident.
    pub fn collab_may_export(&mut self) -> bool {
        let no = self.collab.live.as_ref().is_some_and(|l| l.attached && l.opened && !l.may(Perm::Export, None));
        if no {
            self.say("Das gemeinsame Projekt zu speichern oder zu exportieren ist dir in dieser Sitzung nicht erlaubt.", MsgKind::Warning);
        }
        !no
    }

    // ------------------------------------------------------------ keeping the selection

    fn keep_pick(&self, p: Pick) -> Option<Kept> {
        let t = &self.displayed().topo;
        Some(match p {
            Pick::Face(f) if f < t.faces.len() => Kept::Face(t.surface_ref(f), t.faces[f].planar),
            Pick::Edge(e) if e < t.chains.len() => Kept::Edge(Box::new(t.edge_ref(e))),
            Pick::Face(_) | Pick::Edge(_) => return None,
            p => Kept::Same(p),
        })
    }
    fn find_pick(&self, k: Kept) -> Option<Pick> {
        let t = &self.displayed().topo;
        match k {
            Kept::Face(r, true) => t.match_ref(&r).map(Pick::Face),
            Kept::Face(r, false) => t.match_surface_ref(&r).map(Pick::Face),
            Kept::Edge(r) => t.match_chain(&r).map(Pick::Edge),
            Kept::Same(p) => self.valid(p).then_some(p),
        }
    }
}

enum Kept {
    Face(FaceRef, bool),
    Edge(Box<EdgeRef>),
    Same(Pick),
}

/// Compares two assemblies without the part that is open for editing.
fn same_but_live(a: &crate::model::assembly::AssemblyData, b: &crate::model::assembly::AssemblyData, live: Option<&str>) -> bool {
    let Some(u) = live else { return a == b };
    a.name == b.name
        && a.skeleton == b.skeleton
        && a.components.len() == b.components.len()
        && a.parts.len() == b.parts.len()
        && a.parts.iter().zip(&b.parts).all(|(p, q)| p.data.uid == q.data.uid && (p.data.uid == u || p == q))
        // the open part may have another name already
        && a.components.iter().zip(&b.components).all(|(x, y)| x == y || x.part != y.part && Component { part: y.part.clone(), ..x.clone() } == *y)
        && a.wiring == b.wiring
        && a.mechanism == b.mechanism
        && a.welds == b.welds
}

use crate::model::assembly::Component;

/// Values as they are shown to compare them.
pub fn short_value(v: &Value) -> String {
    match v {
        Value::Null => "–".into(),
        Value::String(s) => s.chars().take(80).collect(),
        Value::Bool(b) => if *b { "ja" } else { "nein" }.into(),
        Value::Number(n) => n.to_string(),
        v => {
            let s = v.to_string();
            if s.chars().count() > 80 {
                format!("{} …", s.chars().take(78).collect::<String>())
            } else {
                s
            }
        }
    }
}

/// A person for the host's own entry.
pub fn myself(name: &str, color: [u8; 3]) -> Person {
    Person { id: new_uid(), name: name.into(), color, role: roles::HOST.into(), state: PersonState::Member, team: String::new(), joined: now_ms(), seen: now_ms() }
}

pub fn new_session(name: &str, host: &str) -> Session {
    serde_json::from_value(json!({"name": name, "host": host, "paused": false, "chat": true, "voice": true, "strict": true, "default_role": "engineer", "approval": true, "max_people": 12, "checkpoint_min": 30})).expect("Sitzung")
}
