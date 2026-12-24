//! A participant's copy of the project: what the host confirmed, the own changes it has not
//! answered yet, and the result of both. Knows nothing of the network or the window.

use super::authority::{Clash, Reject, Why};
use super::entity::*;
use super::journal::{seal, unseal, Blobs, Head};
use super::project::Edit;
use super::proto::Down;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub txn: Txn,
    /// made without a connection: only sent after the person has looked at it
    pub offline: bool,
    pub time: u64,
    /// values the changes were made from
    pub from: Vec<Option<Ent>>,
}

/// Work that is not in the project: refused, made offline, or found after a crash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub pending: Pending,
    pub reject: Option<Reject>,
    /// found again after the program ended without an answer
    pub recovered: bool,
}

impl Draft {
    pub fn id(&self) -> &str {
        &self.pending.txn.id
    }
}

/// How one entry of a refused change is settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Choice {
    /// my version replaces the current one, knowingly
    Mine,
    /// the current one stays
    Theirs,
    /// put together, my values where both changed the same
    Both,
}

#[derive(Default)]
pub struct Replica {
    pub me: Uid,
    /// what the host confirmed
    pub base: Store,
    /// with the own unanswered changes
    pub view: Store,
    pub seq: u64,
    pub rev: u64,
    pub pending: VecDeque<Pending>,
    /// newest first
    pub history: VecDeque<Head2>,
    /// shapes the host got, to compare with
    pub geo: HashMap<Uid, (u64, GeoSig)>,
    incoming: Option<Store>,
    /// everything up to the host's last commit has arrived
    pub synced: bool,
    /// where pending changes are kept until they are answered
    dir: Option<PathBuf>,
}

/// An entry of the activity list.
#[derive(Clone, Debug, PartialEq)]
pub struct Head2 {
    pub seq: u64,
    pub rev: u64,
    pub id: Uid,
    pub by: Uid,
    pub time: u64,
    pub label: String,
    pub origin: Origin,
    pub keys: Vec<Key>,
}

impl From<&Head> for Head2 {
    fn from(h: &Head) -> Self {
        Head2 { seq: h.seq, rev: h.rev, id: h.id.clone(), by: h.by.clone(), time: h.time, label: h.label.clone(), origin: h.origin.clone(), keys: h.keys.clone() }
    }
}

/// What a message changed.
#[derive(Debug, Default)]
pub struct Effect {
    /// entries whose value is another now
    pub keys: Vec<Key>,
    /// what they were before
    pub old: HashMap<Key, Option<Ent>>,
    /// the whole project was sent anew
    pub all: bool,
    /// the copy no longer matches the host: ask for everything
    pub resync: bool,
    pub refused: Option<Draft>,
    pub saved: Option<Uid>,
    /// the commit that came in, when it is somebody else's
    pub by: Option<(Uid, String, bool)>,
}

const HISTORY: usize = 500;

impl Replica {
    pub fn new(me: &str, dir: Option<PathBuf>) -> Replica {
        Replica { me: me.into(), dir, ..Default::default() }
    }

    pub fn have(&self) -> Option<(u64, Sum)> {
        (!self.base.is_empty()).then(|| (self.seq, self.base.sum()))
    }

