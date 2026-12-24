//! What differs between two states of the project (as data and as geometry), and branches: a
//! second line of the project kept as one large object until it is merged.

use super::authority::Clash;
use super::entity::*;
use super::journal::{seal, unseal, Blobs};
use super::project::{self, field_label, label};
use super::replica::Choice;
use super::replica::merge_mine;
use super::roles;
use crate::kernel::topology::Topology;
use crate::kernel::math::V3;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Added,
    Removed,
    Changed,
}

impl What {
    pub fn label(self) -> &'static str {
        match self {
            What::Added => "neu",
            What::Removed => "entfernt",
            What::Changed => "geändert",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diff {
    pub key: Key,
    pub label: String,
    pub what: What,
    /// place in the entry, before, after
    pub fields: Vec<(String, Value, Value)>,
}

fn fields(path: &str, a: &Value, b: &Value, out: &mut Vec<(String, Value, Value)>) {
    if a == b || out.len() >= 200 {
        return;
    }
    let at = |k: &str| if path.is_empty() { field_label(k).to_string() } else { format!("{path}.{k}") };
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                fields(&at(k), x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), out);
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() && x.len() <= 64 => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                fields(&at(&(i + 1).to_string()), p, q, out);
            }
        }
        _ => out.push((path.into(), a.clone(), b.clone())),
    }
}

pub fn value_diff(a: &Value, b: &Value) -> Vec<(String, Value, Value)> {
    let mut out = vec![];
    fields("", a, b, &mut out);
    // which way round a constraint was solved is the solver's note, nobody's change
    out.retain(|f| !(f.0.starts_with("constraints.") && f.0.ends_with(".sign")));
    out
}

/// The place in an entry in words: "Tiefe" instead of "kind.Extrude.depth".
pub fn path_label(p: &str) -> String {
    let word = |w: &str| -> Option<String> {
        Some(
            match w {
                "kind" | "val" | "data" => return None,
                "name" => "Name",
                "hidden" => "Ausgeblendet",
                "suppressed" => "Unterdrückt",
                "depth" => "Tiefe",
                "depth2" => "Tiefe Seite 2",
                "depth_type" => "Tiefenart",
                "side2" => "Seite 2",
                "remove" => "Material entfernen",
                "flip" => "Richtung",
                "radius" => "Radius",
                "diameter" => "Durchmesser",
                "cb_diameter" => "Senkdurchmesser",
                "angle" => "Winkel",
                "offset" => "Abstand",
                "distance" => "Abstand",
                "thickness" => "Dicke",
                "count1" => "Anzahl",
                "count2" => "Anzahl Richtung 2",
                "spacing1" => "Teilung",
                "spacing2" => "Teilung Richtung 2",
                "plane" => "Skizzierebene",
                "reference" => "Referenz",
                "sketch" => "Skizze",
                "entities" => "Element",
                "pts" => "Punkte",
                "expr" => "Wert",
                "value" => "Wert",
                "note" => "Beschreibung",
                "unit" => "Einheit",
                "part" => "Teil",
                "placement" => "Lage",
                "pos" => "Position",
                "rot" => "Drehung",
                "constraints" => "Bedingung",
                "enabled" => "Aktiv",
                "explode" => "Explosion",
                "sets" => "Satz",
                "edges" => "Kanten",
                "through_all" => "Durch alle",
                "x" => "X",
                "y" => "Y",
                // the kind of a feature is known from its name
                w if w.starts_with(|c: char| c.is_ascii_uppercase()) => return None,
                w => w,
            }
            .to_string(),
        )
    };
    let l: Vec<String> = p.split('.').filter_map(word).collect();
    if l.is_empty() { p.into() } else { l.join(" ") }
}

