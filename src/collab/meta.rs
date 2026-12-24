//! Everything in a session that is not CAD data: people, roles, assignments, tasks, messages,
//! annotations, reviews, versions. Each is one entity `m/<kind>/<id>`, so it is synchronised,
//! journalled and restored like the model.

use super::entity::*;
use super::roles::Perm;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn yes() -> bool {
    true
}

macro_rules! named {
    ($(#[$m:meta])* $t:ident { $($v:ident $label:literal,)* }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $t { $($v,)* }
        impl $t {
            pub const ALL: &'static [$t] = &[$($t::$v,)*];
            pub fn label(self) -> &'static str { match self { $($t::$v => $label,)* } }
        }
    };
}

named!(PersonState { Waiting "Wartet auf Einlass", Member "Mitglied", Removed "Entfernt", });

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub id: Uid,
    pub name: String,
    pub color: [u8; 3],
    pub role: String,
    pub state: PersonState,
    #[serde(default)]
    pub team: String,
    #[serde(default)]
    pub joined: u64,
    #[serde(default)]
    pub seen: u64,
}

impl Person {
    pub fn initials(&self) -> String {
        let mut w = self.name.split_whitespace().filter_map(|w| w.chars().next());
        [w.next(), w.next_back()].into_iter().flatten().collect::<String>().to_uppercase()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Role {
    pub id: String,
    pub name: String,
    /// nobody changes the role of somebody ranked as high as himself
    pub rank: u8,
    /// changes to the model only in assigned areas
    pub assigned_only: bool,
    #[serde(default)]
    pub builtin: bool,
    pub perms: Vec<Perm>,
}

/// An exception for one person (`who` = id) or role (`role:<id>`) in one scope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub id: Uid,
    pub who: String,
    pub scope: String,
    pub allow: Vec<Perm>,
    pub deny: Vec<Perm>,
}

/// A named part of the project ("Linker Flügel"): documents, components and further areas.
/// SolidWork's assemblies are flat, so this is what stands for a subassembly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub id: Uid,
    pub name: String,
    #[serde(default)]
    pub parent: Option<Uid>,
    /// scopes: `D/<doc>` or `d/<doc>/c/<id>`
    pub members: Vec<String>,
}

named!(Work {
    Unassigned "Nicht zugewiesen",
    Assigned "Zugewiesen",
    InProgress "In Arbeit",
    Blocked "Blockiert",
    AwaitingReview "Wartet auf Prüfung",
    ChangesRequested "Änderung verlangt",
    Approved "Freigegeben",
    Completed "Abgeschlossen",
});

named!(Priority { Low "Niedrig", Normal "Normal", High "Hoch", Urgent "Dringend", });

named!(Maturity {
    Concept "Konzept",
    Draft "Entwurf",
    Detailed "Ausgearbeitet",
    Verified "Geprüft",
    Ready "Fertigungsreif",
});

/// Who answers for a part of the project. Has nothing to do with who is editing it now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ownership {
    pub scope: String,
    pub owners: Vec<Uid>,
    pub status: Work,
    #[serde(default)]
    pub due: Option<u64>,
    #[serde(default = "normal")]
    pub priority: Priority,
    #[serde(default)]
    pub maturity: Option<Maturity>,
    /// people who may work here until the time given
    #[serde(default)]
    pub guests: Vec<(Uid, u64)>,
    /// people who asked for access: who, until when they need it, why
    #[serde(default)]
    pub requests: Vec<(Uid, u64, String)>,
}

fn normal() -> Priority {
    Priority::Normal
}

impl Ownership {
    pub fn new(scope: &str) -> Ownership {
        Ownership { scope: scope.into(), owners: vec![], status: Work::Unassigned, due: None, priority: Priority::Normal, maturity: None, guests: vec![], requests: vec![] }
    }
    pub fn has(&self, user: &str, now: u64) -> bool {
        self.owners.iter().any(|o| o == user) || self.guests.iter().any(|(g, t)| g == user && *t > now)
    }
}

/// What a message, task or annotation points at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    /// a document, component, feature, parameter, sheet …
    Entity(Key),
    /// a face of a feature's document: a point on it and its normal in the part, the feature
    Face { key: Key, p: [f64; 3], n: [f64; 3], owner: Option<u64> },
    Edge { key: Key, p: [f64; 3] },
    /// a corner or a free point
    Point { key: Key, p: [f64; 3] },
    /// a measured value between two points
    Measure { key: Key, a: [f64; 3], b: [f64; 3], text: String },
    Task(Uid),
    Annotation(Uid),
    Revision(u64),
    /// a camera position, with its section and exploded view
    View(ViewState),
    /// an attached file or picture: content hash, name, size
    File { hash: String, name: String, size: u64 },
}

