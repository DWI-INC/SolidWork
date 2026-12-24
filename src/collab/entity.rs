//! The shared project as entities: every feature, parameter, component, sheet, task or message is
//! one entry with a persistent key, a version and a place in its group.
//!
//! Keys: `D/<doc>` a document's header, `d/<doc>/f/<id>` a feature, `d/<doc>/p/<name>` a
//! parameter, `d/<doc>/x/<field>` a further field of the document, `d/<doc>/c/<id>` a component,
//! `d/<doc>/s/<sheet>` a drawing sheet, `m/<kind>/<id>` everything that is not CAD data.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

pub type Uid = String;
pub type Key = String;

/// 128 random bits as 26 characters of Crockford's base 32.
pub fn new_uid() -> Uid {
    let b: [u8; 16] = random();
    base32(&b)
}

pub fn random<const N: usize>() -> [u8; N] {
    use ring::rand::SecureRandom;
    let mut b = [0u8; N];
    // the system's generator only fails when the system itself is broken
    ring::rand::SystemRandom::new().fill(&mut b).expect("Zufallszahlen des Systems");
    b
}

const B32: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

pub fn base32(b: &[u8]) -> String {
    let mut out = String::new();
    let (mut acc, mut bits) = (0u32, 0);
    for &x in b {
        acc = (acc << 8) | x as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[(acc >> bits) as usize & 31] as char);
        }
    }
    if bits > 0 {
        out.push(B32[(acc << (5 - bits)) as usize & 31] as char);
    }
    out
}

