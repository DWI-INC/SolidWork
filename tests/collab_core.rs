//! Collaboration without a network: the documents as entities, the host's decisions and the
//! participants' copies, including random work by several people that has to end up the same.

use freo::app::demo::{bracket, sample_assembly};
use freo::collab::authority::*;
use freo::collab::entity::*;
use freo::collab::journal::Blobs;
use freo::collab::locks::LockKind;
use freo::collab::meta::*;
use freo::collab::project::{self, *};
use freo::collab::proto::Down;
use freo::collab::replica::*;
use freo::collab::roles::{self, all, allowed, one, Perm};
use freo::collab::validate::Validator;
use freo::model::assembly::*;
use freo::model::drawing::{DrawingData, Orientation, SheetSize};
use freo::model::features::*;
use serde_json::{json, Value};
use std::sync::Arc;

fn person(id: &str, role: &str) -> Person {
    Person { id: id.into(), name: format!("Frau {id}"), color: COLORS[id.len() % 12], role: role.into(), state: PersonState::Member, team: String::new(), joined: 1, seen: 1 }
}

fn session() -> Session {
    Session { name: "Test".into(), host: "host1".into(), paused: false, chat: true, voice: true, strict: true, default_role: "engineer".into(), approval: false, max_people: 10, checkpoint_min: 0 }
}

/// A host and its participants, each with a typed copy of the project as the program has it.
struct World {
    a: Authority,
    v: Validator,
    people: Vec<Member>,
    notices: Vec<(String, String)>,
}

struct Member {
    r: Replica,
    blobs: Blobs,
    refused: Vec<Draft>,
}

impl World {
    fn new(p: &Project) -> World {
        World { a: Authority::create(p, session(), person("host1", "host"), None).unwrap(), v: Validator::default(), people: vec![], notices: vec![] }
    }
    fn join(&mut self, id: &str, role: &str) -> usize {
        if id != "host1" {
            self.a.system("Beigetreten", vec![(format!("m/user/{id}"), Some(json!(person(id, role))))]);
        }
        self.settle();
        let mut r = Replica::new(id, None);
        let ents = self.a.store.iter().map(|(k, e)| (k.clone(), e.clone())).collect();
        r.apply(&Down::State { seq: self.a.seq, rev: self.a.rev, sum: self.a.store.sum(), first: true, last: true, ents });
        assert_eq!(r.view.sum(), self.a.store.sum());
        self.people.push(Member { r, blobs: Blobs::temporary().unwrap(), refused: vec![] });
        self.people.len() - 1
    }
    /// Runs everything the host has to do and gives everybody the results.
    fn settle(&mut self) {
        loop {
            let ev = self.a.events();
            if ev.is_empty() {
                assert!(!self.a.busy());
                return;
            }
            for e in ev {
                match e {
                    Event::Job(j) => {
                        let s = self.v.run(&j);
                        self.a.finish(j.id, s);
                    }
                    Event::Commit(c) => {
                        for p in &mut self.people {
                            let fx = p.r.apply(&Down::Commit((*c).clone()));
                            assert!(!fx.resync, "{} bei {}", p.r.me, c.label);
                        }
                    }
                    Event::Ack { user, id, seq } => {
                        if let Some(p) = self.people.iter_mut().find(|p| p.r.me == user) {
                            p.r.apply(&Down::Ack { id, seq });
                        }
                    }
                    Event::Reject { user, reject } => {
                        if let Some(p) = self.people.iter_mut().find(|p| p.r.me == user) {
                            p.refused.extend(p.r.apply(&Down::Reject(reject)).refused);
                        }
                    }
                    Event::Notice { to, text, .. } => self.notices.extend(to.into_iter().map(|t| (t, text.clone()))),
                    Event::Locks => {}
                }
            }
        }
    }
    fn edit(&mut self, who: usize, label: &str, l: Vec<Edit>) -> Option<Txn> {
        let p = &mut self.people[who];
        for h in l.iter().filter_map(|e| e.val.as_ref()).filter(|v| serde_json::to_vec(v).unwrap().len() > 60_000) {
            self.a.blobs.put(&serde_json::to_vec(h).unwrap()).unwrap();
        }
        p.r.edit(label, l, &Default::default(), &p.blobs, false).unwrap()
    }
    fn send(&mut self, who: usize, t: Txn) {
        let u = self.people[who].r.me.clone();
        self.a.submit(&u, t);
    }
    fn doit(&mut self, who: usize, label: &str, l: Vec<Edit>) -> Option<Draft> {
        let n = self.people[who].refused.len();
        if let Some(t) = self.edit(who, label, l) {
            self.send(who, t);
        }
        self.settle();
        self.people[who].refused.get(n).cloned()
    }
    /// Everybody has the host's state and it can be read as a project.
    fn same(&self) {
        for p in &self.people {
            assert_eq!(p.r.seq, self.a.seq);
            assert!(p.r.pending.is_empty(), "{:?}", p.r.pending);
            assert_eq!(p.r.base.sum(), self.a.store.sum());
            assert_eq!(p.r.view.sum(), self.a.store.sum());
        }
        assert!(self.a.store.verify());
        Project::from_store(&self.a.store, &|v| self.a.blobs.resolve(v)).unwrap();
    }
    fn uid(&self, name: &str) -> String {
        docs(&self.a.store).into_iter().find(|(_, h)| h["name"] == name).unwrap().0
    }
    fn part(&self, who: usize, doc: &str) -> ModelData {
        part_from(&self.people[who].r.view, doc, &|v| self.people[who].blobs.resolve(v).or_else(|| self.a.blobs.resolve(v))).unwrap()
    }
    /// Changes a part as the program would: typed data, then the difference.
    fn change(&mut self, who: usize, doc: &str, label: &str, f: impl FnOnce(&mut ModelData)) -> Option<Draft> {
        let l = self.diff(who, doc, f);
        self.doit(who, label, l)
    }
    fn diff(&self, who: usize, doc: &str, f: impl FnOnce(&mut ModelData)) -> Vec<Edit> {
        let old = self.part(who, doc);
        let mut new = old.clone();
        f(&mut new);
        let mut l = diff_part(&old, &new);
        // `diff_part` names the main document; a part of an assembly has a plain header
        for e in l.iter_mut().filter(|e| e.key.starts_with("D/") && e.key != format!("D/{}", self.a.root)) {
            e.val.as_mut().unwrap().as_object_mut().unwrap().remove("root");
        }
        l
    }
    fn meta(&mut self, who: usize, key: &str, v: Option<Value>) -> Option<Draft> {
        self.doit(who, "Eintrag", vec![Edit { key: key.into(), val: v, after: None, soft: false }])
    }
}

