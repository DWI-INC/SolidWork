//! Regenerating what a transaction changes before it is accepted: the parts (in worker threads)
//! and the placements of the components that depend on them.

use super::entity::*;
use super::project::{self, Resolve};
use crate::model::assembly::{place_component, Component, PlaceStatus, Placement};
use crate::model::features::ModelData;
use crate::model::regen::{self, RegenResult};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// What the host needs to know about a regenerated part.
pub struct Shape {
    pub doc: Uid,
    /// the state before the change, to know what failed already
    pub base: bool,
    pub data: Arc<ModelData>,
    pub res: Arc<RegenResult>,
    pub sig: GeoSig,
}

impl Shape {
    /// Name and message of the failed features.
    pub fn errors(&self) -> Vec<(u64, String)> {
        let mut v: Vec<(u64, String)> = self.res.errors.iter().map(|(k, e)| (*k, e.clone())).collect();
        v.sort();
        v
    }
}

/// Parts to regenerate. Runs without the host's state, so several run at the same time.
pub struct Job {
    pub id: u64,
    /// document, its data, whether it is the state before the change
    pub docs: Vec<(Uid, Arc<ModelData>, bool)>,
}

/// Keeps the regeneration caches of the parts between jobs.
#[derive(Default)]
pub struct Validator {
    caches: Mutex<HashMap<Uid, Arc<Mutex<regen::Cache>>>>,
}

pub fn signature(doc: &str, r: &RegenResult) -> GeoSig {
    let vol: f64 = r.polys.iter().map(|p| (1..p.v.len().saturating_sub(1)).map(|i| p.v[0].p.dot(p.v[i].p.cross(p.v[i + 1].p)) / 6.0).sum::<f64>()).sum();
    GeoSig { doc: doc.into(), volume: vol, faces: r.topo.faces.len() }
}

/// Two kernels agree when size and number of faces do.
pub fn same_shape(a: &GeoSig, b: &GeoSig) -> bool {
    a.faces == b.faces && (a.volume - b.volume).abs() <= 1e-6 * a.volume.abs().max(1.0)
}

impl Validator {
    pub fn run(&self, job: &Job) -> Vec<Shape> {
        let mut out = vec![];
        for (doc, data, base) in &job.docs {
            let c = self.caches.lock().unwrap_or_else(|e| e.into_inner()).entry(doc.clone()).or_default().clone();
            let one = || {
                let mut c = c.lock().unwrap_or_else(|e| {
                    // a kernel panic in an earlier job: its half-made cache is not used again
                    let mut g = e.into_inner();
                    g.clear();
                    g
                });
                // the state everybody shares: no insert mark, no family instance
                let mut d = (**data).clone();
                d.insert_index = None;
                d.family.active = None;
                c.run(&d)
            };
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(one)).unwrap_or_else(|_| {
                let mut r = RegenResult::default();
                let last = data.features.last().map_or(0, |f| f.id);
                r.errors.insert(last, "Der Geometriekern ist an dieser Änderung gescheitert.".into());
                r
            });
            let sig = signature(doc, &res);
            out.push(Shape { doc: doc.clone(), base: *base, data: data.clone(), res: Arc::new(res), sig });
        }
        out
    }
    pub fn forget(&self, doc: &str) {
        self.caches.lock().unwrap_or_else(|e| e.into_inner()).remove(doc);
    }
}

/// Whether a changed entity alters the shape of its document.
pub fn shapes(key: &str) -> bool {
    let mut p = key.split('/');
    if p.next() != Some("d") {
        return false;
    }
    match p.nth(1) {
        Some("f" | "p") => true,
        Some("x") => matches!(p.next(), Some("relations" | "family" | "feature_body" | "default_body" | "ar_targets" | "interface" | "apps")),
        _ => false,
    }
}

/// Components as typed values, in solve order.
pub fn components(s: &Store, root: &str) -> Vec<(Key, Component)> {
    let g = format!("d/{root}/c/");
    s.ordered(&g).into_iter().filter_map(|(k, e)| serde_json::from_value::<Component>((*e.val).clone()).ok().map(|c| (k.clone(), c))).collect()
}

fn others(c: &Component) -> impl Iterator<Item = u64> + '_ {
    c.constraints.iter().flat_map(|k| [k.a, k.b]).flatten().filter_map(|r| r.comp()).filter(|i| *i != c.id)
}

/// The components whose placement has to be solved again after `keys` changed.
pub fn affected(s: &Store, root: &str, keys: &HashSet<Key>) -> Vec<u64> {
    let g = format!("d/{root}/");
    let c = format!("d/{root}/c/");
    let docs: HashSet<&str> = keys.iter().filter(|k| shapes(k)).filter_map(|k| doc_of(k)).collect();
    let datums = docs.contains(root);
    let any = datums || !docs.is_empty() || keys.iter().any(|k| k.starts_with(&c));
    if !any {
        return vec![];
    }
    let mut hit: HashSet<u64> = HashSet::new();
    let mut out = vec![];
    for (k, x) in components(s, root) {
        let own = keys.contains(&k) || docs.contains(x.part.as_str());
        if own || (datums && !x.constraints.is_empty()) || others(&x).any(|i| hit.contains(&i) || keys.contains(&format!("{g}c/{i}"))) {
            hit.insert(x.id);
            out.push(x.id);
        }
    }
    out
}