    /// Turns edits into a transaction, applies them to the own view and keeps them on disk until
    /// the host has answered. None when nothing changes.
    ///
    /// `stale`: entries others changed that the window did not show yet, as it still shows them.
    /// The edits were made from those, so the host merges them instead of overwriting.
    pub fn edit(&mut self, label: &str, edits: Vec<Edit>, stale: &HashMap<Key, Option<Ent>>, blobs: &Blobs, offline: bool) -> Result<Option<Txn>, String> {
        let id = new_uid();
        let mut ops = vec![];
        let mut from = vec![];
        for e in edits {
            let cur = stale.get(&e.key).cloned().unwrap_or_else(|| self.view.get(&e.key).cloned());
            let base = match &cur {
                None => Base::New,
                Some(c) if self.pending.iter().any(|p| p.txn.id == c.txn) => Base::Txn(c.txn.clone()),
                Some(c) => Base::Ver(c.ver),
            };
            match e.val {
                Some(v) => {
                    let v = blobs.shrink(&e.key, Arc::new(v))?;
                    if e.after.is_none() && cur.as_ref().is_some_and(|c| c.val == v) {
                        continue;
                    }
                    ops.push(Op::Put { key: e.key, val: v, base, after: e.after, soft: e.soft });
                }
                None if cur.is_some() => ops.push(Op::Del { key: e.key, base }),
                None => continue,
            }
            from.push(cur);
        }
        if ops.is_empty() {
            return Ok(None);
        }
        let txn = Txn { id, seen: self.seq, label: label.into(), ops, force: false, merge: None };
        self.queue(txn.clone(), from, offline);
        Ok(Some(txn))
    }

    /// Takes a ready transaction as an own pending change.
    pub fn queue(&mut self, txn: Txn, from: Vec<Option<Ent>>, offline: bool) {
        overlay(&mut self.view, &txn, &self.me);
        let p = Pending { txn, offline, time: now_ms(), from };
        self.keep(&p);
        self.pending.push_back(p);
    }