fn depth(m: &mut ModelData, id: u64) -> &mut Dim {
    match &mut m.features.iter_mut().find(|f| f.id == id).unwrap().kind {
        FeatureKind::Extrude(e) => &mut e.depth,
        k => panic!("{k:?}"),
    }
}

fn asm_project() -> Project {
    let mut a = sample_assembly();
    // placements as the solver leaves them
    let r = regen(&a, &mut PartCache::default(), &RegenOpts::default());
    for c in &mut a.components {
        c.placement = r.placements[&c.id];
        c.constraints.iter_mut().zip(&r.signs[&c.id]).for_each(|(k, s)| k.sign = *s);
    }
    let mut d = DrawingData::new("BLATT", "SHAFT", SheetSize::A3, Orientation::Landscape);
    d.sheets.push(d.sheets[0].clone());
    Project::new(Root::Asm(a), vec![d])
}

fn normal(mut p: Project) -> Project {
    // counters and marks of the window are not shared
    let fix = |m: &mut ModelData| {
        m.next_id = 0;
        m.insert_index = None;
        m.sim_active = 0;
    };
    match &mut p.root {
        Root::Part(m) => fix(m),
        Root::Asm(a) => {
            fix(&mut a.skeleton);
            a.skeleton.uid = String::new();
            a.next_id = 0;
            a.parts.iter_mut().for_each(|p| {
                fix(&mut p.data);
                (p.modified, p.source) = (false, None);
            });
        }
    }
    p.drawings.iter_mut().for_each(|d| d.next_id = 0);
    p
}

/// Two projects are the same but for what belongs to a window; says where they differ.
fn equal(a: Project, b: Project) {
    let (a, b) = (normal(a), normal(b));
    if a == b {
        return;
    }
    fn walk(at: String, a: &Value, b: &Value, out: &mut Vec<String>) {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))).for_each(|k| walk(format!("{at}/{k}"), x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), out)),
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x.iter().zip(y).enumerate().for_each(|(i, (x, y))| walk(format!("{at}/{i}"), x, y, out)),
            (Value::Array(x), Value::Array(y)) => {
                let ids = |l: &[Value]| l.iter().map(|v| v.get("id").or(v.get("name")).unwrap_or(v).to_string().chars().take(40).collect::<String>()).collect::<Vec<_>>().join(" ");
                out.push(format!("{at}: [{}] / [{}]", ids(x), ids(y)));
            }
            _ if a != b => out.push(format!("{at}: {} / {}", a.to_string().chars().take(200).collect::<String>(), b.to_string().chars().take(200).collect::<String>())),
            _ => {}
        }
    }
    let v = |p: &Project| (match &p.root { Root::Part(m) => json!(m), Root::Asm(a) => json!(a) }, json!(p.drawings));
    let mut out = vec![];
    walk("Projekt".into(), &v(&a).0, &v(&b).0, &mut out);
    walk("Zeichnungen".into(), &v(&a).1, &v(&b).1, &mut out);
    panic!("verschieden:\n{}", out.join("\n"));
}

#[test]
fn documents_survive_the_way_through_entities() {
    let mut m = bracket();
    m.annots.clear();
    for p in [Project::new(Root::Part(m), vec![]), asm_project()] {
        let w = World::new(&p);
        let back = Project::from_store(&w.a.store, &|v| w.a.blobs.resolve(v)).unwrap();
        equal(back, p);
    }
}

#[test]
fn a_difference_applied_elsewhere_gives_the_same_document() {
    let p = asm_project();
    let Root::Asm(old) = p.root.clone() else { unreachable!() };
    let mut new = old.clone();
    // everything at once: a dimension, a new feature, another order, a new part with a component,
    // a removed component, a renamed part, a parameter
    *depth(&mut new.parts[0].data, 10) = Dim::v(18.0);
    let mut f = new.parts[0].data.features.last().unwrap().clone();
    (f.id, f.name) = (12, "Profil 3".into());
    new.parts[0].data.features.push(f);
    new.parts[1].data.parameters.push(param("B ä/x", 4.0));
    let mut extra = ModelData::new_part("NEU");
    extra.uid = new_uid();
    new.add_part(extra, None);
    new.components.push(Component::new(200, "NEU", Placement::translation(glam::DVec3::new(1.0, 2.0, 3.0))));
    new.components.retain(|c| c.id != 104);
    new.parts[2].data.name = "WELLE".into();
    new.components.iter_mut().filter(|c| c.part == "SHAFT").for_each(|c| c.part = "WELLE".into());
    let mut w = World::new(&p);
    let i = w.join("host1", "host");
    let l = diff_asm(&old, &new, None, &|_| false);
    let mut keys: Vec<Key> = l.iter().map(|e| e.key.clone()).collect();
    // the rename of a part does not touch its components
    assert!(!l.iter().any(|e| e.key.ends_with("/c/102")), "{l:#?}");
    let d = w.doit(i, "alles", l);
    assert!(d.is_none(), "{d:?}");
    w.same();
    let back = Project::from_store(&w.a.store, &|v| w.a.blobs.resolve(v)).unwrap();
    let mut want = Project { root: Root::Asm(new.clone()), drawings: p.drawings.clone() };
    let mut got = back.clone();
    // the plate is thicker: the solver has moved what stands on it
    for q in [&mut want, &mut got] {
        let Root::Asm(a) = &mut q.root else { unreachable!() };
        a.components.iter_mut().for_each(|c| {
            c.placement = Placement::default();
            c.constraints.iter_mut().for_each(|k| k.sign = 0.0);
        });
    }
    equal(got, want);
    let Root::Asm(b) = &back.root else { unreachable!() };
    assert!((b.component(101).unwrap().placement.pos.y - 18.0).abs() < 1e-6, "Block steht auf der dickeren Platte");
    // patching an open document gives what reading everything anew gives
    let mut open = old.clone();
    keys.extend(w.a.store.iter().filter(|(k, _)| !is_meta(k)).map(|x| x.0.clone()));
    keys.sort();
    keys.dedup();
    patch_asm(&mut open, &keys, &w.a.store, &|v| w.a.blobs.resolve(v), None).unwrap();
    equal(Project { root: Root::Asm(open), drawings: vec![] }, Project { root: back.root, drawings: vec![] });
}

fn param(name: &str, v: f64) -> Parameter {
    Parameter::new(name, &v.to_string())
}