/// A target with what it looked like when it was attached, to notice when it is out of date.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub to: Target,
    pub label: String,
    /// version of the entity then
    #[serde(default)]
    pub ver: u64,
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub view: Option<ViewState>,
}

impl Target {
    pub fn key(&self) -> Option<&str> {
        match self {
            Target::Entity(k) | Target::Face { key: k, .. } | Target::Edge { key: k, .. } | Target::Point { key: k, .. } | Target::Measure { key: k, .. } => Some(k),
            _ => None,
        }
    }
}

/// How a link stands to the project now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fresh {
    Current,
    /// it still exists but was changed since
    Changed,
    Gone,
}

/// The newest change of what a target shows.
pub fn version(s: &Store, t: &Target) -> Option<u64> {
    let k = t.key()?;
    let e = s.get(k)?;
    let of = |d: &str| s.prefix(&format!("d/{d}/f/")).map(|x| x.1.ver).max().unwrap_or(0);
    // geometry changes with any feature of its document
    let geometry = !matches!(t, Target::Entity(_));
    Some(match doc_of(k) {
        // on a component: with its place and with the part behind it
        Some(_) if k.contains("/c/") && geometry => e.val["part"].as_str().map_or(0, of).max(e.ver),
        Some(d) if geometry || k.starts_with("D/") => of(d).max(e.ver),
        _ => e.ver,
    })
}

pub fn freshness(s: &Store, l: &Link) -> Fresh {
    if l.to.key().is_some() {
        let Some(ver) = version(s, &l.to) else { return Fresh::Gone };
        return if ver > l.ver { Fresh::Changed } else { Fresh::Current };
    }
    match &l.to {
        Target::Task(id) if s.get(&format!("m/task/{id}")).is_none() => Fresh::Gone,
        Target::Annotation(id) if s.get(&format!("m/note/{id}")).is_none() => Fresh::Gone,
        _ => Fresh::Current,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewState {
    /// document shown
    pub doc: Uid,
    pub rot: [f64; 4],
    pub target: [f64; 3],
    pub scale: f64,
    #[serde(default)]
    pub perspective: bool,
    /// section: datum plane, offset, side
    #[serde(default)]
    pub section: Option<(u64, f64, bool)>,
    /// factor of the exploded view
    #[serde(default)]
    pub explode: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: Uid,
    pub name: String,
    pub by: Uid,
    pub time: u64,
    pub view: ViewState,
}

named!(TaskKind {
    Task "Aufgabe",
    Issue "Problem",
    Change "Änderungsauftrag",
    Request "Komponentenanfrage",
    Milestone "Meilenstein",
    Checklist "Checkliste",
});

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: Uid,
    /// running number, given by the host
    #[serde(default)]
    pub no: u64,
    pub kind: TaskKind,
    pub title: String,
    #[serde(default)]
    pub text: String,
    pub status: Work,
    pub priority: Priority,
    #[serde(default)]
    pub assignees: Vec<Uid>,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    #[serde(default)]
    pub start: Option<u64>,
    #[serde(default)]
    pub due: Option<u64>,
    #[serde(default)]
    pub parent: Option<Uid>,
    /// tasks that have to be finished first
    #[serde(default)]
    pub needs: Vec<Uid>,
    #[serde(default)]
    pub checklist: Vec<Check>,
    /// acceptance criteria
    #[serde(default)]
    pub criteria: Vec<Check>,
    #[serde(default)]
    pub links: Vec<Link>,
    /// revision of the project when it was made, and when it was finished
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub done_rev: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub id: Uid,
    pub text: String,
    pub done: bool,
}

impl Task {
    pub fn new(kind: TaskKind, title: &str) -> Task {
        Task {
            id: new_uid(),
            no: 0,
            kind,
            title: title.into(),
            text: String::new(),
            status: Work::Unassigned,
            priority: Priority::Normal,
            assignees: vec![],
            by: String::new(),
            time: 0,
            start: None,
            due: None,
            parent: None,
            needs: vec![],
            checklist: vec![],
            criteria: vec![],
            links: vec![],
            rev: 0,
            done_rev: None,
        }
    }
    pub fn finished(&self) -> bool {
        matches!(self.status, Work::Completed | Work::Approved)
    }
    /// 0..1 from the check list, the criteria and the subtasks.
    pub fn progress(&self, all: &[Task]) -> f32 {
        if self.finished() {
            return 1.0;
        }
        let kids: Vec<f32> = all.iter().filter(|t| t.parent.as_deref() == Some(&self.id) && t.id != self.id && t.parent != Some(t.id.clone())).map(|t| if t.finished() { 1.0 } else { 0.0 }).collect();
        let checks = self.checklist.iter().chain(&self.criteria).map(|c| if c.done { 1.0 } else { 0.0 });
        let l: Vec<f32> = kids.into_iter().chain(checks).collect();
        if l.is_empty() {
            return if self.status == Work::AwaitingReview { 0.9 } else { 0.0 };
        }
        l.iter().sum::<f32>() / l.len() as f32
    }
    /// Tasks it still waits for.
    pub fn waits_for<'a>(&self, all: &'a [Task]) -> Vec<&'a Task> {
        all.iter().filter(|t| self.needs.contains(&t.id) && !t.finished()).collect()
    }
}