/// The entries of the model that differ, in the order of the documents. `scope` limits them.
pub fn diff(a: &Store, b: &Store, scope: &str) -> Vec<Diff> {
    let keys: std::collections::BTreeSet<&Key> = a.iter().chain(b.iter()).map(|x| x.0).filter(|k| !is_meta(k)).collect();
    keys.into_iter()
        .filter(|k| roles::covers(b, scope, k) || roles::covers(a, scope, k))
        .filter_map(|k| {
            let (what, f, s) = match (a.get(k), b.get(k)) {
                (Some(x), Some(y)) if x.val != y.val => match value_diff(&x.val, &y.val) {
                    f if f.is_empty() => return None,
                    f => (What::Changed, f, b),
                },
                (None, Some(_)) => (What::Added, vec![], b),
                (Some(_), None) => (What::Removed, vec![], a),
                _ => return None,
            };
            Some(Diff { key: k.clone(), label: label(s, k), what, fields: f })
        })
        .collect()
}

/// How a face of one state stands to the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Same,
    /// not there in the other state, but its feature is
    Changed,
    /// belongs to a feature the other state does not have
    Only,
}

type Print = (bool, [i64; 7]);

fn print(t: &Topology, f: usize, step: f64) -> Print {
    let x = &t.faces[f];
    let q = |v: f64| (v / step).round() as i64;
    let n: V3 = if x.planar { x.normal } else { V3::ZERO };
    (x.planar, [q(x.center.x), q(x.center.y), q(x.center.z), q(x.area.sqrt()), (n.x * 1e3).round() as i64, (n.y * 1e3).round() as i64, (n.z * 1e3).round() as i64])
}

/// Classifies the faces of `a` against `b`. `known` tells whether a feature exists in `b`.
pub fn faces(a: &Topology, b: &Topology, known: &dyn Fn(u64) -> bool) -> Vec<Face> {
    let step = (a.bbox.diagonal().max(b.bbox.diagonal()) * 1e-6).max(1e-5);
    // a value next to the edge of a step may be rounded either way: neighbours count as well
    let mut there: HashMap<(bool, [i64; 3]), Vec<Print>> = HashMap::new();
    let cell = |p: &Print| (p.0, [p.1[0].div_euclid(8), p.1[1].div_euclid(8), p.1[2].div_euclid(8)]);
    for f in 0..b.faces.len() {
        let p = print(b, f, step);
        there.entry(cell(&p)).or_default().push(p);
    }
    let near = |p: &Print, q: &Print| p.0 == q.0 && p.1.iter().zip(&q.1).all(|(x, y)| (x - y).abs() <= 2);
    (0..a.faces.len())
        .map(|f| {
            let p = print(a, f, step);
            let mut cells = HashSet::new();
            for i in 0..8 {
                let mut q = p;
                for k in 0..3 {
                    q.1[k] += if i >> k & 1 == 0 { -2 } else { 2 };
                }
                cells.insert(cell(&q));
            }
            if cells.iter().filter_map(|c| there.get(c)).flatten().any(|q| near(&p, q)) {
                return Face::Same;
            }
            let own = a.faces[f].polys.first().and_then(|p| a.owners.get(a.tags.get(*p)?));
            if own.is_some_and(|o| known(*o)) {
                Face::Changed
            } else {
                Face::Only
            }
        })
        .collect()
}

/// The geometry of one state, with how its faces stand to the other state.
#[derive(Clone)]
pub struct Shown {
    pub topo: Arc<Topology>,
    pub faces: Vec<Face>,
    pub volume: f64,
    pub errors: Vec<String>,
}