#[test]
fn two_people_at_the_same_part() {
    let mut w = World::new(&asm_project());
    let (h, b) = (w.join("host1", "host"), w.join("ben", "lead"));
    let doc = w.uid("BASE_PLATE");
    // different features at the same time: both stay
    let l1 = w.diff(h, &doc, |m| *depth(m, 10) = Dim::v(20.0));
    let l2 = w.diff(b, &doc, |m| m.features.iter_mut().find(|f| f.id == 11).unwrap().name = "Bohrungen".into());
    let (t1, t2) = (w.edit(h, "Dicke", l1).unwrap(), w.edit(b, "Name", l2).unwrap());
    w.send(h, t1);
    w.send(b, t2);
    w.settle();
    w.same();
    let m = w.part(h, &doc);
    assert_eq!(m.feature(11).unwrap().name, "Bohrungen");
    // name and depth of one feature: put together
    let l1 = w.diff(h, &doc, |m| m.features.iter_mut().find(|f| f.id == 10).unwrap().name = "Platte".into());
    let l2 = w.diff(b, &doc, |m| *depth(m, 10) = Dim::v(25.0));
    let (t1, t2) = (w.edit(h, "Name", l1).unwrap(), w.edit(b, "Dicke", l2).unwrap());
    w.send(h, t1);
    w.send(b, t2);
    w.settle();
    w.same();
    let mut m = w.part(b, &doc);
    assert_eq!(m.feature(10).unwrap().name, "Platte");
    assert_eq!(*depth(&mut m, 10), Dim::v(25.0));
    // the same dimension: the second is told, nothing is lost
    let l1 = w.diff(h, &doc, |m| *depth(m, 10) = Dim::v(30.0));
    let l2 = w.diff(b, &doc, |m| *depth(m, 10) = Dim::v(33.0));
    let (t1, t2) = (w.edit(h, "30", l1).unwrap(), w.edit(b, "33", l2).unwrap());
    w.send(h, t1);
    w.send(b, t2);
    w.settle();
    w.same();
    let d = w.people[b].refused.pop().unwrap();
    let r = d.reject.clone().unwrap();
    assert_eq!((r.why, r.items[0].by.as_str(), r.items[0].fields.clone()), (Why::Conflict, "host1", vec!["kind".to_string()]));
    assert!(r.items[0].base.is_some() && r.items[0].theirs.is_some());
    // decided for his own: a new change on top of the current state
    assert!(w.people[b].r.again(&d, &Default::default(), false).is_none(), "ohne Entscheidung bleibt der Stand");
    let (t, from) = w.people[b].r.again(&d, &[(r.items[0].key.clone(), Choice::Mine)].into(), false).unwrap();
    w.people[b].r.queue(t.clone(), from, false);
    w.send(b, t);
    w.settle();
    w.same();
    assert_eq!(*depth(&mut w.part(h, &doc), 10), Dim::v(33.0));
}

#[test]
fn work_sent_in_a_row_does_not_undo_what_was_merged() {
    let mut w = World::new(&asm_project());
    let (h, b) = (w.join("host1", "host"), w.join("ben", "lead"));
    let doc = w.uid("SHAFT");
    // ben changes the depth twice without waiting, the host renames in between
    let l = w.diff(b, &doc, |m| *depth(m, 10) = Dim::v(170.0));
    let t1 = w.edit(b, "170", l).unwrap();
    let l = w.diff(b, &doc, |m| *depth(m, 10) = Dim::v(180.0));
    let t2 = w.edit(b, "180", l).unwrap();
    assert!(matches!(t2.ops[0].base(), Base::Txn(t) if *t == t1.id));
    let l = w.diff(h, &doc, |m| m.features.last_mut().unwrap().name = "Welle".into());
    let t = w.edit(h, "Name", l).unwrap();
    w.send(h, t);
    w.send(b, t1);
    w.send(b, t2);
    w.settle();
    w.same();
    let mut m = w.part(h, &doc);
    assert_eq!(m.features.last().unwrap().name, "Welle");
    assert_eq!(*depth(&mut m, 10), Dim::v(180.0));
}

#[test]
fn sent_twice_happens_once() {
    let mut w = World::new(&asm_project());
    let h = w.join("host1", "host");
    let doc = w.uid("SHAFT");
    let l = w.diff(h, &doc, |m| *depth(m, 10) = Dim::v(170.0));
    let t = w.edit(h, "170", l).unwrap();
    w.send(h, t.clone());
    w.send(h, t.clone());
    w.settle();
    let n = w.a.seq;
    w.send(h, t);
    w.settle();
    assert_eq!(w.a.seq, n);
    w.same();
}

#[test]
fn numbers_of_new_features() {
    let mut w = World::new(&asm_project());
    let (h, b) = (w.join("host1", "host"), w.join("ben", "lead"));
    let doc = w.uid("BASE_PLATE");
    let add = |m: &mut ModelData, id: u64| {
        let mut f = m.feature(FRONT_ID).unwrap().clone();
        (f.id, f.name, f.kind) = (id, format!("Neu {id}"), FeatureKind::DatumPlane(DatumPlaneDef { reference: Some(PlaneRef::Datum(FRONT_ID)), ..plane_def() }));
        m.features.push(f);
    };
    // reserved blocks do not meet
    let (x, y) = (w.a.lease("host1", &doc, false, 8), w.a.lease("ben", &doc, false, 8));
    assert_eq!((x.len(), x.iter().any(|i| y.contains(i))), (8, false));
    let l1 = w.diff(h, &doc, |m| add(m, x[0]));
    let l2 = w.diff(b, &doc, |m| add(m, y[0]));
    let (t1, t2) = (w.edit(h, "a", l1).unwrap(), w.edit(b, "b", l2).unwrap());
    w.send(h, t1);
    w.send(b, t2);
    w.settle();
    w.same();
    assert!(w.people.iter().all(|p| p.refused.is_empty()), "{:?}", w.people.iter().map(|p| &p.refused).collect::<Vec<_>>());
    let m = w.part(h, &doc);
    let n: Vec<&str> = m.features.iter().rev().take(2).map(|f| f.name.as_str()).collect();
    assert_eq!(n, [format!("Neu {}", y[0]), format!("Neu {}", x[0])]);
    // without a reservation: refused, then sent again under a free number
    let l = w.diff(b, &doc, |m| {
        add(m, x[1]);
        let mut f = m.feature(11).unwrap().clone();
        f.id = x[2];
        m.features.push(f);
    });
    let d = w.doit(b, "c", l).unwrap();
    assert!(Replica::taken(&d));
    let ids = w.a.lease("ben", &doc, false, 2);
    let (mut t, from) = w.people[b].r.again(&d, &Default::default(), false).unwrap();
    project::renumber(&mut t.ops, &doc, false, &[(x[1], ids[0]), (x[2], ids[1])].into());
    w.people[b].r.queue(t.clone(), from, false);
    w.send(b, t);
    w.settle();
    w.same();
    assert!(w.part(h, &doc).feature(ids[1]).is_some());
}

