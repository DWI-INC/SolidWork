//! Between SolidWork's documents (`ModelData`, `AssemblyData`, `DrawingData`) and the entities of
//! a session: taking documents apart, putting them together, finding what an edit changed and
//! applying what others changed.

use super::entity::*;
use crate::model::assembly::{AssemblyData, Component, PartEntry, PlaceStatus};
use crate::model::drawing::DrawingData;
use crate::model::features::{Feature, FeatureKind, ModelData, Parameter};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Gives the value behind a reference to a large object (`{"$blob": …}`); None: not here yet.
pub type Resolve<'a> = &'a dyn Fn(&Arc<Value>) -> Option<Arc<Value>>;

/// For stores without large objects.
pub fn inline(v: &Arc<Value>) -> Option<Arc<Value>> {
    v.get("$blob").is_none().then(|| v.clone())
}

pub fn hidden(v: &Value) -> bool {
    v.get("$hidden").is_some()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Root {
    Part(ModelData),
    Asm(AssemblyData),
}

/// Everything a session shares: the open part or assembly and its drawings.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub root: Root,
    pub drawings: Vec<DrawingData>,
}

/// What one entity became in an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub key: Key,
    pub val: Option<Value>,
    /// for new and moved entries: the one before it
    pub after: Option<Option<Key>>,
    pub soft: bool,
}

/// Fields of a part that belong to the window it is open in, not to the part.
const LOCAL: [&str; 7] = ["uid", "name", "features", "parameters", "next_id", "insert_index", "sim_active"];

fn to_val<T: serde::Serialize>(t: &T) -> Value {
    serde_json::to_value(t).unwrap_or(Value::Null)
}

fn fields(m: &ModelData) -> Map<String, Value> {
    // features and parameters are entities of their own; without them this is small
    let rest = ModelData { uid: String::new(), name: String::new(), features: vec![], parameters: vec![], ..shallow(m) };
    let Value::Object(mut o) = to_val(&rest) else { return Map::new() };
    for k in LOCAL {
        o.remove(k);
    }
    // which instance is shown is up to each window
    if let Some(f) = o.get_mut("family").and_then(|f| f.as_object_mut()) {
        f.insert("active".into(), Value::Null);
    }
    o
}

/// The part without its features (cloning them only to drop them would be slow).
fn shallow(m: &ModelData) -> ModelData {
    ModelData {
        uid: m.uid.clone(),
        name: m.name.clone(),
        features: vec![],
        parameters: vec![],
        designated: m.designated.clone(),
        restricted: m.restricted.clone(),
        ar_targets: m.ar_targets.clone(),
        published: m.published.clone(),
        relations: m.relations.clone(),
        next_id: m.next_id,
        appearance: m.appearance,
        feature_colors: m.feature_colors.clone(),
        density: m.density,
        insert_index: m.insert_index,
        family: m.family.clone(),
        views: m.views.clone(),
        combos: m.combos.clone(),
        combo_default: m.combo_default.clone(),
        annots: m.annots.clone(),
        annot_groups: m.annot_groups.clone(),
        feature_body: m.feature_body.clone(),
        default_body: m.default_body,
        interface: m.interface.clone(),
        sims: m.sims.clone(),
        sim_active: m.sim_active,
        apps: m.apps.clone(),
    }
}

fn header(kind: &str, name: &str) -> Value {
    json!({ "kind": kind, "name": name })
}

fn fkey(doc: &str, id: u64) -> Key {
    format!("d/{doc}/f/{id}")
}
fn ckey(doc: &str, id: u64) -> Key {
    format!("d/{doc}/c/{id}")
}

/// Parameter names are part of a key; everything but letters, digits and '_' is escaped.
fn pname(n: &str) -> String {
    n.chars().map(|c| if c.is_alphanumeric() || c == '_' { c.to_string() } else { format!("%{:x}.", c as u32) }).collect()
}

fn split_part(m: &ModelData, out: &mut Vec<(Key, Value)>) {
    let u = &m.uid;
    out.extend(m.features.iter().map(|f| (fkey(u, f.id), to_val(f))));
    out.extend(m.parameters.iter().map(|p| (format!("d/{u}/p/{}", pname(&p.name)), to_val(p))));
    out.extend(fields(m).into_iter().map(|(k, v)| (format!("d/{u}/x/{k}"), v)));
}

fn split_extras(p: &PartEntry, out: &mut Vec<(Key, Value)>) {
    for (k, v) in extras(p) {
        out.push((format!("d/{}/e/{k}", p.data.uid), v));
    }
}

fn extras(p: &PartEntry) -> Vec<(&'static str, Value)> {
    let mut v = vec![];
    if let Some(b) = &p.board {
        v.push(("board", to_val(b)));
    }
    if let Some(d) = &p.device {
        v.push(("device", to_val(d)));
    }
    v
}

/// A component with its part named by the part's persistent id.
fn comp_val(c: &Component, uid_of: &HashMap<&str, &str>) -> Value {
    let mut v = to_val(c);
    if let (Some(o), Some(u)) = (v.as_object_mut(), uid_of.get(c.part.as_str())) {
        o.insert("part".into(), json!(u));
    }
    v
}

const ASM_FIELDS: [&str; 3] = ["wiring", "mechanism", "welds"];