/// Regenerates document `doc` in both states and compares the results. Takes as long as opening
/// the model twice: not for the window's thread.
pub fn visual(a: &Store, b: &Store, doc: &str, blobs: &Blobs) -> Result<[Shown; 2], String> {
    let make = |s: &Store| -> Result<(Arc<Topology>, f64, Vec<String>), String> {
        let Some(h) = s.get(&format!("D/{doc}")) else { return Ok((Arc::default(), 0.0, vec![])) };
        let r = |v: &Arc<Value>| blobs.resolve(v);
        let volume = |p: &[crate::kernel::csg::CPolygon]| -> f64 { p.iter().map(|p| (1..p.v.len().saturating_sub(1)).map(|i| p.v[0].p.dot(p.v[i].p.cross(p.v[i + 1].p)) / 6.0).sum::<f64>()).sum() };
        if h.val["kind"] == "asm" {
            let m = project::asm_from(s, doc, &r)?;
            let res = crate::model::assembly::regen(&m, &mut Default::default(), &Default::default());
            let mut e: Vec<String> = res.messages.clone();
            e.extend(res.display.errors.values().cloned());
            return Ok((res.display.topo.clone(), volume(&res.display.polys), e));
        }
        let mut m = project::part_from(s, doc, &r)?;
        m.insert_index = None;
        let res = crate::model::regen::Cache::default().run(&m);
        let e = res.errors.iter().map(|(id, e)| format!("{}: {e}", m.feature(*id).map_or("", |f| f.name.as_str()))).collect();
        Ok((res.topo.clone(), volume(&res.polys), e))
    };
    let (x, y) = std::thread::scope(|t| {
        let h = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(t, || make(a));
        let y = make(b);
        (h.map_err(|e| e.to_string()).and_then(|h| h.join().unwrap_or_else(|_| Err("Der ältere Stand lässt sich nicht berechnen.".into()))), y)
    });
    let ((ta, va, ea), (tb, vb, eb)) = (x?, y?);
    let has = |s: &Store| {
        let ids: HashSet<u64> = s.prefix(&format!("d/{doc}/f/")).filter_map(|(k, _)| k.rsplit('/').next()?.parse().ok()).collect();
        move |id: u64| ids.contains(&id)
    };
    let fa = faces(&ta, &tb, &has(b));
    let fb = faces(&tb, &ta, &has(a));
    Ok([Shown { topo: ta, faces: fa, volume: va, errors: ea }, Shown { topo: tb, faces: fb, volume: vb, errors: eb }])
}

// ------------------------------------------------------------------ branches

/// The model's entries of a branch, as kept in one large object.
pub fn pack(s: &Store) -> Result<Vec<u8>, String> {
    let l: Vec<(Key, Ent)> = s.iter().filter(|(k, _)| !is_meta(k)).map(|(k, e)| (k.clone(), e.clone())).collect();
    seal(&l)
}

pub fn unpack(b: &[u8]) -> Result<Store, String> {
    let l: Vec<(Key, Ent)> = unseal(b).map_err(|e| format!("Die Verzweigung ist nicht lesbar: {e}"))?;
    Ok(store(l))
}

pub fn store(l: Vec<(Key, Ent)>) -> Store {
    let mut s = Store::default();
    l.into_iter().for_each(|(k, e)| s.insert(&k, e));
    s
}

/// The state of a branch after the window's project `p` was edited in it.
pub fn save(old: &Store, p: &project::Project, blobs: &Blobs) -> Result<Store, String> {
    let mut s = Store::default();
    for (i, (k, v)) in p.entities().into_iter().enumerate() {
        let v = blobs.shrink(&k, Arc::new(v))?;
        match old.get(&k).filter(|e| e.val == v) {
            Some(e) => s.insert(&k, Ent { pos: i as f64 + 1.0, ..e.clone() }),
            None => s.put(&k, v, i as f64 + 1.0, old.get(&k).map_or(0, |e| e.ver), "", ""),
        }
    }
    Ok(s)
}

/// What merging a branch into the main line does.
pub struct Merge {
    pub ops: Vec<Op>,
    /// values of the main line the operations replace
    pub from: Vec<Option<Ent>>,
    /// changed on both sides: needs a choice
    pub open: Vec<Clash>,
}