#[test]
fn what_others_need_is_not_deleted() {
    let mut w = World::new(&asm_project());
    let (h, b) = (w.join("host1", "host"), w.join("ben", "lead"));
    let doc = w.uid("BASE_PLATE");
    // a datum plane, and somebody drawing on it at the moment it is deleted
    let d = w.change(h, &doc, "Ebene", |m| {
        let mut f = m.feature(FRONT_ID).unwrap().clone();
        (f.id, f.name) = (30, "DTM1".into());
        f.kind = FeatureKind::DatumPlane(DatumPlaneDef { reference: Some(PlaneRef::Datum(FRONT_ID)), ..plane_def() });
        m.features.push(f);
    });
    assert!(d.is_none(), "{d:?}");
    let on = |m: &mut ModelData| {
        let mut f = m.feature(10).unwrap().clone();
        f.id = 31;
        if let FeatureKind::Extrude(e) = &mut f.kind {
            e.plane = Some(PlaneRef::Datum(30));
        }
        m.features.push(f);
    };
    let l1 = w.diff(h, &doc, |m| m.features.retain(|f| f.id != 30));
    let l2 = w.diff(b, &doc, on);
    let (t1, t2) = (w.edit(h, "weg", l1).unwrap(), w.edit(b, "darauf", l2).unwrap());
    w.send(h, t1);
    w.send(b, t2);
    w.settle();
    w.same();
    let r = w.people[b].refused.pop().unwrap().reject.unwrap();
    assert_eq!(r.why, Why::Broken, "{}", r.text);
    // the other way round the deletion is refused
    let l = w.diff(h, &doc, |m| {
        let mut f = m.feature(FRONT_ID).unwrap().clone();
        (f.id, f.name) = (32, "DTM2".into());
        f.kind = FeatureKind::DatumPlane(DatumPlaneDef { reference: Some(PlaneRef::Datum(FRONT_ID)), ..plane_def() });
        m.features.push(f);
        let mut f = m.feature(10).unwrap().clone();
        f.id = 33;
        if let FeatureKind::Extrude(e) = &mut f.kind {
            e.plane = Some(PlaneRef::Datum(32));
        }
        m.features.push(f);
    });
    assert!(w.doit(h, "beides", l).is_none());
    let d = w.change(b, &doc, "weg", |m| m.features.retain(|f| f.id != 32)).unwrap().reject.unwrap();
    assert_eq!((d.why, d.items[0].key.clone()), (Why::Broken, format!("d/{doc}/f/33")));
    // a part that is used stays; the main document always
    let d = w.meta_del(b, &format!("D/{doc}"));
    assert_eq!(d.reject.unwrap().why, Why::Broken);
    let root = w.a.root.clone();
    let d = w.meta_del(h, &format!("D/{root}"));
    assert_eq!(d.reject.unwrap().why, Why::Invalid);
    w.same();
}

fn plane_def() -> DatumPlaneDef {
    DatumPlaneDef::builtin(PlaneKind::Offset)
}

impl World {
    fn meta_del(&mut self, who: usize, key: &str) -> Draft {
        self.meta(who, key, None).unwrap()
    }
}

#[test]
fn failing_geometry_is_refused_unless_somebody_answers_for_it() {
    let mut w = World::new(&asm_project());
    let (h, b) = (w.join("host1", "host"), w.join("ben", "engineer"));
    let doc = w.uid("BASE_PLATE");
    let l = vec![Edit { key: roles::own_key(&format!("D/{doc}")), val: Some(json!(Ownership { owners: vec!["ben".into()], ..Ownership::new(&format!("D/{doc}")) })), after: None, soft: false }];
    assert!(w.doit(h, "zuweisen", l).is_none());
    let broken = |m: &mut ModelData| *depth(m, 10) = Dim("GIBTSNICHT*2".into());
    let d = w.change(b, &doc, "kaputt", broken).unwrap();
    let r = d.reject.clone().unwrap();
    assert_eq!((r.why, r.items[0].key.clone()), (Why::Regen, format!("d/{doc}/f/10")), "{}", r.text);
    w.same();
    // the person may not force it, the host may
    let (t, _) = w.people[b].r.again(&d, &Default::default(), true).unwrap();
    w.send(b, t.clone());
    w.settle();
    assert_eq!(w.people[b].refused.pop().unwrap().reject.unwrap().why, Why::Denied);
    w.send(h, Txn { id: new_uid(), ..t });
    w.settle();
    w.same();
    // what failed already does not block other work
    let d = w.change(b, &doc, "Name", |m| m.features.last_mut().unwrap().name = "Neu".into());
    assert!(d.is_none(), "{d:?}");
    // a mate that cannot be met is found too
    let shaft = w.uid("SHAFT");
    let _ = shaft;
    let key = format!("d/{}/c/102", w.a.root);
    let mut v = (*w.a.store.get(&key).unwrap().val).clone();
    v["constraints"][1]["b"] = json!(AsmRef::AsmPlane(999));
    let r = w.meta(h, &key, Some(v)).unwrap().reject.unwrap();
    assert_eq!((r.why, r.items[0].key.as_str()), (Why::Regen, key.as_str()));
    w.same();
}