/// Documents whose shapes solving these components needs.
pub fn shapes_for(s: &Store, root: &str, comps: &[u64]) -> HashSet<Uid> {
    let all = components(s, root);
    let part: HashMap<u64, &str> = all.iter().map(|(_, c)| (c.id, c.part.as_str())).collect();
    let mut out = HashSet::new();
    for (_, c) in all.iter().filter(|(_, c)| comps.contains(&c.id) && !c.constraints.is_empty()) {
        out.insert(root.to_string());
        out.insert(c.part.clone());
        out.extend(others(c).filter_map(|i| part.get(&i).map(|p| p.to_string())));
    }
    out
}

pub struct Placed {
    /// new values of components the solver moved
    pub moved: Vec<(Key, Arc<Value>)>,
    /// components whose constraints cannot be met: id, part, message
    pub invalid: Vec<(u64, Uid, String)>,
}

/// Solves the components `ids` with the shapes given (by document).
pub fn place(s: &Store, root: &str, ids: &[u64], shape: &dyn Fn(&str) -> Option<Arc<RegenResult>>) -> Placed {
    let mut out = Placed { moved: vec![], invalid: vec![] };
    if ids.is_empty() {
        return out;
    }
    let all = components(s, root);
    let want = shapes_for(s, root, ids);
    // `place_component` looks parts up by the name in the component: here that is the part's id
    let parts: HashMap<String, Arc<RegenResult>> = want.iter().filter_map(|d| shape(d).map(|r| (d.clone(), r))).collect();
    let Some(skel) = parts.get(root).cloned() else { return out };
    let mech: crate::model::mechanism::Mechanism = s.get(&format!("d/{root}/a/mechanism")).and_then(|e| serde_json::from_value((*e.val).clone()).ok()).unwrap_or_default();
    let list: Vec<Component> = all.iter().map(|x| x.1.clone()).collect();
    let mut placed: HashMap<u64, Placement> = list.iter().map(|c| (c.id, c.placement)).collect();
    for (k, c) in all.iter().filter(|(_, c)| ids.contains(&c.id) && !c.suppressed && !c.constraints.is_empty() && !mech.drives(c.id)) {
        let (pl, st, signs) = place_component(c, &list, &parts, &skel, &placed);
        if let PlaceStatus::Invalid(e) = st {
            out.invalid.push((c.id, c.part.clone(), e));
            continue;
        }
        placed.insert(c.id, pl);
        let same = (pl.pos - c.placement.pos).length() < 1e-7 && (pl.rot.dot(c.placement.rot).abs() - 1.0).abs() < 1e-13;
        let signed = c.constraints.iter().zip(&signs).any(|(k, s)| k.sign != *s);
        if same && !signed {
            continue;
        }
        if let Some(e) = s.get(k) {
            let mut v = (*e.val).clone();
            if !same {
                v["placement"] = serde_json::to_value(pl).unwrap_or_default();
            }
            if let Some(l) = v["constraints"].as_array_mut() {
                for (x, sign) in l.iter_mut().zip(&signs) {
                    if x["sign"].as_f64() != Some(*sign) {
                        x["sign"] = json!(sign);
                    }
                }
            }
            out.moved.push((k.clone(), Arc::new(v)));
        }
    }
    out
}

/// The parts of the project as typed documents, kept up to date with the store.
#[derive(Default)]
pub struct Typed {
    map: HashMap<Uid, Arc<ModelData>>,
}

impl Typed {
    pub fn get(&mut self, s: &Store, doc: &str, r: Resolve) -> Result<Arc<ModelData>, String> {
        if let Some(m) = self.map.get(doc) {
            return Ok(m.clone());
        }
        let m = Arc::new(project::part_from(s, doc, r)?);
        self.map.insert(doc.into(), m.clone());
        Ok(m)
    }
    /// The document with `keys` as they are in the store now; the kept one stays as it is.
    pub fn with(&mut self, s: &Store, doc: &str, keys: &[Key], r: Resolve) -> Result<Arc<ModelData>, String> {
        let Some(m) = self.map.get(doc) else { return Ok(Arc::new(project::part_from(s, doc, r)?)) };
        let mut n = (**m).clone();
        project::patch_part(&mut n, doc, keys, s, r)?;
        Ok(Arc::new(n))
    }
    pub fn set(&mut self, doc: &str, m: Arc<ModelData>) {
        self.map.insert(doc.into(), m);
    }
    pub fn forget(&mut self, doc: &str) {
        self.map.remove(doc);
    }
}
