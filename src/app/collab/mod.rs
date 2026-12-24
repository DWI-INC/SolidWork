//! Zusammenarbeit: working on the open project with others over the local network. `live` is the
//! session itself, the other files are what is seen of it.

mod chat;
mod demo;
mod dlg;
pub mod live;
pub mod overlay;
mod side;
mod work;

use super::*;
use crate::collab::client::{Login, State, Target as Goal};
use crate::collab::discovery::Browser;
use crate::collab::entity::*;
use crate::collab::meta::*;
use crate::collab::meta::{Message, Target};
use crate::collab::proto::*;
use crate::collab::roles;
use crate::collab::server::{Options, Saved};
use crate::collab::voice::{self, Audio, Settings, Voice};
pub use live::{Act, Live, Started, Toast};
use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Page {
    #[default]
    People,
    Tasks,
    Chat,
    Voice,
    Notes,
    Reviews,
    Versions,
    Conflicts,
    Activity,
}

impl Page {
    pub const ALL: [Page; 9] = [Page::People, Page::Tasks, Page::Chat, Page::Voice, Page::Notes, Page::Reviews, Page::Versions, Page::Conflicts, Page::Activity];
    pub fn label(self) -> &'static str {
        match self {
            Page::People => "Teilnehmer",
            Page::Tasks => "Aufgaben",
            Page::Chat => "Chat",
            Page::Voice => "Sprache",
            Page::Notes => "Anmerkungen",
            Page::Reviews => "Prüfungen",
            Page::Versions => "Versionen",
            Page::Conflicts => "Konflikte",
            Page::Activity => "Verlauf",
        }
    }
}

/// What is kept between sessions.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub name: String,
    pub color: [u8; 3],
    pub team: String,
    pub port: u16,
    pub announce: bool,
    pub cameras: bool,
    pub cursors: bool,
    pub notes: bool,
    pub push: bool,
    pub input: Option<String>,
    pub output: Option<String>,
    pub mic_gain: f32,
    pub volume: f32,
    pub noise: bool,
    pub echo: bool,
    pub gate: f32,
    /// conversations without notices
    pub quiet: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        let v = Settings::default();
        Prefs { name: String::new(), color: COLORS[0], team: String::new(), port: PORT, announce: true, cameras: true, cursors: true, notes: true, push: true, input: None, output: None, mic_gain: v.mic_gain, volume: v.volume, noise: v.noise, echo: v.echo, gate: v.gate, quiet: vec![] }
    }
}

#[derive(Default)]
pub struct CollabUi {
    pub live: Option<Live>,
    pub prefs: Prefs,
    /// the name entered in this session
    pub name: String,
    /// the sidebar is shown
    pub show: bool,
    pub page: Page,
    /// being started or continued
    pub starting: Option<Receiver<Result<Started, String>>>,
    pub start_error: Option<String>,
    pub join_error: Option<String>,
    /// several sessions run at the address: which one
    pub choose: Vec<Info>,
    pub last_end: Option<String>,
    /// changes of the last session that did not get into the project
    pub drafts_left: usize,
    /// large objects that came in since the last look
    pub arrived: Vec<String>,
    /// the lock of the open editor was refused: entity, reason, who has it
    pub lock_lost: Option<(Key, String, Option<Uid>)>,
    /// what somebody else is editing, found when starting to edit
    pub locked: Option<(Key, Uid)>,
    pub browser: Option<Browser>,
    pub saved: Vec<Saved>,
    /// tests: ports, no announcement, silent sound
    pub test: Option<Options>,
    pub audio: Option<Audio>,
    /// two states next to each other
    pub compare: Option<overlay::Compare>,
    /// states asked for a comparison: question numbers, titles, scope
    pub want: Option<Want>,
    /// annotation being drawn, chosen annotation
    pub note: Option<overlay::NoteDraft>,
    pub note_sel: Option<Uid>,
    pub show_resolved: bool,
    /// revision a reference points at
    pub rev_sel: Option<u64>,
    pub history_req: Option<u64>,
    pub history_end: bool,
    /// texts being written, dialogs that are open
    pub form: dlg::Form,
    /// width of the sidebar as shown last
    pub side_w: f32,
    pub chat: chat::ChatUi,
    pub work: work::WorkUi,
    /// branch shown instead of the main line
    pub branch: Option<OpenBranch>,
    /// a branch whose content is on its way
    pub work_branch: Option<Branch>,
    /// entries changed in both lines are being settled
    pub merging: bool,
    /// a server saying goodbye to its clients: the program waits for it before it ends
    pub stopping: Vec<std::thread::JoinHandle<()>>,
    /// wakes the window from other threads
    pub ctx: Option<eframe::egui::Context>,
}