/// Reads `base32` back; spaces and dashes are skipped, letters that look like digits count as them.
pub fn unbase32(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c.to_ascii_lowercase() {
            'o' => '0',
            'i' | 'l' => '1',
            c => c,
        };
        let v = B32.iter().position(|b| *b as char == c)? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The group a key is ordered in: everything up to its last '/'.
pub fn group(key: &str) -> &str {
    key.rfind('/').map_or("", |i| &key[..=i])
}

/// The document a key belongs to.
pub fn doc_of(key: &str) -> Option<&str> {
    let mut p = key.split('/');
    matches!(p.next(), Some("d" | "D")).then(|| p.next()).flatten()
}

pub fn is_meta(key: &str) -> bool {
    key.starts_with("m/")
}

/// True for a well-formed key: bounded, printable, no empty parts.
pub fn valid_key(key: &str) -> bool {
    let parts: Vec<&str> = key.split('/').collect();
    let shape = match parts[0] {
        "D" => parts.len() == 2,
        "d" => parts.len() == 4 && matches!(parts[2], "f" | "p" | "x" | "c" | "s" | "e" | "a"),
        "m" => parts.len() == 3,
        _ => false,
    };
    shape && key.len() <= 200 && parts.iter().all(|p| !p.is_empty() && !p.chars().any(char::is_control))
}

/// Order-independent checksum of all entities, updated with every change.
pub type Sum = [u64; 4];

fn entry_sum(key: &str, val: &Value, pos: f64) -> Sum {
    let mut c = ring::digest::Context::new(&ring::digest::SHA256);
    c.update(key.as_bytes());
    c.update(&[0]);
    c.update(&serde_json::to_vec(val).unwrap_or_default());
    c.update(&[0]);
    c.update(&pos.to_bits().to_be_bytes());
    let d = c.finish();
    std::array::from_fn(|i| u64::from_be_bytes(d.as_ref()[i * 8..i * 8 + 8].try_into().unwrap()))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ent {
    pub val: Arc<Value>,
    /// place in the group; the host decides it
    pub pos: f64,
    /// sequence number of the commit that changed it last
    pub ver: u64,
    /// who changed it last
    pub by: Uid,
    /// the transaction that changed it last
    pub txn: Uid,
    /// its part of the checksum (also sent when the value itself is withheld)
    pub sum: Sum,
}

#[derive(Clone, Debug, Default)]
pub struct Store {
    map: BTreeMap<Key, Ent>,
    sum: Sum,
}

fn add(a: &mut Sum, b: &Sum, sign: bool) {
    for (x, y) in a.iter_mut().zip(b) {
        *x = if sign { x.wrapping_add(*y) } else { x.wrapping_sub(*y) };
    }
}

impl Store {
    pub fn get(&self, key: &str) -> Option<&Ent> {
        self.map.get(key)
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&Key, &Ent)> {
        self.map.iter()
    }
    /// Checksum of the CAD entities (annotations, tasks and messages are not part of it: not
    /// everybody may see all of them).
    pub fn sum(&self) -> Sum {
        self.sum
    }
    pub fn prefix<'a>(&'a self, p: &'a str) -> impl Iterator<Item = (&'a Key, &'a Ent)> + 'a {
        self.map.range(p.to_string()..).take_while(move |(k, _)| k.starts_with(p))
    }
    /// The entries of a group in their order.
    pub fn ordered(&self, group: &str) -> Vec<(&Key, &Ent)> {
        let mut v: Vec<_> = self.map.range(group.to_string()..).take_while(|(k, _)| k.starts_with(group)).collect();
        v.sort_by(|a, b| a.1.pos.total_cmp(&b.1.pos).then_with(|| a.0.cmp(b.0)));
        v
    }
    pub fn put(&mut self, key: &str, val: Arc<Value>, pos: f64, ver: u64, by: &str, txn: &str) {
        let sum = entry_sum(key, &val, pos);
        self.insert(key, Ent { val, pos, ver, by: by.into(), txn: txn.into(), sum });
    }
    /// Takes an entry as it was sent, with its checksum.
    pub fn insert(&mut self, key: &str, e: Ent) {
        let sum = e.sum;
        if let Some(old) = self.map.insert(key.to_string(), e) {
            if !is_meta(key) {
                add(&mut self.sum, &old.sum, false);
            }
        }
        if !is_meta(key) {
            add(&mut self.sum, &sum, true);
        }
    }
    pub fn del(&mut self, key: &str) -> Option<Ent> {
        let e = self.map.remove(key)?;
        if !is_meta(key) {
            add(&mut self.sum, &e.sum, false);
        }
        Some(e)
    }
    /// The checksum computed from scratch: `false` when an entry or the running sum is damaged.
    pub fn verify(&self) -> bool {
        let mut s = Sum::default();
        for (k, e) in &self.map {
            if e.val.get("$hidden").is_none() && entry_sum(k, &e.val, e.pos) != e.sum {
                return false;
            }
            if !is_meta(k) {
                add(&mut s, &e.sum, true);
            }
        }
        s == self.sum
    }

    /// The place for a new entry of `group` behind `after` (None: in front). Entries that others
    /// put there since version `seen` come first, so two people adding features at the end of a
    /// part both keep their order of arrival.
    pub fn place(&self, group: &str, after: Option<&str>, seen: u64, own: &dyn Fn(&str) -> bool) -> f64 {
        let list = self.ordered(group);
        let mut i = match after {
            None => 0,
            Some(a) => match list.iter().position(|(k, _)| k.as_str() == a) {
                Some(i) => i + 1,
                // what it stood behind is gone: at the end
                None => list.len(),
            },
        };
        while i < list.len() && list[i].1.ver > seen && !own(&list[i].1.by) {
            i += 1;
        }
        match (i.checked_sub(1).map(|p| list[p].1.pos), list.get(i).map(|n| n.1.pos)) {
            (None, None) => 1.0,
            (Some(a), None) => a.floor() + 1.0,
            (None, Some(b)) => b - 1.0,
            (Some(a), Some(b)) => (a + b) * 0.5,
        }
    }

    /// True when the gaps of a group are too small to put something between two entries.
    pub fn crowded(&self, group: &str) -> bool {
        self.ordered(group).windows(2).any(|w| w[1].1.pos - w[0].1.pos < 1e-9)
    }
}

/// What an operation was made against.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Base {
    /// the entry did not exist
    New,
    /// version of the entry
    Ver(u64),
    /// the result of an own earlier transaction that is not acknowledged yet
    Txn(Uid),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Op {
    Put {
        key: Key,
        val: Arc<Value>,
        base: Base,
        /// new entries and moved ones: the entry they come behind (Some(None): the first)
        after: Option<Option<Key>>,
        /// only the solved placement of a component changed: the host decides it
        soft: bool,
    },
    Del { key: Key, base: Base },
}

impl Op {
    pub fn key(&self) -> &str {
        match self {
            Op::Put { key, .. } | Op::Del { key, .. } => key,
        }
    }
    pub fn base(&self) -> &Base {
        match self {
            Op::Put { base, .. } | Op::Del { base, .. } => base,
        }
    }
}

/// A set of operations that is accepted as a whole or not at all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Txn {
    /// made by the client: sending it twice does not apply it twice
    pub id: Uid,
    /// sequence number the client had seen
    pub seen: u64,
    pub label: String,
    pub ops: Vec<Op>,
    /// features that fail to regenerate are accepted (needs the permission to approve)
    #[serde(default)]
    pub force: bool,
    /// the branch these changes come from
    #[serde(default)]
    pub merge: Option<Uid>,
}

/// One entry changed by a commit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub key: Key,
    pub new: Option<Arc<Value>>,
    pub pos: f64,
    /// checksum of the new entry (zero when deleted)
    pub sum: Sum,
    /// a result of the solver, not of the person
    #[serde(default)]
    pub derived: bool,
    /// what was there before; not sent, clients have it
    #[serde(skip)]
    pub old: Option<Ent>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    Edit,
    /// takes back the transaction named
    Undo(Uid),
    /// puts back what the undo named took away
    Redo(Uid),
    Restore(u64),
    Merge(Uid),
    /// tasks, messages, annotations …
    Meta,
}