/// True when `needs` of the tasks contain a circle through `id`.
pub fn circular(tasks: &[Task], id: &str) -> bool {
    let mut todo: Vec<&str> = tasks.iter().filter(|t| t.id == id).flat_map(|t| t.needs.iter().map(String::as_str)).collect();
    let mut seen = std::collections::HashSet::new();
    while let Some(n) = todo.pop() {
        if n == id {
            return true;
        }
        if seen.insert(n) {
            todo.extend(tasks.iter().filter(|t| t.id == n).flat_map(|t| t.needs.iter().map(String::as_str)));
        }
    }
    false
}

/// A list of tasks to start from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub id: Uid,
    pub name: String,
    /// "task" or "review"
    pub kind: String,
    pub tasks: Vec<Task>,
}

named!(ChanKind {
    Global "Alle",
    Direct "Direktnachricht",
    Group "Gruppe",
    Team "Team",
    Component "Komponente",
    Task "Aufgabe",
    Note "Anmerkung",
    Review "Prüfung",
});

pub const GLOBAL: &str = "global";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub kind: ChanKind,
    /// who sees it; empty: everybody
    #[serde(default)]
    pub members: Vec<Uid>,
    /// the component, task, annotation or review it is about
    #[serde(default)]
    pub about: Option<String>,
    #[serde(default)]
    pub pinned: Vec<Uid>,
    #[serde(default = "yes")]
    pub voice: bool,
}

/// The id of the conversation of two people, the same whoever starts it.
pub fn direct_id(a: &str, b: &str) -> String {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    format!("dm.{a}.{b}")
}

/// The id of the conversation about something.
pub fn about_id(kind: &str, id: &str) -> String {
    format!("{kind}.{}", id.replace('/', "."))
}

impl Channel {
    pub fn sees(&self, user: &str) -> bool {
        self.members.is_empty() || self.members.iter().any(|m| m == user)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: Uid,
    pub chan: String,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    pub text: String,
    #[serde(default)]
    pub links: Vec<Link>,
    /// the message of whose thread it is part
    #[serde(default)]
    pub reply: Option<Uid>,
    /// people (ids) and roles (`role:<id>`) called
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default)]
    pub edited: Option<u64>,
    #[serde(default)]
    pub deleted: bool,
    /// sign → who
    #[serde(default)]
    pub reactions: BTreeMap<String, Vec<Uid>>,
    /// written by the session itself
    #[serde(default)]
    pub system: bool,
}

named!(NoteKind {
    Pin "Pin",
    Text "Text",
    Arrow "Pfeil",
    Freehand "Freihand",
    Region "Bereich",
    Face "Fläche",
    Edge "Kante",
    Dimension "Maß",
    Measure "Messung",
    Section "Schnitt",
    Picture "Bildschirmfoto",
    Sheet "Zeichnung",
});

/// An annotation: kept apart from the model, tied to it by its links.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: Uid,
    pub kind: NoteKind,
    pub text: String,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    pub color: [u8; 3],
    pub at: Link,
    /// its lines, in the coordinates of the document (millimetres on a sheet)
    #[serde(default)]
    pub lines: Vec<Vec<[f64; 3]>>,
    #[serde(default)]
    pub resolved: Option<(Uid, u64)>,
    /// earlier texts: who changed it, when, what it was
    #[serde(default)]
    pub history: Vec<(Uid, u64, String)>,
}

named!(ReviewState {
    Open "Offen",
    Approved "Freigegeben",
    Rejected "Abgelehnt",
    Changes "Änderung verlangt",
    Outdated "Überholt",
    Withdrawn "Zurückgezogen",
});

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vote {
    pub by: Uid,
    /// approve, reject, ask for changes
    pub verdict: ReviewState,
    pub text: String,
    pub time: u64,
}