#[test]
fn everybody_works_only_where_he_may() {
    let mut w = World::new(&asm_project());
    let h = w.join("host1", "host");
    let (e, g, v, p) = (w.join("eva", "engineer"), w.join("gast", "guest"), w.join("rev", "reviewer"), w.join("pia", "manager"));
    let (plate, shaft) = (w.uid("BASE_PLATE"), w.uid("SHAFT"));
    let deeper = |m: &mut ModelData| *depth(m, 10) = Dim::v(21.0);
    for who in [e, g, v, p] {
        assert_eq!(w.change(who, &plate, "x", deeper).unwrap().reject.unwrap().why, Why::Denied);
    }
    // assigned through the component: she may change its part, not the others
    let scope = format!("d/{}/c/102", w.a.root);
    let o = Ownership { owners: vec!["eva".into()], ..Ownership::new(&scope) };
    assert!(w.meta(p, &roles::own_key(&scope), Some(json!(o))).is_none(), "die Projektleitung verteilt");
    assert!(w.change(e, &shaft, "länger", |m| *depth(m, 10) = Dim::v(170.0)).is_none());
    assert_eq!(w.change(e, &plate, "x", deeper).unwrap().reject.unwrap().why, Why::Denied);
    // she cannot give herself more
    let mine = Ownership { owners: vec!["eva".into()], ..Ownership::new(roles::ALL) };
    assert_eq!(w.meta(e, &roles::own_key(roles::ALL), Some(json!(mine))).unwrap().reject.unwrap().why, Why::Denied);
    let me = Person { role: "admin".into(), ..one::<Person>(&w.a.store, "user", "eva").unwrap() };
    assert_eq!(w.meta(e, "m/user/eva", Some(json!(me))).unwrap().reject.unwrap().why, Why::Denied);
    // but may ask, and the owner of the plan grants it for a while
    let sc = format!("D/{plate}");
    let ask = Ownership { requests: vec![("eva".into(), w.a.now + 3600_000, "Bohrung passt nicht".into())], ..Ownership::new(&sc) };
    assert!(w.meta(e, &roles::own_key(&sc), Some(json!(ask))).is_none());
    let mut o: Ownership = roles::read(&w.a.store.get(&roles::own_key(&sc)).unwrap().val).unwrap();
    o.guests = vec![("eva".into(), now_ms() + 3600_000)];
    assert!(w.meta(p, &roles::own_key(&sc), Some(json!(o))).is_none());
    let o: Ownership = roles::read(&w.a.store.get(&roles::own_key(&sc)).unwrap().val).unwrap();
    assert!(o.requests.is_empty());
    assert!(w.change(e, &plate, "x", deeper).is_none());
    // the plate moved the block and with it the shaft she answers for
    let hi = w.change(h, &plate, "dicker", |m| *depth(m, 10) = Dim::v(40.0));
    assert!(hi.is_none());
    assert!(w.notices.iter().any(|n| n.0 == "eva"), "{:?}", w.notices);
    // rules for one person: no dimension changes, although assigned
    let g1 = Grant { id: "g1".into(), who: "eva".into(), scope: format!("D/{shaft}"), allow: vec![], deny: vec![Perm::ModifyDimensions] };
    assert!(w.meta(h, "m/grant/g1", Some(json!(g1))).is_none());
    assert_eq!(w.change(e, &shaft, "länger", |m| *depth(m, 10) = Dim::v(175.0)).unwrap().reject.unwrap().why, Why::Denied);
    assert!(w.change(e, &shaft, "Name", |m| m.features.last_mut().unwrap().name = "Welle".into()).is_none());
    // a new part belongs to whoever makes it
    let mut n = ModelData::new_part("STIFT");
    n.uid = new_uid();
    let doc = n.uid.clone();
    let mut l = vec![];
    let old = AssemblyData { uid: w.a.root.clone(), ..AssemblyData::new("ASM0001") };
    let mut new = old.clone();
    new.add_part(n, None);
    new.components.push(Component::new(300, "STIFT", Placement::default()));
    l.extend(diff_asm(&old, &new, None, &|_| false));
    let d = w.doit(e, "Stift", l);
    assert!(d.is_none(), "{d:?}");
    assert_eq!(roles::owners(&w.a.store, &format!("d/{doc}/f/1")), ["eva"]);
    // frozen: nobody at all
    let f = Freeze { id: "f1".into(), scope: format!("D/{shaft}"), reason: "Freigabe".into(), by: String::new(), time: 0, rev: 0 };
    assert_eq!(w.meta(e, "m/freeze/f1", Some(json!(f))).unwrap().reject.unwrap().why, Why::Denied);
    assert!(w.meta(h, "m/freeze/f1", Some(json!(f))).is_none());
    assert_eq!(w.change(h, &shaft, "x", |m| *depth(m, 10) = Dim::v(171.0)).unwrap().reject.unwrap().why, Why::Frozen);
    // paused: only who manages the session goes on
    let mut s = w.a.session().unwrap();
    s.paused = true;
    assert_eq!(w.meta(e, SESSION, Some(json!(s))).unwrap().reject.unwrap().why, Why::Denied);
    assert!(w.meta(h, SESSION, Some(json!(s))).is_none());
    assert_eq!(w.change(e, &plate, "x", |m| *depth(m, 10) = Dim::v(11.0)).unwrap().reject.unwrap().why, Why::Paused);
    w.same();
    assert!(allowed(&w.a.store, "gast", Perm::View, Some(&format!("D/{plate}"))));
}

#[test]
fn locks_keep_others_out_and_run_out() {
    let mut w = World::new(&asm_project());
    let (h, b) = (w.join("host1", "host"), w.join("ben", "lead"));
    let doc = w.uid("BASE_PLATE");
    let hole = format!("d/{doc}/f/11");
    let t0 = w.a.now;
    w.a.lock("ben", &hole, LockKind::Auto).unwrap();
    // the hole and what it is built on
    assert!(w.a.lock("host1", &hole, LockKind::Auto).is_err());
    let r = w.change(h, &doc, "x", |m| m.features.iter_mut().find(|f| f.id == 11).unwrap().name = "Y".into()).unwrap().reject.unwrap();
    assert_eq!((r.why, r.items[0].by.as_str()), (Why::Locked, "ben"));
    assert!(w.change(b, &doc, "x", |m| m.features.iter_mut().find(|f| f.id == 11).unwrap().name = "Y".into()).is_none(), "der Inhaber arbeitet weiter");
    // another part is not affected
    let shaft = w.uid("SHAFT");
    assert!(w.change(h, &shaft, "x", |m| *depth(m, 10) = Dim::v(171.0)).is_none());
    // asked for and handed over
    w.a.ask_lock("host1", &hole);
    w.a.move_lock("ben", &hole, "host1").unwrap();
    assert_eq!(w.a.lock_list()[0].by, "host1");
    assert!(w.a.move_lock("ben", &hole, "ben").is_err());
    w.a.move_lock("host1", &hole, "").unwrap();
    assert!(w.a.lock_list().is_empty());
    // not renewed: gone after half a minute; a reservation stays longer and survives leaving
    w.a.lock("ben", &hole, LockKind::Auto).unwrap();
    w.a.lock("ben", &format!("D/{shaft}"), LockKind::Manual).unwrap();
    w.a.tick(t0 + 31_000);
    assert_eq!(w.a.lock_list().len(), 1);
    w.a.left("ben");
    assert_eq!(w.a.lock_list().len(), 1);
    w.a.now = t0 + 32_000;
    assert_eq!(w.change(h, &shaft, "x", |m| *depth(m, 10) = Dim::v(172.0)).unwrap().reject.unwrap().why, Why::Locked);
}