fn asm_fields(a: &AssemblyData) -> [(&'static str, Value); 3] {
    [("wiring", to_val(&a.wiring)), ("mechanism", to_val(&a.mechanism)), ("welds", to_val(&a.welds))]
}

fn split_asm(a: &AssemblyData, out: &mut Vec<(Key, Value)>) {
    out.push((format!("D/{}", a.uid), header("asm", &a.name)));
    let mut sk = a.skeleton.clone();
    sk.uid = a.uid.clone();
    split_part(&sk, out);
    let uid_of: HashMap<&str, &str> = a.parts.iter().map(|p| (p.data.name.as_str(), p.data.uid.as_str())).collect();
    for p in &a.parts {
        out.push((format!("D/{}", p.data.uid), header("part", &p.data.name)));
        split_part(&p.data, out);
        split_extras(p, out);
    }
    out.extend(a.components.iter().map(|c| (ckey(&a.uid, c.id), comp_val(c, &uid_of))));
    out.extend(asm_fields(a).into_iter().map(|(k, v)| (format!("d/{}/a/{k}", a.uid), v)));
}

fn drawing_fields(d: &DrawingData) -> Map<String, Value> {
    let rest = DrawingData { uid: String::new(), name: String::new(), sheets: vec![], ..DrawingData { sheets: vec![], ..d.clone() } };
    let Value::Object(mut o) = to_val(&rest) else { return Map::new() };
    for k in ["uid", "name", "sheets", "next_id"] {
        o.remove(k);
    }
    o
}

fn split_drawing(d: &DrawingData, out: &mut Vec<(Key, Value)>) {
    out.push((format!("D/{}", d.uid), header("drawing", &d.name)));
    out.extend(d.sheets.iter().map(|s| (format!("d/{}/s/{}", d.uid, s.uid), to_val(s))));
    out.extend(drawing_fields(d).into_iter().map(|(k, v)| (format!("d/{}/x/{k}", d.uid), v)));
}

/// Gives documents without a persistent id one; a second part with the same id gets its own.
pub fn ensure_uids(root: &mut Root, drawings: &mut [DrawingData]) {
    let mut seen = HashSet::new();
    let mut fix = |u: &mut String| {
        if u.is_empty() || !seen.insert(u.clone()) || u.contains('/') {
            *u = new_uid();
            seen.insert(u.clone());
        }
    };
    match root {
        Root::Part(m) => fix(&mut m.uid),
        Root::Asm(a) => {
            fix(&mut a.uid);
            for p in &mut a.parts {
                fix(&mut p.data.uid);
            }
        }
    }
    for d in drawings {
        fix(&mut d.uid);
        for s in &mut d.sheets {
            fix(&mut s.uid);
        }
    }
}

impl Project {
    pub fn new(mut root: Root, mut drawings: Vec<DrawingData>) -> Project {
        ensure_uids(&mut root, &mut drawings);
        Project { root, drawings }
    }
    pub fn uid(&self) -> &str {
        match &self.root {
            Root::Part(m) => &m.uid,
            Root::Asm(a) => &a.uid,
        }
    }
    pub fn name(&self) -> &str {
        match &self.root {
            Root::Part(m) => &m.name,
            Root::Asm(a) => &a.name,
        }
    }
    /// All entities, each group in its order.
    pub fn entities(&self) -> Vec<(Key, Value)> {
        let mut out = vec![];
        match &self.root {
            Root::Part(m) => {
                out.push((format!("D/{}", m.uid), header("part", &m.name)));
                split_part(m, &mut out);
            }
            Root::Asm(a) => split_asm(a, &mut out),
        }
        self.drawings.iter().for_each(|d| split_drawing(d, &mut out));
        if let Some(o) = out[0].1.as_object_mut() {
            o.insert("root".into(), json!(true));
        }
        out
    }
    /// The project as the store has it.
    pub fn from_store(s: &Store, r: Resolve) -> Result<Project, String> {
        let root = root_doc(s).ok_or("Die Sitzung enthält kein Modell.")?;
        let part = s.get(&format!("D/{root}")).is_some_and(|e| e.val["kind"] == "part");
        let root = if part { Root::Part(part_from(s, &root, r)?) } else { Root::Asm(asm_from(s, &root, r)?) };
        let mut drawings = vec![];
        for (u, h) in docs(s) {
            if h["kind"] == "drawing" {
                drawings.push(drawing_from(s, &u, r)?);
            }
        }
        Ok(Project { root, drawings })
    }
}

/// The part or assembly the session was started with.
pub fn root_doc(s: &Store) -> Option<Uid> {
    docs(s).into_iter().find(|(_, h)| h["root"] == true).map(|x| x.0)
}

/// Documents in their order: id and header.
pub fn docs(s: &Store) -> Vec<(Uid, Arc<Value>)> {
    s.ordered("D/").into_iter().map(|(k, e)| (k[2..].to_string(), e.val.clone())).collect()
}

pub fn doc_name(s: &Store, uid: &str) -> Option<String> {
    s.get(&format!("D/{uid}")).and_then(|e| e.val["name"].as_str()).map(str::to_string)
}

fn read<T: serde::de::DeserializeOwned>(key: &str, v: &Value) -> Result<T, String> {
    T::deserialize(v).map_err(|e| format!("{key}: {e}"))
}

fn part_body(s: &Store, uid: &str, r: Resolve) -> Result<ModelData, String> {
    let Value::Object(mut o) = to_val(&ModelData::new_part(&doc_name(s, uid).unwrap_or_default())) else { unreachable!() };
    o.insert("uid".into(), json!(uid));
    o.insert("features".into(), json!([]));
    let x = format!("d/{uid}/x/");
    for (k, e) in s.prefix(&x) {
        if hidden(&e.val) {
            continue;
        }
        let v = r(&e.val).ok_or_else(|| format!("{k}: Daten fehlen"))?;
        o.insert(k[x.len()..].to_string(), (*v).clone());
    }
    let mut m: ModelData = read(uid, &Value::Object(o))?;
    for (k, e) in s.ordered(&format!("d/{uid}/f/")) {
        if !hidden(&e.val) {
            m.features.push(read(k, &*r(&e.val).ok_or_else(|| format!("{k}: Daten fehlen"))?)?);
        }
    }
    for (k, e) in s.ordered(&format!("d/{uid}/p/")) {
        if !hidden(&e.val) {
            m.parameters.push(read(k, &e.val)?);
        }
    }
    m.next_id = next_id(&m);
    Ok(m)
}

fn next_id(m: &ModelData) -> u64 {
    let ids = m.features.iter().map(|f| f.id).chain(m.annots.iter().map(|a| a.id)).chain(m.annot_groups.iter().map(|a| a.id));
    ids.max().unwrap_or(0).max(9) + 1
}

pub fn part_from(s: &Store, uid: &str, r: Resolve) -> Result<ModelData, String> {
    part_body(s, uid, r)
}

fn entry_from(s: &Store, uid: &str, r: Resolve) -> Result<PartEntry, String> {
    let mut p = PartEntry { data: part_body(s, uid, r)?, source: None, board: None, device: None, modified: false };
    set_extras(s, uid, r, &mut p)?;
    Ok(p)
}

fn set_extras(s: &Store, uid: &str, r: Resolve, p: &mut PartEntry) -> Result<(), String> {
    let get = |k: &str| s.get(&format!("d/{uid}/e/{k}")).filter(|e| !hidden(&e.val)).and_then(|e| r(&e.val));
    p.board = get("board").map(|v| read("board", &v)).transpose()?;
    p.device = get("device").map(|v| read("device", &v)).transpose()?;
    Ok(())
}

fn comp_from(s: &Store, key: &str, v: &Value) -> Result<Component, String> {
    let mut c: Component = read(key, v)?;
    c.part = doc_name(s, &c.part).ok_or_else(|| format!("{key}: Teil fehlt"))?;
    Ok(c)
}

/// Part documents of the assembly, in the order they were added.
fn part_docs(s: &Store) -> Vec<Uid> {
    docs(s).into_iter().filter(|(_, h)| h["kind"] == "part").map(|x| x.0).collect()
}

pub fn asm_from(s: &Store, uid: &str, r: Resolve) -> Result<AssemblyData, String> {
    let name = doc_name(s, uid).unwrap_or_default();
    let mut a = AssemblyData::new(&name);
    a.uid = uid.into();
    a.skeleton = part_body(s, uid, r)?;
    a.skeleton.uid = String::new();
    for u in part_docs(s) {
        a.parts.push(entry_from(s, &u, r)?);
    }
    for (k, e) in s.ordered(&format!("d/{uid}/c/")) {
        if !hidden(&e.val) {
            a.components.push(comp_from(s, k, &e.val)?);
        }
    }
    a.next_id = a.components.iter().map(|c| c.id + 1).max().unwrap_or(0).max(a.next_id);
    for f in ASM_FIELDS {
        set_asm_field(s, uid, f, &mut a, r)?;
    }
    Ok(a)
}

fn set_asm_field(s: &Store, uid: &str, f: &str, a: &mut AssemblyData, r: Resolve) -> Result<(), String> {
    let key = format!("d/{uid}/a/{f}");
    let Some(v) = s.get(&key).filter(|e| !hidden(&e.val)).and_then(|e| r(&e.val)) else { return Ok(()) };
    match f {
        "wiring" => a.wiring = read(&key, &v)?,
        "mechanism" => a.mechanism = read(&key, &v)?,
        "welds" => a.welds = read(&key, &v)?,
        _ => {}
    }
    Ok(())
}

pub fn drawing_from(s: &Store, uid: &str, r: Resolve) -> Result<DrawingData, String> {
    use crate::model::drawing::{Orientation, SheetSize};
    let Value::Object(mut o) = to_val(&DrawingData::new(&doc_name(s, uid).unwrap_or_default(), "", SheetSize::A3, Orientation::Landscape)) else { unreachable!() };
    o.insert("uid".into(), json!(uid));
    let x = format!("d/{uid}/x/");
    for (k, e) in s.prefix(&x) {
        if !hidden(&e.val) {
            o.insert(k[x.len()..].to_string(), (*r(&e.val).ok_or("Daten fehlen")?).clone());
        }
    }
    let sheets: Result<Vec<Value>, String> = s.ordered(&format!("d/{uid}/s/")).into_iter().filter(|(_, e)| !hidden(&e.val)).map(|(k, e)| r(&e.val).map(|v| (*v).clone()).ok_or_else(|| format!("{k}: Daten fehlen"))).collect();
    o.insert("sheets".into(), Value::Array(sheets?));
    let mut d: DrawingData = read(uid, &Value::Object(o))?;
    if d.sheets.is_empty() {
        d.sheets.push(crate::model::drawing::Sheet::new(SheetSize::A3, Orientation::Landscape));
    }
    d.next_id = drawing_next_id(&d);
    Ok(d)
}

/// The highest id used anywhere on the sheets, plus one.
fn drawing_next_id(d: &DrawingData) -> u32 {
    fn walk(v: &Value, m: &mut u64) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, x)| match x.as_u64() {
                Some(n) if k == "id" => *m = (*m).max(n),
                _ => walk(x, m),
            }),
            Value::Array(a) => a.iter().for_each(|x| walk(x, m)),
            _ => {}
        }
    }
    let mut m = 0;
    d.sheets.iter().for_each(|s| walk(&to_val(s), &mut m));
    (m as u32).saturating_add(1)
}