/// A formal review of one exact revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub id: Uid,
    #[serde(default)]
    pub no: u64,
    pub title: String,
    #[serde(default)]
    pub text: String,
    /// what is reviewed (a scope)
    pub scope: String,
    /// project revision submitted
    #[serde(default)]
    pub rev: u64,
    /// checksum of everything in the scope at that revision: a later change does not match it
    #[serde(default)]
    pub sum: Sum,
    /// revision it is compared with
    #[serde(default)]
    pub from_rev: u64,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    pub reviewers: Vec<Uid>,
    /// approvals needed
    pub needed: u8,
    #[serde(default)]
    pub votes: Vec<Vote>,
    pub state: ReviewState,
    /// freezes the scope when approved, as ready for manufacturing
    #[serde(default)]
    pub release: bool,
    #[serde(default)]
    pub checklist: Vec<Check>,
    #[serde(default)]
    pub task: Option<Uid>,
}

/// Nobody changes what is frozen until it is opened again by a change order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Freeze {
    pub id: Uid,
    pub scope: String,
    pub reason: String,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    #[serde(default)]
    pub rev: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub id: Uid,
    pub name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    #[serde(default)]
    pub tags: Vec<String>,
    /// made by the host by itself
    #[serde(default)]
    pub auto: bool,
    #[serde(default)]
    pub released: bool,
}

/// A second line of the project, or an alternative of one component (`doc`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Branch {
    pub id: Uid,
    pub name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub doc: Option<Uid>,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    /// commit of the main line it starts from
    #[serde(default)]
    pub from: u64,
    /// commit of the main line it was last merged into
    #[serde(default)]
    pub merged: Option<u64>,
    /// large object with the branch's entities
    #[serde(default)]
    pub data: String,
    /// counts the changes of the branch
    #[serde(default)]
    pub ver: u64,
}

named!(PageKind {
    Decision "Entscheidung",
    Knowledge "Wissen",
    Standard "Norm / Vorgabe",
    Requirement "Fertigungsanforderung",
    Reference "Konstruktionsreferenz",
});

/// Decision log, knowledge base, standards, manufacturing requirements, reference library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub id: Uid,
    pub kind: PageKind,
    pub title: String,
    pub text: String,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
}

named!(ReportKind {
    Interference "Durchdringung",
    Simulation "Simulation",
    Measurement "Messung",
    Bom "Stückliste",
    Rules "Konstruktionsregeln",
});

/// A result everybody looks at, for the revision it was made with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub id: Uid,
    pub kind: ReportKind,
    pub title: String,
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub by: Uid,
    #[serde(default)]
    pub time: u64,
    #[serde(default)]
    pub rev: u64,
}

/// Settings of the running session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub name: String,
    pub host: Uid,
    #[serde(default)]
    pub paused: bool,
    #[serde(default = "yes")]
    pub chat: bool,
    #[serde(default = "yes")]
    pub voice: bool,
    /// changes whose features fail to regenerate are refused
    #[serde(default = "yes")]
    pub strict: bool,
    pub default_role: String,
    pub approval: bool,
    pub max_people: usize,
    /// minutes between automatic checkpoints (0: none)
    #[serde(default)]
    pub checkpoint_min: u64,
}

pub const SESSION: &str = "m/session/main";

/// The kinds a client may write, with the size a value may have.
pub const KINDS: [(&str, usize); 19] = [
    ("user", 2_000),
    ("role", 4_000),
    ("grant", 8_000),
    ("area", 64_000),
    ("own", 16_000),
    ("task", 64_000),
    ("tmpl", 256_000),
    ("chan", 32_000),
    ("msg", 32_000),
    ("note", 512_000),
    ("review", 64_000),
    ("freeze", 4_000),
    ("ver", 8_000),
    ("branch", 8_000),
    ("page", 256_000),
    ("report", 1_000_000),
    ("view", 4_000),
    ("session", 4_000),
    ("log", 4_000),
];

/// Colours that are told apart on light and dark backgrounds.
pub const COLORS: [[u8; 3]; 12] =
    [[214, 69, 65], [38, 122, 206], [32, 150, 83], [230, 126, 20], [142, 82, 190], [12, 150, 160], [200, 60, 140], [120, 130, 30], [90, 95, 210], [170, 95, 55], [70, 160, 220], [110, 110, 120]];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_progress_and_circles() {
        let mut a = Task::new(TaskKind::Task, "A");
        let mut b = Task::new(TaskKind::Task, "B");
        b.parent = Some(a.id.clone());
        a.checklist = vec![Check { id: "1".into(), text: "x".into(), done: true }];
        assert_eq!(a.progress(&[a.clone(), b.clone()]), 0.5);
        b.status = Work::Completed;
        assert_eq!(a.progress(&[a.clone(), b.clone()]), 1.0);
        a.needs = vec![b.id.clone()];
        assert!(!circular(&[a.clone(), b.clone()], &a.id));
        b.needs = vec![a.id.clone()];
        assert!(circular(&[a.clone(), b.clone()], &a.id));
        assert_eq!(direct_id("x", "a"), direct_id("a", "x"));
    }
}