#[test]
fn undo_takes_back_only_ones_own() {
    let mut w = World::new(&asm_project());
    let (h, b) = (w.join("host1", "host"), w.join("ben", "lead"));
    let (plate, shaft) = (w.uid("BASE_PLATE"), w.uid("SHAFT"));
    let sum0 = w.a.store.sum();
    assert!(w.change(b, &shaft, "länger", |m| *depth(m, 10) = Dim::v(170.0)).is_none());
    assert!(w.change(h, &plate, "dicker", |m| *depth(m, 10) = Dim::v(40.0)).is_none());
    let undo = |w: &mut World, u: &str, redo| {
        let n = w.people.iter().map(|p| p.refused.len()).sum::<usize>();
        w.a.undo(u, new_uid(), redo, None);
        w.settle();
        w.same();
        w.people.iter().map(|p| p.refused.len()).sum::<usize>() == n
    };
    assert!(undo(&mut w, "ben", false));
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(160.0));
    assert_eq!(*depth(&mut w.part(h, &plate), 10), Dim::v(40.0));
    assert!(!undo(&mut w, "ben", false), "er hat nichts weiter");
    assert!(undo(&mut w, "ben", true));
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(170.0));
    assert!(undo(&mut w, "ben", false));
    assert!(undo(&mut w, "host1", false));
    // placements come from the solver again
    let near = |a: &Store, b: &Store| {
        for (k, e) in a.iter().filter(|(k, _)| k.contains("/c/")) {
            let (x, y): (Component, Component) = (serde_json::from_value((*e.val).clone()).unwrap(), serde_json::from_value((*b.get(k).unwrap().val).clone()).unwrap());
            assert!((x.placement.pos - y.placement.pos).length() < 1e-6, "{k}");
        }
    };
    let _ = sum0;
    near(&w.a.journal.state_at(0).unwrap(), &w.a.store);
    // changed by somebody else since: the undo is refused, not forced
    assert!(w.change(b, &shaft, "länger", |m| *depth(m, 10) = Dim::v(170.0)).is_none());
    assert!(w.change(h, &shaft, "kürzer", |m| *depth(m, 10) = Dim::v(150.0)).is_none());
    assert!(!undo(&mut w, "ben", false));
    assert_eq!(w.people[b].refused.last().unwrap().reject.as_ref().unwrap().why, Why::Conflict);
    // others build on it: refused as well
    let l = w.diff(b, &plate, |m| {
        let mut f = m.feature(FRONT_ID).unwrap().clone();
        (f.id, f.name) = (40, "DTM".into());
        f.kind = FeatureKind::DatumPlane(DatumPlaneDef { reference: Some(PlaneRef::Datum(FRONT_ID)), ..plane_def() });
        m.features.push(f);
    });
    assert!(w.doit(b, "Ebene", l).is_none());
    let d = w.change(h, &plate, "darauf", |m| {
        let mut f = m.feature(10).unwrap().clone();
        f.id = 41;
        if let FeatureKind::Extrude(e) = &mut f.kind {
            e.plane = Some(PlaneRef::Datum(40));
        }
        m.features.push(f);
    });
    assert!(d.is_none(), "{d:?}");
    assert!(!undo(&mut w, "ben", false));
    assert_eq!(w.people[b].refused.last().unwrap().reject.as_ref().unwrap().why, Why::Broken);
    // the host takes a change of somebody else back, a guest does not
    let c = w.a.journal.heads.iter().rev().find(|h| h.label == "kürzer").unwrap().seq;
    w.join("gast", "guest");
    w.a.undo("gast", new_uid(), false, Some(c));
    w.settle();
    assert_eq!(w.people[2].refused.last().unwrap().reject.as_ref().unwrap().why, Why::Denied);
    w.a.undo("ben", new_uid(), false, Some(c));
    w.settle();
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(170.0));
    w.same();
}

#[test]
fn an_earlier_state_comes_back_as_a_new_change() {
    let mut w = World::new(&asm_project());
    let h = w.join("host1", "host");
    let (plate, shaft) = (w.uid("BASE_PLATE"), w.uid("SHAFT"));
    let v = json!(Version { id: "v1".into(), name: "Stand 1".into(), text: String::new(), seq: 999, rev: 999, by: String::new(), time: 0, tags: vec![], auto: false, released: false });
    assert!(w.meta(h, "m/ver/v1", Some(v)).is_none());
    let at = one::<Version>(&w.a.store, "ver", "v1").unwrap();
    assert_eq!((at.seq, at.rev, at.by.as_str()), (w.a.seq - 1, 0, "host1"));
    assert!(w.change(h, &shaft, "länger", |m| *depth(m, 10) = Dim::v(170.0)).is_none());
    assert!(w.change(h, &plate, "dicker", |m| *depth(m, 10) = Dim::v(22.0)).is_none());
    // one part only
    w.a.restore("host1", new_uid(), at.seq, &format!("D/{plate}"));
    w.settle();
    w.same();
    assert_eq!(*depth(&mut w.part(h, &plate), 10), Dim::v(15.0));
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(170.0));
    // everything
    w.a.restore("host1", new_uid(), at.seq, roles::ALL);
    w.settle();
    w.same();
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(160.0));
    assert!(w.people[h].refused.is_empty(), "{:?}", w.people[h].refused);
    assert_eq!(w.a.rev, 4);
    // a restore can be undone like any other change
    w.a.undo("host1", new_uid(), false, None);
    w.settle();
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(170.0));
}