// ---------------------------------------------------------------- what an edit changed

/// Edits for a list whose elements have a key: added, changed, moved and removed ones.
fn diff_list(old: &[(Key, usize)], new: &[(Key, usize)], changed: &dyn Fn(usize, usize) -> bool, val: &dyn Fn(usize) -> Value, out: &mut Vec<Edit>) {
    let at: HashMap<&str, (usize, usize)> = old.iter().enumerate().map(|(p, (k, i))| (k.as_str(), (p, *i))).collect();
    let now: HashSet<&str> = new.iter().map(|x| x.0.as_str()).collect();
    // elements that kept their order: the longest run of rising old places; the others moved
    let places: Vec<Option<usize>> = new.iter().map(|(k, _)| at.get(k.as_str()).map(|x| x.0)).collect();
    let stay = rising(&places);
    for (i, (k, idx)) in new.iter().enumerate() {
        let after = Some(i.checked_sub(1).map(|p| new[p].0.clone()));
        match at.get(k.as_str()) {
            None => out.push(Edit { key: k.clone(), val: Some(val(*idx)), after, soft: false }),
            Some((_, o)) => {
                let moved = !stay.contains(&i);
                if moved || changed(*o, *idx) {
                    out.push(Edit { key: k.clone(), val: Some(val(*idx)), after: if moved { after } else { None }, soft: false });
                }
            }
        }
    }
    out.extend(old.iter().filter(|(k, _)| !now.contains(k.as_str())).map(|(k, _)| Edit { key: k.clone(), val: None, after: None, soft: false }));
}