    fn file(&self, id: &str) -> Option<PathBuf> {
        let ok = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric());
        self.dir.as_ref().filter(|_| ok).map(|d| d.join(format!("{id}.pending")))
    }
    fn keep(&self, p: &Pending) {
        if let Some(f) = self.file(&p.txn.id) {
            // failing here only means a crash could lose what the host has not confirmed
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            if let Ok(b) = seal(p) {
                let _ = crate::model::fileio::write_atomic(f, b);
            }
        }
    }
    fn forget(&self, id: &str) {
        if let Some(f) = self.file(id) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// Changes an earlier run left without an answer.
    pub fn leftovers(dir: &Path) -> Vec<Draft> {
        let mut l: Vec<Draft> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "pending"))
            .filter_map(|e| unseal::<Pending>(&std::fs::read(e.path()).ok()?).ok())
            .map(|pending| Draft { pending, reject: None, recovered: true })
            .collect();
        l.sort_by_key(|d| d.pending.time);
        l
    }

    /// The view's entries for `keys` from the confirmed state and the unanswered changes.
    fn refresh(&mut self, keys: &HashSet<Key>) -> (Vec<Key>, HashMap<Key, Option<Ent>>) {
        let mut out = vec![];
        let before: HashMap<Key, Option<Ent>> = keys.iter().map(|k| (k.clone(), self.view.get(k).cloned())).collect();
        for k in keys {
            match self.base.get(k) {
                Some(e) => self.view.insert(k, e.clone()),
                None => {
                    self.view.del(k);
                }
            }
        }
        for p in &self.pending {
            for o in p.txn.ops.iter().filter(|o| keys.contains(o.key())) {
                overlay_op(&mut self.view, o, &p.txn, &self.me);
            }
        }
        for (k, b) in &before {
            if self.view.get(k).map(|e| (&e.val, e.pos)) != b.as_ref().map(|e| (&e.val, e.pos)) {
                out.push(k.clone());
            }
        }
        out.sort();
        (out, before)
    }

    /// Applies a message of the host.
    pub fn apply(&mut self, m: &Down) -> Effect {
        let mut fx = Effect::default();
        match m {
            Down::State { seq, rev, sum, first, last, ents } => {
                if *first {
                    self.incoming = Some(Store::default());
                }
                let Some(s) = &mut self.incoming else { return fx };
                ents.iter().for_each(|(k, e)| s.insert(k, e.clone()));
                if !*last {
                    return fx;
                }
                let s = self.incoming.take().unwrap();
                if s.sum() != *sum || !s.verify() {
                    fx.resync = true;
                    return fx;
                }
                (self.base, self.seq, self.rev) = (s, *seq, *rev);
                // what the host has taken in meanwhile is answered
                let done: HashSet<Uid> = self.base.iter().map(|(_, e)| e.txn.clone()).collect();
                let gone: Vec<Uid> = self.pending.iter().filter(|p| done.contains(&p.txn.id)).map(|p| p.txn.id.clone()).collect();
                self.pending.retain(|p| !gone.contains(&p.txn.id));
                gone.iter().for_each(|g| self.forget(g));
                let before = std::mem::replace(&mut self.view, self.base.clone());
                for p in &self.pending {
                    overlay(&mut self.view, &p.txn, &self.me);
                }
                let keys: HashSet<&Key> = before.iter().chain(self.view.iter()).map(|x| x.0).collect();
                for k in keys {
                    let (a, b) = (before.get(k), self.view.get(k));
                    if a.map(|e| (&e.val, e.pos)) != b.map(|e| (&e.val, e.pos)) {
                        fx.keys.push(k.clone());
                        fx.old.insert(k.clone(), a.cloned());
                    }
                }
                fx.keys.sort();
                fx.all = true;
            }
            Down::Commit(c) => {
                if c.seq <= self.seq {
                    // came twice
                    return fx;
                }
                if c.seq != self.seq + 1 || !c.apply(&mut self.base) {
                    fx.resync = true;
                    return fx;
                }
                self.seq = c.seq;
                self.rev = c.rev;
                self.history.push_front(Head2 { seq: c.seq, rev: c.rev, id: c.id.clone(), by: c.by.clone(), time: c.time, label: c.label.clone(), origin: c.origin.clone(), keys: c.changes.iter().map(|x| x.key.clone()).take(200).collect() });
                self.history.truncate(HISTORY);
                for g in &c.geo {
                    self.geo.insert(g.doc.clone(), (c.seq, g.clone()));
                }
                let mut keys: HashSet<Key> = c.changes.iter().map(|x| x.key.clone()).collect();
                if let Some(i) = self.pending.iter().position(|p| p.txn.id == c.id) {
                    let p = self.pending.remove(i).unwrap();
                    keys.extend(p.txn.ops.iter().map(|o| o.key().to_string()));
                    self.forget(&c.id);
                    fx.saved = Some(c.id.clone());
                }
                if c.by != self.me {
                    fx.by = Some((c.by.clone(), c.label.clone(), c.is_cad()));
                }
                (fx.keys, fx.old) = self.refresh(&keys);
            }
            Down::Ack { id, .. } => {
                // the commit came before it; without one nothing had changed
                fx.saved = Some(id.clone());
                if let Some(i) = self.pending.iter().position(|p| p.txn.id == *id) {
                    let p = self.pending.remove(i).unwrap();
                    self.forget(id);
                    (fx.keys, fx.old) = self.refresh(&p.txn.ops.iter().map(|o| o.key().to_string()).collect());
                }
            }
            Down::Reject(r) => {
                if let Some(i) = self.pending.iter().position(|p| p.txn.id == r.id) {
                    let p = self.pending.remove(i).unwrap();
                    (fx.keys, fx.old) = self.refresh(&p.txn.ops.iter().map(|o| o.key().to_string()).collect());
                    fx.refused = Some(Draft { pending: p, reject: Some(r.clone()), recovered: false });
                } else {
                    // an undo or a restore: nothing of it was shown yet
                    let txn = Txn { id: r.id.clone(), seen: self.seq, label: String::new(), ops: vec![], force: false, merge: None };
                    fx.refused = Some(Draft { pending: Pending { txn, offline: false, time: now_ms(), from: vec![] }, reject: Some(r.clone()), recovered: false });
                }
            }
            Down::Synced { seq } => {
                if *seq == self.seq {
                    self.synced = true;
                } else {
                    fx.resync = true;
                }
            }
            _ => {}
        }
        fx
    }

    /// Everything not answered yet and made while connected: sent again after an interruption.
    /// The host recognises what it had already taken.
    pub fn unanswered(&self) -> Vec<Txn> {
        self.pending.iter().filter(|p| !p.offline).map(|p| p.txn.clone()).collect()
    }

    /// Takes the changes made offline out of the view: they become drafts.
    pub fn take_offline(&mut self) -> (Vec<Draft>, (Vec<Key>, HashMap<Key, Option<Ent>>)) {
        let (off, on): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|p| p.offline);
        self.pending = on.into();
        let keys: HashSet<Key> = off.iter().flat_map(|p| p.txn.ops.iter().map(|o| o.key().to_string())).collect();
        let keys = self.refresh(&keys);
        (off.into_iter().map(|pending| Draft { pending, reject: None, recovered: false }).collect(), keys)
    }

    /// Takes the newest change back that was made without a connection.
    pub fn undo_offline(&mut self) -> Option<(String, (Vec<Key>, HashMap<Key, Option<Ent>>))> {
        self.pending.back().filter(|p| p.offline)?;
        let p = self.pending.pop_back()?;
        self.forget(&p.txn.id);
        let keys = self.refresh(&p.txn.ops.iter().map(|o| o.key().to_string()).collect());
        Some((p.txn.label, keys))
    }

    /// Drops a draft for good: also its copy on the disk.
    pub fn discard(&self, d: &Draft) {
        self.forget(d.id());
    }

    /// Entries of a draft that somebody changed since it was made.
    pub fn overlaps(&self, d: &Draft) -> Vec<Clash> {
        let mut out = vec![];
        for (o, from) in d.pending.txn.ops.iter().zip(&d.pending.from) {
            let cur = self.base.get(o.key());
            let was = from.as_ref().map(|e| &e.val);
            if cur.map(|e| &e.val) == was {
                continue;
            }
            let mine = if let Op::Put { val, .. } = o { Some(val) } else { None };
            if cur.map(|e| &e.val) == mine {
                continue;
            }
            let fields = match (was, cur, mine) {
                (Some(b), Some(c), Some(m)) => merge3(b, &c.val, m, merge_rule(o.key())).err(),
                _ => Some(vec![]),
            };
            // merged without a question
            let Some(fields) = fields else { continue };
            let text = if cur.is_none() { "wurde inzwischen gelöscht" } else { "wurde inzwischen geändert" };
            out.push(Clash { key: o.key().into(), fields, base: was.cloned(), theirs: cur.map(|e| e.val.clone()), by: cur.map(|e| e.by.clone()).unwrap_or_default(), text: text.into() });
        }
        out
    }

    /// Makes a new transaction out of a draft against the project as it is now. `choose` settles
    /// entries both sides changed; without an answer the draft's entry is left out.
    pub fn again(&self, d: &Draft, choose: &HashMap<Key, Choice>, force: bool) -> Option<(Txn, Vec<Option<Ent>>)> {
        let mut ops = vec![];
        let mut from = vec![];
        let clash: HashSet<Key> = self.overlaps(d).into_iter().map(|c| c.key).collect();
        for (o, was) in d.pending.txn.ops.iter().zip(&d.pending.from) {
            let key = o.key().to_string();
            let cur = self.base.get(&key).cloned();
            if Self::taken(d) && was.is_none() && matches!(o, Op::Put { .. }) {
                // somebody numbered another new element alike: this one stays a new one, and
                // `project::renumber` gives it a free number
                ops.push(o.clone());
                from.push(None);
                continue;
            }
            let hit = clash.contains(&key);
            let c = choose.get(&key).copied().unwrap_or(if hit { Choice::Theirs } else { Choice::Both });
            if c == Choice::Theirs {
                continue;
            }
            let base = cur.as_ref().map_or(Base::New, |e| Base::Ver(e.ver));
            match o {
                Op::Del { .. } => {
                    if cur.is_none() {
                        continue;
                    }
                    ops.push(Op::Del { key, base });
                }
                Op::Put { val, after, soft, .. } => {
                    let val = match (was, &cur) {
                        (Some(b), Some(e)) if c == Choice::Both => Arc::new(merge_mine(&b.val, &e.val, val, merge_rule(&key))),
                        _ => val.clone(),
                    };
                    // a feature somebody deleted comes back at the end of the list
                    let after = if cur.is_none() && after.is_none() { Some(Some(format!("{}~", group(&key)))) } else { after.clone() };
                    if cur.as_ref().is_some_and(|e| e.val == val) && after.is_none() {
                        continue;
                    }
                    ops.push(Op::Put { key, val, base, after, soft: *soft });
                }
            }
            from.push(cur);
        }
        if ops.is_empty() {
            return None;
        }
        Some((Txn { id: new_uid(), seen: self.seq, label: d.pending.txn.label.clone(), ops, force, merge: d.pending.txn.merge.clone() }, from))
    }

    /// Whether a refusal can be answered by giving new elements other numbers.
    pub fn taken(d: &Draft) -> bool {
        d.reject.as_ref().is_some_and(|r| r.why == Why::Taken)
    }

    // ------------------------------------------------------------ copy on disk

    /// Only what the host confirmed, for saving it on another thread.
    pub fn confirmed(&self) -> Replica {
        Replica { me: self.me.clone(), base: self.base.clone(), seq: self.seq, rev: self.rev, ..Default::default() }
    }
    pub fn save(&self, p: &Path) -> Result<(), String> {
        let c = Cache { me: self.me.clone(), seq: self.seq, rev: self.rev, ents: self.base.iter().map(|(k, e)| (k.clone(), e.clone())).collect() };
        super::auth::write_private(p, &seal(&c)?)
    }
    /// Reads the copy of an earlier visit; a damaged one is as good as none.
    pub fn load(&mut self, p: &Path) -> bool {
        let Ok(c) = std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| unseal::<Cache>(&b)) else { return false };
        let mut s = Store::default();
        c.ents.iter().for_each(|(k, e)| s.insert(k, e.clone()));
        if c.me != self.me || !s.verify() {
            return false;
        }
        (self.view, self.base, self.seq, self.rev) = (s.clone(), s, c.seq, c.rev);
        true
    }
}