#[test]
fn chat_tasks_reviews() {
    let mut w = World::new(&asm_project());
    let h = w.join("host1", "host");
    let (a, b, r) = (w.join("anna", "engineer"), w.join("bert", "engineer"), w.join("rita", "reviewer"));
    // messages: author and time are the host's
    let m = Message { id: "m1".into(), chan: GLOBAL.into(), text: "Hallo".into(), by: "host1".into(), time: 5, ..Default::default() };
    assert!(w.meta(a, "m/msg/m1", Some(json!(m))).is_none());
    let m: Message = one(&w.a.store, "msg", "m1").unwrap();
    assert_eq!(m.by, "anna");
    assert!(m.time > 5);
    let mut x = m.clone();
    x.text = "Gefälscht".into();
    assert!(w.meta(b, "m/msg/m1", Some(json!(x))).is_some());
    // two reactions at the same time
    let mut x = m.clone();
    x.reactions.insert("👍".into(), vec!["bert".into()]);
    let mut y = m.clone();
    y.reactions.insert("👍".into(), vec!["rita".into()]);
    let e = |v: &Message| vec![Edit { key: "m/msg/m1".into(), val: Some(json!(v)), after: None, soft: false }];
    let (t1, t2) = (w.edit(b, "r", e(&x)).unwrap(), w.edit(r, "r", e(&y)).unwrap());
    w.send(b, t1);
    w.send(r, t2);
    w.settle();
    assert_eq!(one::<Message>(&w.a.store, "msg", "m1").unwrap().reactions["👍"], ["bert", "rita"]);
    // private talk: others can neither write into it nor pose as members
    let id = direct_id("anna", "bert");
    let ch = Channel { id: id.clone(), name: String::new(), kind: ChanKind::Direct, members: vec!["anna".into(), "bert".into()], about: None, pinned: vec![], voice: true };
    assert!(w.meta(r, &format!("m/chan/{id}"), Some(json!(ch))).is_some());
    assert!(w.meta(a, &format!("m/chan/{id}"), Some(json!(ch))).is_none());
    let m = Message { id: "m2".into(), chan: id, text: "x".into(), ..Default::default() };
    assert!(w.meta(r, "m/msg/m2", Some(json!(m))).is_some());
    assert!(w.meta(b, "m/msg/m2", Some(json!(m))).is_none());
    let k = w.a.store.get("m/msg/m2").unwrap().val.clone();
    use freo::collab::policy::{sees, Seen};
    assert!(matches!(sees(&w.a.store, "rita", "m/msg/m2", &k), Seen::No));
    assert!(matches!(sees(&w.a.store, "anna", "m/msg/m2", &k), Seen::Yes));

    // tasks
    let shaft = w.uid("SHAFT");
    let scope = format!("D/{shaft}");
    let mut t = Task::new(TaskKind::Change, "Welle länger");
    t.assignees = vec!["anna".into()];
    t.criteria = vec![Check { id: "c".into(), text: "170 mm".into(), done: false }];
    let key = format!("m/task/{}", t.id);
    assert!(w.meta(b, &key, Some(json!(t))).is_some(), "Konstrukteure verteilen keine Aufgaben an andere");
    assert!(w.meta(h, &key, Some(json!(t))).is_none());
    assert!(w.meta(h, &roles::own_key(&scope), Some(json!(Ownership { owners: vec!["anna".into()], ..Ownership::new(&scope) }))).is_none());
    let get = |w: &World| one::<Task>(&w.a.store, "task", &t.id).unwrap();
    assert_eq!((get(&w).no, get(&w).status), (1, Work::Assigned));
    let set = |w: &mut World, who, st| {
        let mut x = get(w);
        x.status = st;
        w.meta(who, &key, Some(json!(x)))
    };
    assert!(set(&mut w, b, Work::InProgress).is_some());
    assert!(set(&mut w, a, Work::InProgress).is_none());
    assert!(set(&mut w, a, Work::Approved).is_some());
    assert!(set(&mut w, a, Work::Completed).is_some(), "Abnahmekriterium offen");
    // a circle of waiting tasks
    let mut u = Task::new(TaskKind::Task, "B");
    u.needs = vec![t.id.clone()];
    assert!(w.meta(h, &format!("m/task/{}", u.id), Some(json!(u))).is_none());
    let mut x = get(&w);
    x.needs = vec![u.id.clone()];
    assert!(w.meta(h, &key, Some(json!(x))).is_some());

    // review of exactly this revision
    assert!(w.change(a, &shaft, "170", |m| *depth(m, 10) = Dim::v(170.0)).is_none());
    let mk = |by: &[&str]| Review { id: new_uid(), no: 0, title: "Welle".into(), text: String::new(), scope: scope.clone(), rev: 0, sum: [0; 4], from_rev: 0, by: String::new(), time: 0, reviewers: by.iter().map(|s| s.to_string()).collect(), needed: 1, votes: vec![], state: ReviewState::Open, release: true, checklist: vec![], task: Some(t.id.clone()) };
    assert!(w.meta(a, "m/review/x", Some(json!(Review { id: "x".into(), ..mk(&["anna"]) }))).is_some(), "nicht sich selbst");
    assert!(w.meta(a, "m/review/x", Some(json!(Review { id: "x".into(), ..mk(&["bert"]) }))).is_some(), "der darf nicht freigeben");
    let v = mk(&["rita"]);
    let k = format!("m/review/{}", v.id);
    assert!(w.meta(a, &k, Some(json!(v))).is_none());
    assert_eq!(get(&w).status, Work::AwaitingReview);
    let vote = |w: &World, who: &str, s, text: &str| {
        let mut x: Review = roles::read(&w.a.store.get(&k).unwrap().val).unwrap();
        x.votes.push(Vote { by: who.into(), verdict: s, text: text.into(), time: 0 });
        Some(json!(x))
    };
    let x = vote(&w, "anna", ReviewState::Approved, "");
    assert!(w.meta(a, &k, x).is_some());
    // she goes on working: the submitted state is no longer the current one
    assert!(w.change(a, &shaft, "171", |m| *depth(m, 10) = Dim::v(171.0)).is_none());
    let x = vote(&w, "rita", ReviewState::Approved, "");
    let d = w.meta(r, &k, x).unwrap().reject.unwrap();
    assert!(d.text.contains("geändert"), "{}", d.text);
    w.a.undo("anna", new_uid(), false, None);
    w.settle();
    let x = vote(&w, "rita", ReviewState::Changes, "");
    assert!(w.meta(r, &k, x).is_some(), "ohne Begründung");
    let x = vote(&w, "rita", ReviewState::Approved, "gut");
    assert!(w.meta(r, &k, x).is_none());
    assert_eq!(get(&w).status, Work::Approved);
    let f: Vec<Freeze> = all(&w.a.store, "freeze");
    assert_eq!((f.len(), f[0].scope.clone()), (1, scope.clone()));
    assert!(all::<Version>(&w.a.store, "ver")[0].released);
    assert_eq!(w.change(a, &shaft, "x", |m| *depth(m, 10) = Dim::v(172.0)).unwrap().reject.unwrap().why, Why::Frozen);
    w.same();
}