/// Indices of a longest rising subsequence of the `Some` values.
fn rising(v: &[Option<usize>]) -> HashSet<usize> {
    let mut tails: Vec<usize> = vec![];
    let mut prev = vec![usize::MAX; v.len()];
    for i in 0..v.len() {
        let Some(x) = v[i] else { continue };
        let p = tails.partition_point(|&t| v[t].unwrap() < x);
        prev[i] = if p > 0 { tails[p - 1] } else { usize::MAX };
        if p == tails.len() {
            tails.push(i);
        } else {
            tails[p] = i;
        }
    }
    let mut out = HashSet::new();
    let mut cur = tails.last().copied().unwrap_or(usize::MAX);
    while cur != usize::MAX {
        out.insert(cur);
        cur = prev[cur];
    }
    out
}

fn put(key: Key, val: Value, out: &mut Vec<Edit>) {
    out.push(Edit { key, val: Some(val), after: None, soft: false });
}

/// Compares two versions of a part; `doc` is the document it belongs to (an assembly's datums
/// belong to the assembly).
fn diff_body(doc: &str, old: &ModelData, new: &ModelData, out: &mut Vec<Edit>) {
    let list = |m: &ModelData| -> Vec<(Key, usize)> { m.features.iter().enumerate().map(|(i, f)| (fkey(doc, f.id), i)).collect() };
    diff_list(&list(old), &list(new), &|a, b| old.features[a] != new.features[b], &|i| to_val(&new.features[i]), out);
    let list = |m: &ModelData| -> Vec<(Key, usize)> { m.parameters.iter().enumerate().map(|(i, p)| (format!("d/{doc}/p/{}", pname(&p.name)), i)).collect() };
    diff_list(&list(old), &list(new), &|a, b| old.parameters[a] != new.parameters[b], &|i| to_val(&new.parameters[i]), out);
    let (a, b) = (fields(old), fields(new));
    for (k, v) in &b {
        if a.get(k) != Some(v) {
            put(format!("d/{doc}/x/{k}"), v.clone(), out);
        }
    }
    for k in a.keys().filter(|k| !b.contains_key(*k)) {
        out.push(Edit { key: format!("d/{doc}/x/{k}"), val: None, after: None, soft: false });
    }
}

pub fn diff_part(old: &ModelData, new: &ModelData) -> Vec<Edit> {
    let mut out = vec![];
    if old == new {
        return out;
    }
    if old.name != new.name {
        put(format!("D/{}", old.uid), json!({"kind": "part", "name": new.name, "root": true}), &mut out);
    }
    diff_body(&old.uid, old, new, &mut out);
    out
}