/// A comparison waiting for the states from the host.
pub struct Want {
    pub doc: Uid,
    pub scope: String,
    pub title: [String; 2],
    /// a state that is here already, or the number of the question
    pub sides: [Result<Store, u64>; 2],
}

/// A second line of the project open in this window. Its changes stay here until it is saved
/// (for the others to see) or merged.
pub struct OpenBranch {
    pub branch: Branch,
    pub state: Store,
    /// the main line where the branch started
    pub base: Option<Store>,
    pub base_req: Option<u64>,
    pub project: crate::collab::project::Project,
    pub choose: std::collections::HashMap<Key, crate::collab::replica::Choice>,
}

impl Drop for CollabUi {
    fn drop(&mut self) {
        if let Some(mut l) = self.live.take() {
            l.save_seen();
            if let Some(mut s) = l.server.take() {
                let sid = l.sid.clone();
                drop(l);
                s.stop(&sid);
            }
        }
        for h in self.stopping.drain(..) {
            let _ = h.join();
        }
    }
}

impl CollabUi {
    pub fn options(&self) -> Options {
        self.test.clone().unwrap_or(Options { port: self.prefs.port, announce: self.prefs.announce, ..Default::default() })
    }
    pub fn wake(&self) -> impl Fn() + Send + Sync + 'static {
        let c = self.ctx.clone();
        move || {
            if let Some(c) = &c {
                c.request_repaint();
            }
        }
    }
    pub fn on(&self) -> bool {
        self.live.is_some()
    }
    pub fn prefs_json(&self) -> Option<String> {
        serde_json::to_string(&self.prefs).ok()
    }
    pub fn load_json(&mut self, s: &str) {
        if let Ok(p) = serde_json::from_str(s) {
            self.prefs = p;
        }
    }
}

impl App {
    /// Starts a session with the open project.
    pub fn collab_host(&mut self, name: &str, password: Option<String>, change: impl FnOnce(&mut Session)) {
        if self.collab.on() || self.collab.starting.is_some() {
            return;
        }
        if self.busy() {
            self.say("Zuerst die laufende Bearbeitung abschließen.", MsgKind::Warning);
            return;
        }
        let me = live::myself(&self.collab.name, self.collab.prefs.color);
        let me = Person { team: self.collab.prefs.team.clone(), ..me };
        let mut s = live::new_session(name, &me.id);
        change(&mut s);
        let (root, drawings) = live::open_project(self);
        self.collab.start_error = None;
        self.collab.starting = Some(live::host(root, drawings, s, me, password, self.collab.options()));
    }

    /// Goes on with a session kept on this computer.
    pub fn collab_resume(&mut self, dir: PathBuf) {
        if self.collab.on() || self.collab.starting.is_some() {
            return;
        }
        self.collab.start_error = None;
        self.collab.starting = Some(live::resume(dir, self.collab.options()));
    }

    pub fn collab_join(&mut self, t: Goal) {
        if self.collab.on() {
            return;
        }
        self.collab.join_error = None;
        self.collab.choose.clear();
        match Live::join(t, self.collab.wake()) {
            Ok(l) => {
                self.collab.live = Some(l);
                self.collab.show = true;
            }
            Err(e) => self.collab.join_error = Some(e),
        }
    }

    /// Back into a session one was in before.
    pub fn collab_rejoin(&mut self, c: &live::Card) {
        self.collab.name = c.name.clone();
        self.collab_join(Goal { addrs: c.addrs.clone(), print: Some(c.print.clone()), session: Some(c.sid.clone()), login: Login::Return { user: c.me.clone(), token: c.token.clone() }, name: c.name.clone(), color: None, team: String::new() });
    }