/// Brings what `side` changed since `base` into `main`. Entries both sides changed in different
/// places are put together; the others are listed until `choose` settles them.
pub fn merge(base: &Store, side: &Store, main: &Store, choose: &HashMap<Key, Choice>) -> Merge {
    let mut out = Merge { ops: vec![], from: vec![], open: vec![] };
    let keys: std::collections::BTreeSet<&Key> = base.iter().chain(side.iter()).map(|x| x.0).filter(|k| !is_meta(k)).collect();
    let mut puts = vec![];
    for k in keys {
        let (b, s, m) = (base.get(k), side.get(k), main.get(k));
        let v = |e: Option<&Ent>| e.map(|e| e.val.clone());
        if v(b) == v(s) || v(s) == v(m) {
            continue;
        }
        let what = if v(m) == v(b) {
            v(s)
        } else {
            let both = match (b, m, s) {
                (Some(b), Some(m), Some(s)) => merge3(&b.val, &m.val, &s.val, merge_rule(k)),
                _ => Err(vec![]),
            };
            match (both, choose.get(k)) {
                (Ok(x), None | Some(Choice::Both)) => Some(Arc::new(x)),
                (_, Some(Choice::Theirs)) => continue,
                (_, Some(Choice::Mine)) => v(s),
                (Err(_), Some(Choice::Both)) => match (b, m, s) {
                    (Some(b), Some(m), Some(s)) => Some(Arc::new(merge_mine(&b.val, &m.val, &s.val, merge_rule(k)))),
                    _ => v(s),
                },
                (Err(f), None) => {
                    out.open.push(Clash { key: k.clone(), fields: f, base: v(b), theirs: v(m), by: m.map(|e| e.by.clone()).unwrap_or_default(), text: if m.is_none() { "in der Hauptlinie gelöscht" } else { "in beiden Linien geändert" }.into() });
                    continue;
                }
            }
        };
        if what == v(m) {
            continue;
        }
        puts.push((k.clone(), what, m.cloned()));
    }
    // new entries keep their order behind the one before them
    let mut last: HashMap<String, (f64, Key)> = HashMap::new();
    puts.sort_by(|x, y| {
        let p = |k: &str| side.get(k).map_or(0.0, |e| e.pos);
        (x.1.is_none(), group(&x.0), p(&x.0)).partial_cmp(&(y.1.is_none(), group(&y.0), p(&y.0))).unwrap_or(std::cmp::Ordering::Equal)
    });
    for (key, what, cur) in puts {
        let base = cur.as_ref().map_or(Base::New, |e| Base::Ver(e.ver));
        match what {
            None => out.ops.push(Op::Del { key, base }),
            Some(val) => {
                let after = (cur.is_none() && matches!(key.split('/').nth(2), Some("f" | "c" | "p" | "s"))).then(|| {
                    let pos = side.get(&key).map_or(f64::MAX, |e| e.pos);
                    let g = group(&key).to_string();
                    let known = side.ordered(&g).into_iter().filter(|(k, e)| e.pos < pos && main.get(k).is_some()).map(|(k, e)| (e.pos, k.clone())).next_back();
                    let new = last.get(&g).cloned();
                    let prev = match (known, new) {
                        (Some(a), Some(b)) => Some(if a.0 > b.0 { a.1 } else { b.1 }),
                        (a, b) => a.or(b).map(|x| x.1),
                    };
                    last.insert(g, (pos, key.clone()));
                    prev
                });
                out.ops.push(Op::Put { key, val, base, after, soft: false });
            }
        }
        out.from.push(cur);
    }
    out
}

/// Numbers both lines gave to different new elements: they get others when merged.
pub fn doubles(base: &Store, side: &Store, main: &Store) -> Vec<(Uid, bool, u64)> {
    side.iter()
        .filter(|(k, e)| base.get(k).is_none() && main.get(k).is_some_and(|m| m.val != e.val))
        .filter_map(|(k, _)| {
            let mut p = k.split('/').skip(1);
            let (d, g, id) = (p.next()?, p.next()?, p.next()?);
            matches!(g, "f" | "c").then(|| Some((d.to_string(), g == "c", id.parse().ok()?)))?
        })
        .collect()
}