/// Compares two versions of an assembly. `live`: a part open for editing whose changes are not
/// written back into the assembly yet. `full` tells whether a component is held by its
/// constraints alone (then its placement is a result, not an edit).
pub fn diff_asm(old: &AssemblyData, new: &AssemblyData, live: Option<&ModelData>, full: &dyn Fn(u64) -> bool) -> Vec<Edit> {
    let mut out = vec![];
    let doc = &old.uid;
    if old.name != new.name {
        put(format!("D/{doc}"), json!({"kind": "asm", "name": new.name, "root": true}), &mut out);
    }
    let live_uid = live.map(|m| m.uid.as_str());
    let data = |p: &'_ PartEntry| -> bool { live_uid == Some(p.data.uid.as_str()) };
    let olds: HashMap<&str, &PartEntry> = old.parts.iter().map(|p| (p.data.uid.as_str(), p)).collect();
    for p in &new.parts {
        let m = if data(p) { live.unwrap() } else { &p.data };
        match olds.get(m.uid.as_str()) {
            None => {
                let mut l = vec![(format!("D/{}", m.uid), header("part", &m.name))];
                split_part(m, &mut l);
                split_extras(p, &mut l);
                // groups come out of `split_part` in order: each entry stands behind the one before it
                let mut last: HashMap<String, Key> = HashMap::new();
                for (k, v) in l {
                    let g = group(&k).to_string();
                    let after = match last.get(&g) {
                        Some(a) => Some(Some(a.clone())),
                        // a new document goes to the end of the list
                        None if g == "D/" => Some(Some("D/~".to_string())),
                        None => Some(None),
                    };
                    last.insert(g, k.clone());
                    out.push(Edit { key: k, val: Some(v), after, soft: false });
                }
            }
            Some(o) => {
                if o.data.name != m.name {
                    put(format!("D/{}", m.uid), header("part", &m.name), &mut out);
                }
                if o.data != *m {
                    diff_body(&m.uid, &o.data, m, &mut out);
                }
                if o.board != p.board || o.device != p.device {
                    let (a, b) = (extras(o), extras(p));
                    for (k, v) in &b {
                        if !a.iter().any(|x| x.0 == *k && x.1 == *v) {
                            put(format!("d/{}/e/{k}", m.uid), v.clone(), &mut out);
                        }
                    }
                    out.extend(a.iter().filter(|(k, _)| !b.iter().any(|x| x.0 == *k)).map(|(k, _)| Edit { key: format!("d/{}/e/{k}", m.uid), val: None, after: None, soft: false }));
                }
            }
        }
    }
    let kept: HashSet<&str> = new.parts.iter().map(|p| if data(p) { live_uid.unwrap() } else { p.data.uid.as_str() }).collect();
    for p in old.parts.iter().filter(|p| !kept.contains(p.data.uid.as_str())) {
        let mut l = vec![(format!("D/{}", p.data.uid), Value::Null)];
        split_part(&p.data, &mut l);
        split_extras(p, &mut l);
        out.extend(l.into_iter().map(|(k, _)| Edit { key: k, val: None, after: None, soft: false }));
    }
    if old.skeleton != new.skeleton {
        diff_body(doc, &old.skeleton, &new.skeleton, &mut out);
    }
    if old.components != new.components || old.parts.len() != new.parts.len() {
        // names stand for the same part before and after a rename
        let uids = |a: &AssemblyData, l: Option<&ModelData>| -> HashMap<String, String> {
            let mut m: HashMap<String, String> = a.parts.iter().map(|p| (p.data.name.clone(), p.data.uid.clone())).collect();
            if let Some(l) = l {
                m.insert(l.name.clone(), l.uid.clone());
            }
            m
        };
        let (ou, nu) = (uids(old, None), uids(new, live));
        let same_but_place = |a: &Component, b: &Component| {
            let mut x = a.clone();
            x.placement = b.placement;
            // a sense decided by the solver
            for (p, q) in x.constraints.iter_mut().zip(&b.constraints) {
                if p.sign != q.sign && matches!(p.sign, 0.0 | 2.0) {
                    p.sign = q.sign;
                }
            }
            x == *b
        };
        let list = |a: &AssemblyData| -> Vec<(Key, usize)> { a.components.iter().enumerate().map(|(i, c)| (ckey(doc, c.id), i)).collect() };
        let nv: HashMap<&str, &str> = nu.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let mut l = vec![];
        diff_list(
            &list(old),
            &list(new),
            &|a, b| {
                let (x, y) = (&old.components[a], &new.components[b]);
                x != y && !(x.part != y.part && ou.get(&x.part) == nu.get(&y.part) && Component { part: y.part.clone(), ..x.clone() } == *y)
            },
            &|i| comp_val(&new.components[i], &nv),
            &mut l,
        );
        for mut e in l {
            if e.after.is_none() && e.val.is_some() {
                let id: u64 = e.key.rsplit('/').next().and_then(|s| s.parse().ok()).unwrap_or(0);
                if let (Some(x), Some(y)) = (old.component(id), new.component(id)) {
                    if same_but_place(x, y) && !(new.mechanism.drives(id)) {
                        if full(id) || moved_little(x, y) {
                            continue;
                        }
                        e.soft = !y.constraints.is_empty();
                    }
                }
            }
            out.push(e);
        }
    }
    for ((k, a), (_, b)) in asm_fields(old).into_iter().zip(asm_fields(new)) {
        if a != b {
            put(format!("d/{doc}/a/{k}"), b, &mut out);
        }
    }
    out
}

/// Differences the solver leaves behind.
fn moved_little(a: &Component, b: &Component) -> bool {
    (a.placement.pos - b.placement.pos).length() < 1e-6 && (a.placement.rot.dot(b.placement.rot).abs() - 1.0).abs() < 1e-12
}

pub fn is_full(st: Option<&PlaceStatus>) -> bool {
    st.is_some_and(|s| s.is_full())
}