    /// Sessions being started.
    fn collab_jobs(&mut self) -> bool {
        let Some(r) = self.collab.starting.as_ref().and_then(|j| j.try_recv().ok()) else { return false };
        self.collab.starting = None;
        let r = r.and_then(|mut s| {
            // the open model gets the persistent ids the session knows it by
            if let Some(p) = &mut s.project {
                self.collab_adopt(p);
            }
            Live::hosting(s, &self.collab.name, self.collab.wake())
        });
        match r {
            Ok(l) => {
                self.collab.live = Some(l);
                self.collab.show = true;
                self.say("Die Sitzung läuft.", MsgKind::Success);
            }
            Err(e) => {
                self.say(format!("Die Sitzung konnte nicht gestartet werden: {e}"), MsgKind::Error);
                self.collab.start_error = Some(e);
            }
        }
        true
    }

    /// Gives the open documents the ids of `p` (made from them when the session was started).
    /// What was changed since then stays and goes out as a change.
    fn collab_adopt(&mut self, p: &mut crate::collab::project::Project) {
        use crate::collab::project::Root;
        match (&mut p.root, &mut self.asm) {
            (Root::Part(m), None) => self.data.uid = m.uid.clone(),
            (Root::Asm(a), Some(s)) => {
                s.data.uid = a.uid.clone();
                let live = s.editing.as_ref().map(|e| e.part.clone());
                for q in &a.parts {
                    if let Some(x) = s.data.part_mut(&q.data.name) {
                        x.data.uid = q.data.uid.clone();
                    }
                }
                if let Some(n) = live {
                    if let Some(u) = s.data.part(&n).map(|x| x.data.uid.clone()) {
                        self.data.uid = u;
                    }
                }
            }
            _ => {}
        }
        if let (Some(d), Some(q)) = (&mut self.drw, p.drawings.first()) {
            d.data.uid = q.uid.clone();
            for (s, t) in d.data.sheets.iter_mut().zip(&q.sheets) {
                s.uid = t.uid.clone();
            }
        }
    }