/// The branch with new elements renumbered, and everything in it that refers to them.
pub fn renumber(side: &Store, base: &Store, maps: &HashMap<(Uid, bool), HashMap<u64, u64>>) -> Store {
    let mut out = side.clone();
    for ((doc, comps), map) in maps {
        let l: Vec<(Key, Ent)> = out.iter().filter(|(k, _)| !is_meta(k)).map(|(k, e)| (k.clone(), e.clone())).collect();
        // `project::renumber` works on operations: new entries get other keys, all others are
        // looked through for references
        let mut ops: Vec<Op> = l.iter().map(|(k, e)| Op::Put { key: k.clone(), val: e.val.clone(), base: if base.get(k).is_none() { Base::New } else { Base::Ver(e.ver) }, after: None, soft: false }).collect();
        project::renumber(&mut ops, doc, *comps, map);
        let mut n = Store::default();
        for (o, (_, e)) in ops.into_iter().zip(l) {
            if let Op::Put { key, val, .. } = o {
                if val == e.val {
                    n.insert(&key, e);
                } else {
                    n.put(&key, val, e.pos, e.ver, &e.by, &e.txn);
                }
            }
        }
        out = n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn st(l: &[(&str, Value)]) -> Store {
        let mut s = Store::default();
        for (i, (k, v)) in l.iter().enumerate() {
            s.put(k, Arc::new(v.clone()), i as f64 + 1.0, 1, "", "");
        }
        s
    }

    #[test]
    fn a_branch_is_merged_where_it_can_be() {
        let base = st(&[("D/a", json!({"kind": "part", "name": "A"})), ("d/a/f/1", json!({"id": 1, "name": "X", "h": 5})), ("d/a/f/2", json!({"id": 2, "name": "Y", "h": 5}))]);
        let mut side = base.clone();
        side.put("d/a/f/1", Arc::new(json!({"id": 1, "name": "X", "h": 9})), 2.0, 2, "", "");
        side.put("d/a/f/2", Arc::new(json!({"id": 2, "name": "Y", "h": 7})), 3.0, 2, "", "");
        side.put("d/a/f/8", Arc::new(json!({"id": 8, "name": "N"})), 2.5, 2, "", "");
        let mut main = base.clone();
        main.put("d/a/f/1", Arc::new(json!({"id": 1, "name": "Z", "h": 5})), 2.0, 5, "", "");
        main.put("d/a/f/2", Arc::new(json!({"id": 2, "name": "Y", "h": 6})), 3.0, 6, "", "");
        let m = merge(&base, &side, &main, &HashMap::new());
        assert_eq!(m.open.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["d/a/f/2"]);
        assert_eq!(m.ops.len(), 2);
        // renamed there, higher here: both
        assert!(m.ops.iter().any(|o| matches!(o, Op::Put { key, val, base: Base::Ver(5), .. } if key == "d/a/f/1" && **val == json!({"id": 1, "name": "Z", "h": 9}))));
        assert!(m.ops.iter().any(|o| matches!(o, Op::Put { key, after: Some(Some(a)), .. } if key == "d/a/f/8" && a == "d/a/f/1")));
        let m = merge(&base, &side, &main, &HashMap::from([("d/a/f/2".to_string(), Choice::Mine)]));
        assert!(m.open.is_empty() && m.ops.len() == 3);
        let r = unpack(&pack(&side).unwrap()).unwrap();
        assert_eq!(r.sum(), side.sum());
    }

    #[test]
    fn differences_name_the_place() {
        let a = st(&[("D/a", json!({"kind": "part", "name": "A"})), ("d/a/f/1", json!({"id": 1, "name": "X", "kind": {"depth": 5}}))]);
        let b = st(&[("D/a", json!({"kind": "part", "name": "A"})), ("d/a/f/1", json!({"id": 1, "name": "X", "kind": {"depth": 8}})), ("d/a/f/2", json!({"id": 2, "name": "Q"}))]);
        let d = diff(&a, &b, roles::ALL);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].what, d[0].fields.clone()), (What::Changed, vec![("kind.depth".to_string(), json!(5), json!(8))]));
        assert_eq!((d[1].what, d[1].label.as_str()), (What::Added, "A ▸ Q"));
    }
}