pub fn diff_drawing(old: Option<&DrawingData>, new: &DrawingData) -> Vec<Edit> {
    let mut out = vec![];
    let Some(old) = old else {
        let mut l = vec![];
        split_drawing(new, &mut l);
        let mut last: HashMap<String, Key> = HashMap::new();
        for (k, v) in l {
            let g = group(&k).to_string();
            let after = Some(last.get(&g).cloned().or((g == "D/").then(|| "D/~".to_string())));
            last.insert(g, k.clone());
            out.push(Edit { key: k, val: Some(v), after, soft: false });
        }
        return out;
    };
    if old == new {
        return out;
    }
    if old.name != new.name {
        put(format!("D/{}", new.uid), header("drawing", &new.name), &mut out);
    }
    let list = |d: &DrawingData| -> Vec<(Key, usize)> { d.sheets.iter().enumerate().map(|(i, s)| (format!("d/{}/s/{}", new.uid, s.uid), i)).collect() };
    diff_list(&list(old), &list(new), &|a, b| old.sheets[a] != new.sheets[b], &|i| to_val(&new.sheets[i]), &mut out);
    let (a, b) = (drawing_fields(old), drawing_fields(new));
    for (k, v) in b {
        if a.get(&k) != Some(&v) {
            put(format!("d/{}/x/{k}", new.uid), v, &mut out);
        }
    }
    out
}

// ---------------------------------------------------------------- what others changed

/// Brings a part up to date with the store for the entities `keys` (of the document `doc`).
pub fn patch_part(m: &mut ModelData, doc: &str, keys: &[Key], s: &Store, r: Resolve) -> Result<(), String> {
    let (f, p, x) = (format!("d/{doc}/f/"), format!("d/{doc}/p/"), format!("d/{doc}/x/"));
    let (mut feats, mut params, mut rest) = (false, false, None);
    for k in keys {
        let e = s.get(k).filter(|e| !hidden(&e.val));
        if k.starts_with(&f) {
            feats = true;
            let id: u64 = k[f.len()..].parse().unwrap_or(0);
            let new: Option<Feature> = e.map(|e| read(k, &*r(&e.val).ok_or_else(|| format!("{k}: Daten fehlen"))?)).transpose()?;
            let at = m.features.iter().position(|q| q.id == id);
            match (new, at) {
                (Some(n), Some(i)) => m.features[i] = n,
                (Some(n), None) => m.features.push(n),
                (None, Some(i)) => {
                    m.features.remove(i);
                }
                _ => {}
            }
        } else if k.starts_with(&p) {
            params = true;
        } else if k.starts_with(&x) {
            let o = match &mut rest {
                Some(o) => o,
                None => {
                    let Value::Object(o) = to_val(&shallow(m)) else { unreachable!() };
                    rest.insert(o)
                }
            };
            let field = &k[x.len()..];
            match e.and_then(|e| r(&e.val)) {
                Some(v) => {
                    o.insert(field.into(), (*v).clone());
                }
                None => {
                    if let Value::Object(d) = to_val(&ModelData::new_part("")) {
                        match d.get(field) {
                            Some(v) => o.insert(field.into(), v.clone()),
                            None => o.remove(field),
                        };
                    }
                }
            }
        }
    }
    if let Some(o) = rest {
        let active = m.family.active;
        let mut n: ModelData = read(doc, &Value::Object(o))?;
        n.features = std::mem::take(&mut m.features);
        n.parameters = std::mem::take(&mut m.parameters);
        n.family.active = active.filter(|i| *i < n.family.instances.len());
        *m = n;
    }
    if feats {
        let last = m.insert_index.and_then(|i| i.checked_sub(1)).and_then(|i| m.features.get(i)).map(|f| f.id);
        let rank: HashMap<u64, usize> = s.ordered(&f).into_iter().enumerate().filter_map(|(i, (k, _))| k[f.len()..].parse().ok().map(|id| (id, i))).collect();
        m.features.sort_by_key(|q| rank.get(&q.id).copied().unwrap_or(usize::MAX));
        // the insert mark stays behind the feature it was behind
        if let (Some(l), Some(_)) = (last, m.insert_index) {
            m.insert_index = m.features.iter().position(|q| q.id == l).map(|i| i + 1).filter(|i| *i < m.features.len());
        }
        let ids: HashSet<u64> = m.features.iter().map(|q| q.id).collect();
        if m.default_body != 0 && !ids.contains(&m.default_body) {
            m.default_body = 0;
        }
    }
    if params {
        let l: Result<Vec<Parameter>, String> = s.ordered(&p).into_iter().filter(|(_, e)| !hidden(&e.val)).map(|(k, e)| read(k, &e.val)).collect();
        m.parameters = l?;
    }
    if let Some(n) = s.get(&format!("D/{doc}")).and_then(|e| e.val["name"].as_str()) {
        if m.name != n {
            m.name = n.to_string();
        }
    }
    m.next_id = m.next_id.max(next_id(m));
    Ok(())
}