#[derive(Serialize, Deserialize)]
struct Cache {
    me: Uid,
    seq: u64,
    rev: u64,
    ents: Vec<(Key, Ent)>,
}

fn overlay(s: &mut Store, t: &Txn, me: &str) {
    t.ops.iter().for_each(|o| overlay_op(s, o, t, me));
}

fn overlay_op(s: &mut Store, o: &Op, t: &Txn, me: &str) {
    match o {
        Op::Put { key, val, after, .. } => {
            let pos = match (after, s.get(key)) {
                (Some(a), _) => s.place(group(key), a.as_deref(), t.seen, &|b| b == me),
                (None, Some(e)) => e.pos,
                (None, None) => s.place(group(key), Some("~"), u64::MAX, &|_| true),
            };
            let ver = s.get(key).map_or(0, |e| e.ver);
            s.put(key, val.clone(), pos, ver, me, &t.id);
        }
        Op::Del { key, .. } => {
            s.del(key);
        }
    }
}

/// Like `merge3`, but where both sides changed the same place mine is taken: only after the
/// person has decided so.
pub fn merge_mine(base: &Value, theirs: &Value, mine: &Value, rule: MergeRule) -> Value {
    match merge3(base, theirs, mine, rule) {
        Ok(v) => v,
        Err(_) => match (base.as_object(), theirs.as_object(), mine.as_object()) {
            (Some(b), Some(t), Some(m)) => {
                let mut out = t.clone();
                for k in b.keys().chain(m.keys()) {
                    if b.get(k) != m.get(k) {
                        match m.get(k) {
                            Some(v) => {
                                let v = match (b.get(k), t.get(k)) {
                                    (Some(x), Some(y)) if rule == MergeRule::Deep => merge_mine(x, y, v, rule),
                                    _ => v.clone(),
                                };
                                out.insert(k.clone(), v);
                            }
                            None => {
                                out.remove(k);
                            }
                        }
                    }
                }
                Value::Object(out)
            }
            _ => mine.clone(),
        },
    }
}