#[test]
fn the_host_goes_on_after_a_crash() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("s");
    let mut w = World::new(&asm_project());
    w.a = Authority::create(&asm_project(), session(), person("host1", "host"), Some(dir.clone())).unwrap();
    let h = w.join("host1", "host");
    let shaft = w.uid("SHAFT");
    let l = w.diff(h, &shaft, |m| *depth(m, 10) = Dim::v(170.0));
    let last = w.edit(h, "170", l).unwrap();
    w.send(h, last.clone());
    w.settle();
    let (sum, seq) = (w.a.store.sum(), w.a.seq);
    // no goodbye: the object is just gone
    w.a = Authority::create(&asm_project(), session(), person("host1", "host"), None).unwrap();
    w.a = Authority::open(&dir).unwrap();
    assert_eq!((w.a.store.sum(), w.a.seq), (sum, seq));
    // the answer got lost: sent again it is recognised
    w.send(h, last);
    w.settle();
    assert_eq!(w.a.seq, seq);
    // undo knows what was done before
    w.a.undo("host1", new_uid(), false, None);
    w.settle();
    w.same();
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(160.0));
}

#[test]
fn a_full_disk_refuses_and_nothing_is_half_done() {
    let t = tempfile::tempdir().unwrap();
    let mut w = World::new(&asm_project());
    w.a = Authority::create(&asm_project(), session(), person("host1", "host"), Some(t.path().join("s"))).unwrap();
    let h = w.join("host1", "host");
    let shaft = w.uid("SHAFT");
    let room = Arc::new(std::sync::atomic::AtomicU64::new(10));
    w.a.journal.room = Some(room.clone());
    let d = w.change(h, &shaft, "170", |m| *depth(m, 10) = Dim::v(170.0)).unwrap();
    assert_eq!(d.reject.as_ref().unwrap().why, Why::Storage);
    w.same();
    // space again: the kept change goes through
    room.store(u64::MAX / 2, std::sync::atomic::Ordering::Relaxed);
    let (x, from) = w.people[h].r.again(&d, &Default::default(), false).unwrap();
    w.people[h].r.queue(x.clone(), from, false);
    w.send(h, x);
    w.settle();
    w.same();
    assert_eq!(*depth(&mut w.part(h, &shaft), 10), Dim::v(170.0));
}

/// Five people work at random, their messages arrive in any order between people and some twice.
#[test]
fn random_work_ends_the_same_everywhere() {
    let mut x = 88172645463325252u64;
    let mut rnd = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    let mut w = World::new(&asm_project());
    for (i, id) in ["host1", "a", "bb", "ccc", "dddd"].iter().enumerate() {
        w.join(id, if i == 0 { "host" } else { "lead" });
    }
    let parts: Vec<String> = ["BASE_PLATE", "PILLOW_BLOCK", "SHAFT", "BOLT_M10"].iter().map(|n| w.uid(n)).collect();
    let mut wire: Vec<Vec<Txn>> = vec![vec![]; 5];
    let mut made = 0;
    for step in 0..400 {
        let who = rnd(5);
        let doc = parts[rnd(4)].clone();
        let (kind, val, pick) = (rnd(10), rnd(1000) as f64 * 0.01, rnd(50));
        let id = w.a.lease(&w.people[who].r.me.clone(), &doc, false, 1).first().copied();
        let l = w.diff(who, &doc, |m| match kind {
            0..=3 => {
                let n = m.features.len();
                let f = &mut m.features[pick % n];
                if let FeatureKind::Extrude(e) = &mut f.kind {
                    e.depth = Dim::v(10.0 + val);
                } else {
                    f.hidden = !f.hidden;
                }
            }
            4 => {
                let n = m.features.len();
                m.features[pick % n].name = format!("N{step}");
            }
            5 | 6 => {
                let Some(id) = id else { return };
                let mut f = m.feature(FRONT_ID).unwrap().clone();
                (f.id, f.name) = (id, format!("DTM{id}"));
                let on = m.features.iter().rev().find(|f| matches!(f.kind, FeatureKind::DatumPlane(_))).map_or(FRONT_ID, |f| f.id);
                f.kind = FeatureKind::DatumPlane(DatumPlaneDef { reference: Some(PlaneRef::Datum(on)), ..plane_def() });
                m.features.push(f);
            }
            7 => {
                if let Some(i) = m.features.iter().rposition(|f| f.id > 11) {
                    m.features.remove(i);
                }
            }
            8 => {
                let n = m.features.len();
                if n > 8 {
                    m.features.swap(n - 1, n - 2);
                }
            }
            _ => m.density = 1e-6 * (1.0 + val),
        });
        if let Some(t) = w.edit(who, &format!("Schritt {step}"), l) {
            made += 1;
            wire[who].push(t);
        }
        // some messages arrive now, in each person's order
        for _ in 0..rnd(4) {
            let u = rnd(5);
            if !wire[u].is_empty() {
                let t = wire[u].remove(0);
                w.send(u, t.clone());
                if rnd(5) == 0 {
                    w.send(u, t);
                }
            }
        }
        if rnd(12) == 0 {
            let u = w.people[rnd(5)].r.me.clone();
            w.a.undo(&u, new_uid(), rnd(3) == 0, None);
        }
        if rnd(3) == 0 {
            w.settle();
        }
    }
    for u in 0..5 {
        for t in std::mem::take(&mut wire[u]) {
            w.send(u, t);
        }
    }
    w.settle();
    w.same();
    let refused: usize = w.people.iter().map(|p| p.refused.len()).sum();
    // every change is either in the project or was given back with a reason
    let ids: std::collections::HashSet<&String> = w.a.journal.heads.iter().map(|h| &h.id).collect();
    let back: usize = w.people.iter().flat_map(|p| &p.refused).filter(|d| !d.pending.txn.ops.is_empty() && !ids.contains(&d.pending.txn.id)).count();
    let done = w.a.journal.heads.iter().filter(|h| h.label.starts_with("Schritt")).count();
    assert!(done + back <= made && done + back + 20 >= made, "{done} übernommen, {back} zurückgegeben, {made} gemacht");
    assert!(done > made / 3, "{done} von {made}, {refused} abgelehnt");
    // regenerating the shared result anywhere gives what the host has
    let p = Project::from_store(&w.a.store, &|v| w.a.blobs.resolve(v)).unwrap();
    let Root::Asm(a) = p.root else { unreachable!() };
    let r = regen(&a, &mut PartCache::default(), &RegenOpts::default());
    for c in &a.components {
        if r.status[&c.id].is_full() {
            assert!((r.placements[&c.id].pos - c.placement.pos).length() < 1e-5, "{}", c.part);
        }
    }
}