/// Brings an assembly (components, its own datums, mechanism …, and its parts except `skip`) up
/// to date for the entities `keys`.
pub fn patch_asm(a: &mut AssemblyData, keys: &[Key], s: &Store, r: Resolve, skip: Option<&str>) -> Result<(), String> {
    let doc = a.uid.clone();
    let c = format!("d/{doc}/c/");
    let mut by_doc: HashMap<&str, Vec<Key>> = HashMap::new();
    for k in keys {
        if let Some(d) = doc_of(k) {
            by_doc.entry(d).or_default().push(k.clone());
        }
    }
    // parts first: components name them
    for u in part_docs(s) {
        let at = a.parts.iter().position(|p| p.data.uid == u);
        match at {
            None => a.parts.push(entry_from(s, &u, r)?),
            Some(i) => {
                let Some(ks) = by_doc.get(u.as_str()).filter(|_| skip != Some(u.as_str())) else { continue };
                let old = a.parts[i].data.name.clone();
                patch_part(&mut a.parts[i].data, &u, ks, s, r)?;
                if ks.iter().any(|k| k.starts_with(&format!("d/{u}/e/"))) {
                    set_extras(s, &u, r, &mut a.parts[i])?;
                }
                let new = a.parts[i].data.name.clone();
                if old != new {
                    a.components.iter_mut().filter(|c| c.part == old).for_each(|c| c.part = new.clone());
                }
            }
        }
    }
    let rank: HashMap<Uid, usize> = part_docs(s).into_iter().enumerate().map(|(i, u)| (u, i)).collect();
    a.parts.retain(|p| rank.contains_key(&p.data.uid));
    a.parts.sort_by_key(|p| rank.get(&p.data.uid).copied());
    let Some(ks) = by_doc.get(doc.as_str()) else { return Ok(()) };
    let own: Vec<Key> = ks.iter().filter(|k| !k.starts_with(&c) && !k.contains("/a/")).cloned().collect();
    if !own.is_empty() {
        patch_part(&mut a.skeleton, &doc, &own, s, r)?;
        a.name = a.skeleton.name.clone();
    }
    let mut comps = false;
    for k in ks.iter().filter(|k| k.starts_with(&c)) {
        comps = true;
        let id: u64 = k[c.len()..].parse().unwrap_or(0);
        let new = s.get(k).filter(|e| !hidden(&e.val)).map(|e| comp_from(s, k, &e.val)).transpose()?;
        match (new, a.index_of(id)) {
            (Some(n), Some(i)) => a.components[i] = n,
            (Some(n), None) => a.components.push(n),
            (None, Some(i)) => {
                a.components.remove(i);
            }
            _ => {}
        }
    }
    if comps {
        let rank: HashMap<u64, usize> = s.ordered(&c).into_iter().enumerate().filter_map(|(i, (k, _))| k[c.len()..].parse().ok().map(|id| (id, i))).collect();
        a.components.sort_by_key(|q| rank.get(&q.id).copied().unwrap_or(usize::MAX));
        a.next_id = a.components.iter().map(|c| c.id + 1).max().unwrap_or(0).max(a.next_id);
    }
    for f in ASM_FIELDS {
        if ks.contains(&format!("d/{doc}/a/{f}")) {
            set_asm_field(s, &doc, f, a, r)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- dependencies

/// Entities the value of `key` refers to and cannot do without.
pub fn refs(key: &str, v: &Value) -> Vec<Key> {
    let mut p = key.split('/');
    let (Some("d"), Some(doc), Some(kind)) = (p.next(), p.next(), p.next()) else { return vec![] };
    match kind {
        "f" if v.get("$blob").is_some() => v["refs"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect(),
        "f" => {
            let Ok(f) = Feature::deserialize(v) else { return vec![] };
            let mut l = feature_refs(&f.kind);
            l.retain(|id| *id != f.id && *id != 0);
            l.sort_unstable();
            l.dedup();
            l.into_iter().map(|id| fkey(doc, id)).collect()
        }
        "c" => {
            let mut out = vec![];
            if let Some(u) = v["part"].as_str() {
                out.push(format!("D/{u}"));
            }
            if let Ok(c) = Component::deserialize(v) {
                for k in &c.constraints {
                    out.extend([k.a, k.b].into_iter().flatten().filter_map(|r| r.comp()).filter(|id| *id != c.id).map(|id| ckey(doc, id)));
                }
            }
            out.sort();
            out.dedup();
            out
        }
        _ => vec![],
    }
}

use serde::Deserialize;

fn feature_refs(k: &FeatureKind) -> Vec<u64> {
    let mut l = k.references();
    // faces and edges belong to the feature that made them
    l.extend(crate::model::regen::ref_owners(k));
    l
}

/// Entities whose change can alter the shape of `key`: what it refers to, and theirs.
pub fn upstream(s: &Store, key: &str) -> HashSet<Key> {
    let mut out = HashSet::new();
    let mut todo = vec![key.to_string()];
    while let Some(k) = todo.pop() {
        let Some(e) = s.get(&k) else { continue };
        for r in refs(&k, &e.val) {
            if out.insert(r.clone()) {
                todo.push(r);
            }
        }
    }
    out.remove(key);
    out
}

/// Entities that refer to `key`, directly.
pub fn dependents(s: &Store, key: &str) -> Vec<Key> {
    if let Some(u) = key.strip_prefix("D/") {
        return s.iter().filter(|(k, e)| k.contains("/c/") && e.val["part"] == u).map(|x| x.0.clone()).collect();
    }
    let g = group(key);
    s.prefix(g).filter(|(k, e)| k.as_str() != key && refs(k, &e.val).iter().any(|r| r == key)).map(|x| x.0.clone()).collect()
}

/// Gives features (or with `comps` components) new ids after someone else used the same ones, in
/// the edits that made them. The two kinds are numbered separately.
pub fn renumber(ops: &mut [Op], doc: &str, comps: bool, map: &HashMap<u64, u64>) {
    let pre = format!("d/{doc}/{}/", if comps { "c" } else { "f" });
    let new_key = |k: &str| -> Option<Key> { k.strip_prefix(&pre).and_then(|s| s.parse().ok()).and_then(|id: u64| map.get(&id)).map(|n| format!("{pre}{n}")) };
    for op in ops {
        let Op::Put { key, val, after, .. } = op else {
            if let Op::Del { key, .. } = op {
                if let Some(n) = new_key(key) {
                    *key = n;
                }
            }
            continue;
        };
        if let Some(Some(a)) = after {
            if let Some(n) = new_key(a) {
                *a = n;
            }
        }
        if comps {
            if key.starts_with(&pre) {
                if let Ok(mut c) = Component::deserialize(&**val) {
                    c.id = map.get(&c.id).copied().unwrap_or(c.id);
                    for r in c.constraints.iter_mut().flat_map(|k| [&mut k.a, &mut k.b]).flatten() {
                        if let Some(n) = r.comp().and_then(|id| map.get(&id)) {
                            r.set_comp(*n);
                        }
                    }
                    *val = Arc::new(to_val(&c));
                }
                if let Some(n) = new_key(key) {
                    *key = n;
                }
            }
        } else if key.starts_with(&pre) {
            if let Ok(mut f) = Feature::deserialize(&**val) {
                f.id = map.get(&f.id).copied().unwrap_or(f.id);
                f.kind.renumber(&|id| map.get(&id).copied().unwrap_or(id));
                *val = Arc::new(to_val(&f));
            }
            if let Some(n) = new_key(key) {
                *key = n;
            }
        } else if key == &format!("d/{doc}/x/feature_body") {
            if let Some(o) = val.as_object() {
                let m: Map<String, Value> = o
                    .iter()
                    .map(|(k, v)| {
                        let id = |s: Option<u64>| s.map(|i| map.get(&i).copied().unwrap_or(i));
                        (id(k.parse().ok()).map_or(k.clone(), |i| i.to_string()), id(v.as_u64()).map_or(v.clone(), |i| json!(i)))
                    })
                    .collect();
                *val = Arc::new(Value::Object(m));
            }
        }
    }
}

/// Whether a field of a part, assembly or drawing can be read as what it should be.
pub fn field_ok(kind: &str, field: &str, v: &Value) -> bool {
    match (kind, field) {
        ("a", "wiring") => crate::pcb::circuit::Wiring::deserialize(v).is_ok(),
        ("a", "mechanism") => crate::model::mechanism::Mechanism::deserialize(v).is_ok(),
        ("a", "welds") => crate::model::weld::WeldSet::deserialize(v).is_ok(),
        ("e", "board") => crate::pcb::Board::deserialize(v).is_ok(),
        ("e", "device") => crate::pcb::devices::Device::deserialize(v).is_ok(),
        ("x", f) if LOCAL.contains(&f) || f == "sheets" => false,
        ("x", f) => {
            // a field of a part or of a drawing
            let fits = |mut o: Value| {
                o[f] = v.clone();
                o
            };
            let d = DrawingData::new("", "", crate::model::drawing::SheetSize::A3, crate::model::drawing::Orientation::Landscape);
            ModelData::deserialize(&fits(to_val(&ModelData::new_part("")))).is_ok() && DrawingData::deserialize(&fits(to_val(&d))).is_ok()
        }
        _ => false,
    }
}

/// What a person sees as the name of an entity.
pub fn label(s: &Store, key: &str) -> String {
    let doc = doc_of(key).and_then(|d| doc_name(s, d)).unwrap_or_default();
    let mut p = key.split('/').skip(2);
    let (kind, id) = (p.next(), p.next().unwrap_or_default());
    let val = s.get(key).map(|e| e.val.clone());
    let name = |v: &Option<Arc<Value>>| v.as_ref().and_then(|v| v["name"].as_str()).map(str::to_string);
    match kind {
        None => doc,
        Some("f" | "p") => format!("{doc} ▸ {}", name(&val).unwrap_or_else(|| format!("KE {id}"))),
        Some("c") => {
            let part = val.as_ref().and_then(|v| v["part"].as_str()).and_then(|u| doc_name(s, u)).unwrap_or_else(|| "Komponente".into());
            format!("{doc} ▸ {part} (Komponente {id})")
        }
        Some("s") => {
            let n = s.ordered(group(key)).iter().position(|x| x.0 == key).map_or(0, |i| i + 1);
            format!("{doc} ▸ Blatt {n}")
        }
        Some(_) => format!("{doc} ▸ {}", field_label(id)),
    }
}

pub fn field_label(f: &str) -> &str {
    match f {
        "relations" => "Beziehungen",
        "appearance" | "feature_colors" => "Farbe",
        "density" => "Dichte (Material)",
        "family" => "Familientabelle",
        "views" => "Gespeicherte Ansichten",
        "combos" | "combo_default" => "Kombinations-Zustände",
        "annots" | "annot_groups" => "3D-Anmerkungen",
        "sims" => "Simulationen",
        "apps" => "Anwendungsdaten",
        "feature_body" | "default_body" => "Körperzuordnung",
        "interface" => "Komponentenschnittstelle",
        "published" => "Publiziergeometrie",
        "designated" | "restricted" => "Parametereigenschaften",
        "wiring" => "Verdrahtung",
        "mechanism" => "Mechanismus",
        "welds" => "Schweißnähte",
        "board" => "Leiterplatte",
        "device" => "Gerätedaten",
        o => o,
    }
}