/// Size of a regenerated part: a client that gets something else has another kernel result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GeoSig {
    pub doc: Uid,
    pub volume: f64,
    pub faces: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Commit {
    /// running number of every commit
    pub seq: u64,
    /// revision of the CAD data: grows only when that changes
    pub rev: u64,
    pub id: Uid,
    pub by: Uid,
    pub time: u64,
    pub label: String,
    pub origin: Origin,
    pub changes: Vec<Change>,
    /// checksum of the CAD entities after this commit
    pub sum: Sum,
    #[serde(default)]
    pub geo: Vec<GeoSig>,
}

impl Commit {
    pub fn is_cad(&self) -> bool {
        self.changes.iter().any(|c| !is_meta(&c.key))
    }
    /// Applies the changes; false when the checksum afterwards is not the host's.
    pub fn apply(&self, s: &mut Store) -> bool {
        for c in &self.changes {
            match &c.new {
                Some(v) => s.insert(&c.key, Ent { val: v.clone(), pos: c.pos, ver: self.seq, by: self.by.clone(), txn: self.id.clone(), sum: c.sum }),
                None => {
                    s.del(&c.key);
                }
            }
        }
        s.sum() == self.sum
    }
    /// Applies the changes to the host's store and remembers what was there.
    pub fn apply_keep(&mut self, s: &mut Store) {
        for c in &mut self.changes {
            c.old = s.get(&c.key).cloned();
            match &c.new {
                Some(v) => {
                    s.put(&c.key, v.clone(), c.pos, self.seq, &self.by, &self.id);
                    c.sum = s.get(&c.key).unwrap().sum;
                }
                None => {
                    s.del(&c.key);
                    c.sum = Sum::default();
                }
            }
        }
        self.sum = s.sum();
    }
    /// Takes the changes back out of `s` (needs `old`): the state before this commit.
    pub fn revert(&self, s: &mut Store) {
        for c in self.changes.iter().rev() {
            match &c.old {
                Some(e) => s.insert(&c.key, e.clone()),
                None => {
                    s.del(&c.key);
                }
            }
        }
    }
}

/// How far two changes of one entry may be put together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeRule {
    /// only different fields of the entry (name, hidden, definition): a definition is never mixed
    Fields,
    /// also inside fields and lists of named things (drawings, tasks)
    Deep,
}

pub fn merge_rule(key: &str) -> MergeRule {
    match key.split('/').nth(2) {
        Some("s") => MergeRule::Deep,
        _ if is_meta(key) => MergeRule::Deep,
        Some("x") if key.ends_with("/views") || key.ends_with("/annots") || key.ends_with("/annot_groups") || key.ends_with("/combos") => MergeRule::Deep,
        _ => MergeRule::Fields,
    }
}