    /// Messages about what others did, for whom it concerns.
    fn collab_news(&mut self, l: &mut Live, c: &Commit, by: &str, fresh: &HashSet<Key>) {
        let me = l.me.clone();
        let who = l.name_of(by);
        let role = l.person(&me).map(|p| p.role).unwrap_or_default();
        for x in &c.changes {
            let Some(v) = &x.new else { continue };
            let new = fresh.contains(&x.key);
            let mut k = x.key.split('/');
            match (k.next(), k.next()) {
                (Some("m"), Some("msg")) if new => {
                    let Some(m) = roles::read::<Message>(v) else { continue };
                    if m.system {
                        continue;
                    }
                    let called = m.mentions.iter().any(|a| *a == me || a.strip_prefix("role:") == Some(&role));
                    let direct = roles::one::<Channel>(&l.rep.view, "chan", &m.chan).is_some_and(|c| c.kind == ChanKind::Direct && c.members.contains(&me));
                    let open = self.collab.show && self.collab.page == Page::Chat;
                    if (called || direct && !open) && !self.collab.prefs.quiet.contains(&m.chan) {
                        let t: String = m.text.chars().take(80).collect();
                        l.toast(format!("{who}: {t}"), MsgKind::Prompt, Some(Act::Chat(m.chan.clone())));
                    }
                }
                (Some("m"), Some("task")) => {
                    let Some(t) = roles::read::<Task>(v) else { continue };
                    if new && t.assignees.contains(&me) {
                        l.toast(format!("{who} hat dir „{}“ zugewiesen.", t.title), MsgKind::Prompt, Some(Act::Page(Page::Tasks)));
                    } else if !new && t.by == me && t.finished() {
                        l.toast(format!("„{}“ ist erledigt.", t.title), MsgKind::Success, Some(Act::Page(Page::Tasks)));
                    }
                }
                (Some("m"), Some("review")) => {
                    let Some(r) = roles::read::<Review>(v) else { continue };
                    if new && r.reviewers.contains(&me) {
                        l.toast(format!("{who} bittet dich, „{}“ zu prüfen.", r.title), MsgKind::Prompt, Some(Act::Page(Page::Reviews)));
                    } else if r.by == me && r.votes.last().is_some_and(|v| v.by == by) {
                        l.toast(format!("„{}“: {} ({who}).", r.title, r.state.label()), MsgKind::Info, Some(Act::Page(Page::Reviews)));
                    }
                }
                (Some("m"), Some("own")) => {
                    let Some(o) = roles::read::<Ownership>(v) else { continue };
                    if o.requests.iter().any(|r| r.0 == by) && l.may(roles::Perm::AssignTasks, None) {
                        l.toast(format!("{who} bittet um Zugriff auf „{}“.", scope_label(l, &o.scope)), MsgKind::Prompt, Some(Act::Page(Page::People)));
                    } else if o.owners.contains(&me) && o.status == Work::Assigned {
                        l.toast(format!("„{}“ ist dir zugewiesen.", scope_label(l, &o.scope)), MsgKind::Prompt, Some(Act::Page(Page::People)));
                    }
                }
                (Some("m"), Some("note")) if new => {
                    let Some(n) = roles::read::<Note>(v) else { continue };
                    if n.at.to.key().is_some_and(|k| roles::owners(&l.rep.view, k).contains(&me)) {
                        l.toast(format!("{who} hat etwas angemerkt: {}", n.text.chars().take(80).collect::<String>()), MsgKind::Prompt, Some(Act::Page(Page::Notes)));
                    }
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------ presence

    /// Where this window's documents are seen from.
    pub fn collab_view(&self) -> ViewState {
        let (r, t) = (self.camera.rot, self.camera.target);
        let asm = self.asm.as_ref().filter(|a| a.editing.is_none());
        ViewState {
            doc: asm.map_or(self.data.uid.clone(), |a| a.data.uid.clone()),
            rot: [r.x, r.y, r.z, r.w],
            target: [t.x, t.y, t.z],
            scale: self.camera.scale,
            perspective: self.camera.perspective,
            section: self.section.map(|s| (s.plane, s.offset, s.flip)),
            explode: asm.filter(|a| a.exploded).map(|a| a.explode),
        }
    }

    /// Looks at the model the way somebody else does (or a bookmark says).
    pub fn collab_look(&mut self, v: &ViewState) {
        let here = self.collab_view();
        if v.doc != here.doc && !self.collab_open_doc(&v.doc) {
            return;
        }
        let q = glam::DQuat::from_xyzw(v.rot[0], v.rot[1], v.rot[2], v.rot[3]);
        let t = V3::from_array(v.target);
        if !q.is_finite() || q.length_squared() < 0.5 || !t.is_finite() || !v.scale.is_finite() || v.scale <= 0.0 {
            return;
        }
        self.camera.rot = q.normalize();
        self.camera.target = t;
        self.camera.scale = v.scale;
        self.camera.perspective = v.perspective;
        self.fit_pending = false;
        self.section = v.section.map(|(plane, offset, flip)| SectionView { plane, offset, flip });
        if let Some(a) = self.asm.as_mut().filter(|a| a.editing.is_none()) {
            let f = v.explode.unwrap_or(a.explode);
            if a.exploded != v.explode.is_some() || (a.exploded && a.explode != f) {
                a.exploded = v.explode.is_some();
                a.explode = f;
                self.asm_regenerate(false);
            }
        }
    }

    /// Shows the assembly or one of its parts. False when that is not possible now.
    pub fn collab_open_doc(&mut self, doc: &str) -> bool {
        if self.busy() {
            self.say("Zuerst die laufende Bearbeitung abschließen.", MsgKind::Warning);
            return false;
        }
        let Some(a) = &self.asm else { return self.data.uid == doc };
        if a.editing.is_some() {
            if self.data.uid == doc {
                return true;
            }
            self.asm_return();
        }
        let Some(a) = &self.asm else { return false };
        if a.data.uid == doc {
            return true;
        }
        let Some(name) = a.data.parts.iter().find(|p| p.data.uid == doc).map(|p| p.data.name.clone()) else { return false };
        let Some(c) = a.data.components.iter().find(|c| c.part == name).map(|c| c.id) else { return false };
        self.asm_open_part(c);
        self.fit_pending = false;
        self.data.uid == doc
    }

    /// The entity something picked in the graphics window belongs to.
    pub fn collab_key_of(&self, p: Pick) -> Option<Key> {
        let id = self.owner(p)?;
        match &self.asm {
            Some(a) if a.editing.is_none() => Some(if a.data.component(id).is_some() { format!("d/{}/c/{id}", a.data.uid) } else { format!("d/{}/f/{id}", a.data.uid) }),
            _ => Some(format!("d/{}/f/{id}", self.data.uid)),
        }
    }

    fn collab_presence(&mut self, l: &mut Live) {
        if l.follow.is_some() {
            self.collab_follow(l);
        }
        if !l.online() || !l.opened {
            return;
        }
        let v = self.collab_view();
        let sel = self
            .selection
            .iter()
            .take(12)
            .filter_map(|p| {
                let t = &self.displayed().topo;
                let (at, kind) = match p {
                    Pick::Face(f) => (t.faces.get(*f)?.center, 1),
                    Pick::Edge(e) => {
                        let c = &t.chains.get(*e)?.points;
                        (*c.get(c.len() / 2)?, 2)
                    }
                    _ => (V3::ZERO, 0),
                };
                Some((self.collab_key_of(*p)?, at.to_array(), kind))
            })
            .collect();
        let p = Presence {
            doc: v.doc.clone(),
            comp: self.asm.as_ref().and_then(|a| a.editing.as_ref()).map(|e| e.comp),
            editing: l.holding().map(str::to_string),
            tool: if self.sketch.is_some() { "Skizze".into() } else { self.editor.as_ref().map(|e| e.feature.name.clone()).unwrap_or_default() },
            view: Some(v),
            cursor: l.cursor.map(|c| c.to_array()),
            sel,
            idle: l.active_at.elapsed() > Duration::from_secs(300),
            follows: l.follow.clone(),
            presents: l.presents,
        };
        if l.set_presence(&p) {
            l.client.presence(p);
        }
    }

    fn collab_follow(&mut self, l: &mut Live) {
        let Some(u) = l.follow.clone() else { return };
        let Some(num) = l.peers.iter().find(|p| p.user == u && p.online).map(|p| p.num) else {
            let n = l.name_of(&u);
            l.follow = None;
            l.toast(format!("{n} ist nicht mehr verbunden; die Ansicht gehört wieder dir."), MsgKind::Info, None);
            return;
        };
        let Some(v) = l.presences.get(&num).and_then(|p| p.0.view.clone()) else { return };
        if v != self.collab_view() && !self.busy() {
            self.collab_look(&v);
        }
    }

    // ------------------------------------------------------------ voice

    fn voice_settings(&self) -> Settings {
        let p = &self.collab.prefs;
        Settings { push: p.push, input: p.input.clone(), output: p.output.clone(), mic_gain: p.mic_gain, volume: p.volume, noise: p.noise, echo: p.echo, gate: p.gate, ..Default::default() }
    }

    /// Goes into a voice channel (None: leaves). The microphone stays off until it is switched
    /// on there.
    pub fn collab_talk(&mut self, chan: Option<String>) {
        let Some(mut l) = self.collab.live.take() else { return };
        l.talk = chan;
        if l.talk.is_none() {
            l.voice = None;
            if let Ok(mut v) = l.client.voice_in.lock() {
                *v = None;
            }
        } else if l.voice.is_none() {
            let (tx, rx) = voice::channel();
            let line = l.client.line();
            let send = move |b: Vec<u8>| {
                if let Some(c) = line.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    // full or gone: speech that comes late is of no use
                    let _ = c.send_datagram(b.into());
                }
            };
            match Voice::start(self.voice_settings(), self.collab.audio.clone().unwrap_or(Audio::System), rx, send) {
                Ok(v) => {
                    l.voice = Some(v);
                    if let Ok(mut v) = l.client.voice_in.lock() {
                        *v = Some(tx);
                    }
                }
                Err(e) => {
                    l.talk = None;
                    l.toast(format!("Sprache geht nicht: {e}"), MsgKind::Error, None);
                }
            }
        }
        self.collab_voice_state(&mut l);
        self.collab.live = Some(l);
    }

    fn collab_voice_state(&mut self, l: &mut Live) {
        let (muted, deaf) = l.voice.as_ref().map_or((true, false), |v| {
            let s = v.settings.lock().unwrap_or_else(|e| e.into_inner());
            (!s.mic || s.muted, s.deaf)
        });
        l.client.send(Up::Voice { chan: l.talk.clone(), muted, deaf });
    }

    /// Changes something about the sound and tells the others whether they can hear one.
    pub fn collab_sound(&mut self, f: impl FnOnce(&mut Settings)) {
        let Some(mut l) = self.collab.live.take() else { return };
        if let Some(v) = &l.voice {
            v.change(f);
        }
        self.collab_voice_state(&mut l);
        self.collab.live = Some(l);
    }

    /// Follows up on a notice.
    pub fn collab_act(&mut self, a: Act) {
        match a {
            Act::Show(k) => self.collab_find(&k),
            Act::View(v) => self.collab_look(&v),
            Act::Follow(u) => {
                if let Some(l) = &mut self.collab.live {
                    l.follow = Some(u);
                }
            }
            Act::Talk(c) => {
                self.collab_talk(Some(c));
                self.collab.show = true;
                self.collab.page = Page::Voice;
            }
            Act::Page(p) => {
                self.collab.show = true;
                self.collab.page = p;
            }
            Act::Chat(c) => {
                self.collab.chat.chan = c;
                self.collab.show = true;
                self.collab.page = Page::Chat;
            }
            Act::Conflicts => {
                self.collab.show = true;
                self.collab.page = Page::Conflicts;
            }
            Act::HandLock(key, to) => {
                if let Some(l) = &self.collab.live {
                    if l.holding() == Some(&key) {
                        self.say("Zuerst die eigene Bearbeitung abschließen, dann geht die Sperre weiter.", MsgKind::Warning);
                    }
                    if let Some(l) = &self.collab.live {
                        l.client.send(Up::MoveLock { key, to });
                    }
                }
            }
        }
    }

    /// Selects and shows an entity.
    pub fn collab_find(&mut self, key: &str) {
        if let Some(d) = key.strip_prefix("D/") {
            self.collab_open_doc(d);
            return;
        }
        let Some(doc) = doc_of(key).map(str::to_string) else { return };
        if !self.collab_open_doc(&doc) {
            return;
        }
        if let Some(id) = key.rsplit('/').next().and_then(|i| i.parse::<u64>().ok()) {
            self.tree_selection = vec![id];
            self.selection = vec![Pick::Feature(id)];
            self.zoom_to(&[Pick::Feature(id)]);
        }
    }
}

/// A scope of rights or assignments as people call it.
pub fn scope_label(l: &Live, scope: &str) -> String {
    if scope == roles::ALL {
        return "ganzes Projekt".into();
    }
    if let Some(a) = scope.strip_prefix("area/").and_then(|a| roles::one::<Area>(&l.rep.view, "area", a)) {
        return a.name;
    }
    crate::collab::project::label(&l.rep.view, scope)
}

impl Live {
    /// Whether the presence differs from what was sent last.
    fn set_presence(&mut self, p: &Presence) -> bool {
        let new = self.presence_sent() != Some(p);
        if new {
            self.remember_presence(p.clone());
        }
        new
    }
    /// The state in words, for the status bar.
    pub fn state_label(&self) -> String {
        match &self.state {
            State::Connecting => "Verbindet …".into(),
            State::Waiting => "Wartet auf den Host".into(),
            State::Online if !self.rep.synced => "Gleicht ab …".into(),
            State::Online => "Verbunden".into(),
            State::Lost { next, .. } => format!("Getrennt, neuer Versuch in {} s", next.saturating_duration_since(Instant::now()).as_secs()),
            State::Refused(_) => "Abgelehnt".into(),
            State::Ended(_) => "Beendet".into(),
        }
    }
}