/// Three-way merge: `Err` lists the places both sides changed differently.
pub fn merge3(base: &Value, a: &Value, b: &Value, rule: MergeRule) -> Result<Value, Vec<String>> {
    let mut bad = vec![];
    let v = merge_at(base, a, b, rule, 0, "", &mut bad);
    if bad.is_empty() {
        Ok(v)
    } else {
        Err(bad)
    }
}

fn ident(v: &Value) -> Option<String> {
    let o = v.as_object()?;
    ["uid", "id", "name", "key"].iter().find_map(|k| o.get(*k)).map(|x| x.to_string())
}

/// The elements of a list by their identity, when every one has its own.
fn by_ident(v: &Value) -> Option<Vec<(String, &Value)>> {
    let l: Option<Vec<_>> = v.as_array()?.iter().map(|x| ident(x).map(|i| (i, x))).collect();
    let l = l?;
    let mut n: Vec<&String> = l.iter().map(|x| &x.0).collect();
    n.sort();
    n.windows(2).all(|w| w[0] != w[1]).then_some(l)
}

fn merge_at(base: &Value, a: &Value, b: &Value, rule: MergeRule, depth: usize, path: &str, bad: &mut Vec<String>) -> Value {
    if a == b || b == base {
        return a.clone();
    }
    if a == base {
        return b.clone();
    }
    if rule == MergeRule::Deep || depth == 0 {
        if let (Some(bo), Some(ao), Some(co)) = (base.as_object(), a.as_object(), b.as_object()) {
            let mut out = serde_json::Map::new();
            let keys: std::collections::BTreeSet<&String> = bo.keys().chain(ao.keys()).chain(co.keys()).collect();
            for k in keys {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                let (x, y, z) = (bo.get(k), ao.get(k), co.get(k));
                let v = match (y, z) {
                    (Some(y), Some(z)) => Some(merge_at(x.unwrap_or(&Value::Null), y, z, rule, depth + 1, &p, bad)),
                    // removed on one side: only when the other left it alone
                    (Some(y), None) if x.is_none() => Some(y.clone()),
                    (None, Some(z)) if x.is_none() => Some(z.clone()),
                    (y, z) => {
                        if let Some(kept) = y.or(z).filter(|v| Some(*v) != x) {
                            bad.push(p);
                            Some(kept.clone())
                        } else {
                            None
                        }
                    }
                };
                if let Some(v) = v {
                    out.insert(k.clone(), v);
                }
            }
            return Value::Object(out);
        }
    }
    if rule == MergeRule::Deep {
        if let (Some(bl), Some(al), Some(cl)) = (by_ident(base), by_ident(a), by_ident(b)) {
            let find = |l: &[(String, &Value)], i: &str| l.iter().find(|x| x.0 == i).map(|x| x.1.clone());
            let mut out = vec![];
            for (i, y) in &al {
                let p = format!("{path}[{i}]");
                match (find(&bl, i), find(&cl, i)) {
                    (Some(x), Some(z)) => out.push(merge_at(&x, y, &z, rule, depth + 1, &p, bad)),
                    // both added something under the same name
                    (None, Some(z)) => {
                        if *y != &z {
                            bad.push(p);
                        }
                        out.push((*y).clone());
                    }
                    (Some(x), None) if x == **y => {}
                    (Some(_), None) => {
                        bad.push(p);
                        out.push((*y).clone());
                    }
                    (None, None) => out.push((*y).clone()),
                }
            }
            for (i, z) in &cl {
                if al.iter().any(|x| x.0 == *i) {
                    continue;
                }
                match find(&bl, i) {
                    None => out.push((*z).clone()),
                    Some(x) if x == **z => {}
                    Some(_) => {
                        bad.push(format!("{path}[{i}]"));
                        out.push((*z).clone());
                    }
                }
            }
            return Value::Array(out);
        }
    }
    bad.push(if path.is_empty() { "Eintrag".into() } else { path.to_string() });
    a.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn base32_round_trip() {
        for n in 0..40 {
            let b: Vec<u8> = (0..n).map(|i| (i * 37 + n) as u8).collect();
            assert_eq!(unbase32(&base32(&b)).unwrap(), b);
        }
        assert_eq!(unbase32("O1-Il").unwrap(), unbase32("0111").unwrap());
        assert!(unbase32("u!").is_none());
        assert_ne!(new_uid(), new_uid());
        assert_eq!(new_uid().len(), 26);
    }

    #[test]
    fn keys() {
        assert!(valid_key("d/abc/f/12") && valid_key("D/abc") && valid_key("m/task/x"));
        for k in ["", "d/abc", "d/a/q/1", "d//f/1", "x/1", "d/a/f/1/2", "m/task/a\nb", "../../etc"] {
            assert!(!valid_key(k), "{k}");
        }
        assert_eq!(doc_of("d/abc/f/12"), Some("abc"));
        assert_eq!(group("d/abc/f/12"), "d/abc/f/");
    }

    #[test]
    fn checksum_follows_changes() {
        let mut s = Store::default();
        s.put("d/a/f/1", Arc::new(json!({"x": 1.5})), 1.0, 1, "p", "t");
        let one = s.sum();
        s.put("d/a/f/2", Arc::new(json!({"x": 2})), 2.0, 2, "p", "t");
        s.put("m/task/1", Arc::new(json!({"x": 2})), 2.0, 2, "p", "t");
        assert!(s.verify());
        s.del("d/a/f/2");
        assert_eq!(s.sum(), one);
        assert!(s.verify());
    }

    #[test]
    fn both_additions_at_the_end_keep_arrival_order() {
        let mut s = Store::default();
        s.put("d/a/f/1", Arc::new(json!(1)), 1.0, 1, "x", "t");
        // two people add behind feature 1, having seen version 1
        let p = s.place("d/a/f/", Some("d/a/f/1"), 1, &|b| b == "x");
        s.put("d/a/f/2", Arc::new(json!(2)), p, 2, "x", "t2");
        let p = s.place("d/a/f/", Some("d/a/f/1"), 1, &|b| b == "y");
        s.put("d/a/f/3", Arc::new(json!(3)), p, 3, "y", "t3");
        let o: Vec<&str> = s.ordered("d/a/f/").iter().map(|x| x.0.as_str()).collect();
        assert_eq!(o, ["d/a/f/1", "d/a/f/2", "d/a/f/3"]);
        // in between, having seen everything
        let p = s.place("d/a/f/", Some("d/a/f/1"), 3, &|_| false);
        assert!(p > 1.0 && p < 2.0);
    }

    #[test]
    fn merges_only_what_is_independent() {
        let b = json!({"name": "A", "hidden": false, "kind": {"depth": 1, "r": 2}});
        let x = json!({"name": "B", "hidden": false, "kind": {"depth": 1, "r": 2}});
        let y = json!({"name": "A", "hidden": false, "kind": {"depth": 5, "r": 2}});
        let z = json!({"name": "A", "hidden": false, "kind": {"depth": 1, "r": 9}});
        assert_eq!(merge3(&b, &x, &y, MergeRule::Fields).unwrap(), json!({"name": "B", "hidden": false, "kind": {"depth": 5, "r": 2}}));
        // two dimensions of one feature: never mixed
        assert_eq!(merge3(&b, &y, &z, MergeRule::Fields).unwrap_err(), ["kind"]);
        assert!(merge3(&b, &y, &z, MergeRule::Deep).is_ok());
        let l = json!([{"id": 1, "t": "a"}, {"id": 2, "t": "b"}]);
        let m = json!([{"id": 1, "t": "a"}, {"id": 2, "t": "b"}, {"id": 3, "t": "c"}]);
        let n = json!([{"id": 2, "t": "bb"}]);
        assert_eq!(merge3(&l, &m, &n, MergeRule::Deep).unwrap(), json!([{"id": 2, "t": "bb"}, {"id": 3, "t": "c"}]));
        assert!(merge3(&l, &n, &json!([{"id": 1, "t": "z"}, {"id": 2, "t": "b"}]), MergeRule::Deep).is_err());
    }
}
