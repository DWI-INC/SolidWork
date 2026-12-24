//! Roles, permissions and what they apply to. The host checks every operation against these
//! rules; the window only uses them to say beforehand what will be refused.

use super::entity::*;
use super::meta::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

macro_rules! perms {
    ($($v:ident $label:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum Perm { $($v,)* }
        impl Perm {
            pub const ALL: &'static [Perm] = &[$(Perm::$v,)*];
            pub fn label(self) -> &'static str { match self { $(Perm::$v => $label,)* } }
        }
    };
}

perms! {
    View "Geometrie ansehen",
    CreateComponents "Komponenten erstellen",
    EditComponents "Komponenten bearbeiten",
    EditSketches "Skizzen bearbeiten",
    ModifyDimensions "Maße ändern",
    EditConstraints "Skizzenbedingungen bearbeiten",
    ChangeMaterials "Materialien ändern",
    ModifyMates "Zusammenbau-Bedingungen ändern",
    CreateDrawings "Zeichnungen erstellen",
    RunSimulations "Simulationen ausführen",
    ModifyParameters "Projektparameter ändern",
    Delete "Elemente löschen",
    Export "Dateien exportieren",
    CreateTasks "Aufgaben erstellen",
    AssignTasks "Aufgaben zuweisen",
    Approve "Änderungen freigeben",
    Reject "Änderungen ablehnen",
    ManageVersions "Versionen verwalten",
    Chat "Chat verwenden",
    Voice "Sprache verwenden",
    ShareView "Ansicht teilen",
    Annotate "Anmerkungen setzen",
    Invite "Teilnehmer einladen",
    ManagePermissions "Rechte verwalten",
    ManageSession "Sitzung verwalten",
}

impl Perm {
    /// Changes to the model: roles marked "nur im zugewiesenen Bereich" have these only there.
    pub fn is_modelling(self) -> bool {
        use Perm::*;
        matches!(self, EditComponents | EditSketches | ModifyDimensions | EditConstraints | ChangeMaterials | ModifyMates | CreateDrawings | RunSimulations | ModifyParameters | Delete)
    }
}

pub const HOST: &str = "host";
pub const GUEST: &str = "guest";

/// The roles every session starts with.
pub fn default_roles() -> Vec<Role> {
    use Perm::*;
    let all: Vec<Perm> = Perm::ALL.to_vec();
    let talk = [View, Chat, Voice, ShareView, Annotate];
    let model = [CreateComponents, EditComponents, EditSketches, ModifyDimensions, EditConstraints, ChangeMaterials, ModifyMates, CreateDrawings, RunSimulations, ModifyParameters, Delete, Export];
    let r = |id: &str, name: &str, rank: u8, assigned_only: bool, perms: Vec<Perm>| Role { id: id.into(), name: name.into(), rank, assigned_only, builtin: true, perms };
    let with = |a: &[Perm], b: &[Perm]| -> Vec<Perm> { a.iter().chain(b).copied().collect() };
    vec![
        r(HOST, "Host", 100, false, all.clone()),
        r("admin", "Administrator", 90, false, all),
        r("manager", "Projektleiter", 70, false, with(&talk, &[CreateTasks, AssignTasks, ManageVersions, Invite, Export])),
        r("lead", "Leitender Konstrukteur", 60, false, with(&with(&talk, &model), &[CreateTasks, AssignTasks, Approve, Reject, ManageVersions, Invite])),
        r("engineer", "Konstrukteur", 40, true, with(&with(&talk, &model), &[CreateTasks])),
        r("designer", "Gestalter", 30, true, with(&talk, &[CreateComponents, EditComponents, EditSketches, ModifyDimensions, EditConstraints, ChangeMaterials, ModifyMates, CreateTasks])),
        r("reviewer", "Prüfer", 30, false, with(&talk, &[CreateTasks, Approve, Reject])),
        r("observer", "Beobachter", 10, false, vec![View, Chat, Voice]),
        r(GUEST, "Gast", 0, false, vec![View]),
    ]
}

/// The whole project.
pub const ALL: &str = "*";

pub fn area_scope(id: &str) -> String {
    format!("area/{id}")
}

/// The entry that keeps who is responsible for a scope.
pub fn own_key(scope: &str) -> Key {
    format!("m/own/{}", if scope == ALL { "all".to_string() } else { scope.replace('/', ".") })
}

pub fn read<T: serde::de::DeserializeOwned>(v: &Value) -> Option<T> {
    T::deserialize(v).ok()
}

pub fn all<T: serde::de::DeserializeOwned>(s: &Store, kind: &str) -> Vec<T> {
    s.ordered(&format!("m/{kind}/")).into_iter().filter_map(|(_, e)| read(&e.val)).collect()
}

pub fn one<T: serde::de::DeserializeOwned>(s: &Store, kind: &str, id: &str) -> Option<T> {
    s.get(&format!("m/{kind}/{id}")).and_then(|e| read(&e.val))
}

/// How narrowly a scope is drawn; the narrowest rule decides.
fn width(scope: &str) -> u8 {
    match scope {
        ALL => 0,
        s if s.starts_with("area/") => 1,
        s if s.starts_with("D/") => 2,
        s if s.contains("/c/") => 3,
        _ => 4,
    }
}

/// Whether `scope` contains the entity `key`.
pub fn covers(s: &Store, scope: &str, key: &str) -> bool {
    covers_at(s, scope, key, 0)
}

fn covers_at(s: &Store, scope: &str, key: &str, depth: u8) -> bool {
    if scope == ALL || scope == key {
        return true;
    }
    let part_of = |k: &str| -> Option<String> { k.contains("/c/").then(|| s.get(k).and_then(|e| e.val["part"].as_str().map(str::to_string))).flatten() };
    if let Some(doc) = scope.strip_prefix("D/") {
        // a part's component instances belong to it
        return doc_of(key) == Some(doc) || part_of(key).as_deref() == Some(doc);
    }
    if let Some(id) = scope.strip_prefix("area/") {
        if depth > 16 {
            return false;
        }
        let Some(a) = one::<Area>(s, "area", id) else { return false };
        return a.members.iter().any(|m| covers_at(s, m, key, depth + 1)) || all::<Area>(s, "area").iter().any(|c| c.parent.as_deref() == Some(id) && covers_at(s, &area_scope(&c.id), key, depth + 1));
    }
    // a component stands for its part as well
    if let Some(p) = part_of(scope) {
        return doc_of(key) == Some(p.as_str());
    }
    false
}

/// The people responsible for an entity, from the narrowest assignment that covers it.
pub fn owners(s: &Store, key: &str) -> Vec<Uid> {
    let mut l: Vec<Ownership> = all::<Ownership>(s, "own").into_iter().filter(|o| !o.owners.is_empty() && covers(s, &o.scope, key)).collect();
    l.sort_by_key(|o| std::cmp::Reverse(width(&o.scope)));
    let Some(w) = l.first().map(|o| width(&o.scope)) else { return vec![] };
    let mut out: Vec<Uid> = l.into_iter().take_while(|o| width(&o.scope) == w).flat_map(|o| o.owners).collect();
    out.sort();
    out.dedup();
    out
}

/// Whether `user` answers for the entity through any assignment (also of something larger).
pub fn assigned(s: &Store, user: &str, key: &str) -> bool {
    all::<Ownership>(s, "own").iter().any(|o| o.has(user, now_ms()) && covers(s, &o.scope, key))
}

pub fn role_of(s: &Store, user: &str) -> Option<Role> {
    let u: Person = one(s, "user", user)?;
    one(s, "role", &u.role)
}

/// May `user` do `p` to the entity `key` (or to the project as a whole)?
pub fn allowed(s: &Store, user: &str, p: Perm, key: Option<&str>) -> bool {
    let Some(u) = one::<Person>(s, "user", user) else { return false };
    if u.state != PersonState::Member {
        return false;
    }
    if u.role == HOST {
        return true;
    }
    let Some(role) = one::<Role>(s, "role", &u.role) else { return false };
    // rules for this person or role that name the permission and cover the entity: narrowest
    // first, a person's before a role's, a refusal before a permission
    let mut rules: Vec<(u8, bool, bool)> = vec![];
    for g in all::<Grant>(s, "grant") {
        let person = g.who == user;
        if !person && g.who != format!("role:{}", u.role) {
            continue;
        }
        let hit = match key {
            Some(k) => covers(s, &g.scope, k),
            None => g.scope == ALL,
        };
        if !hit {
            continue;
        }
        if g.deny.contains(&p) {
            rules.push((width(&g.scope), person, false));
        } else if g.allow.contains(&p) {
            rules.push((width(&g.scope), person, true));
        }
    }
    if let Some(best) = rules.iter().max_by_key(|r| (r.0, r.1, !r.2)) {
        return best.2;
    }
    if !role.perms.contains(&p) {
        return false;
    }
    match key {
        Some(k) if role.assigned_only && p.is_modelling() => assigned(s, user, k),
        _ => true,
    }
}

/// The permissions an operation on a CAD entity needs, from what it changes.
pub fn needed(key: &str, old: Option<&Value>, new: Option<&Value>) -> HashSet<Perm> {
    let mut out = HashSet::new();
    let mut parts = key.split('/');
    let (first, _, kind, id) = (parts.next(), parts.next(), parts.next(), parts.next());
    let kind_of_doc = |v: Option<&Value>| v.and_then(|v| v["kind"].as_str()).map(str::to_string);
    match (first, kind) {
        (Some("D"), _) => {
            let drawing = kind_of_doc(old.or(new)).as_deref() == Some("drawing");
            out.insert(match (old, new) {
                (None, _) if drawing => Perm::CreateDrawings,
                (None, _) => Perm::CreateComponents,
                (_, None) => Perm::Delete,
                _ if drawing => Perm::CreateDrawings,
                _ => Perm::EditComponents,
            });
        }
        (_, Some("s")) => {
            out.insert(Perm::CreateDrawings);
        }
        (_, Some("p")) => {
            out.insert(Perm::ModifyParameters);
        }
        (_, Some("c")) => {
            out.insert(match (old, new) {
                (None, _) => Perm::CreateComponents,
                (_, None) => Perm::Delete,
                _ => Perm::ModifyMates,
            });
        }
        (_, Some("x" | "a" | "e")) => {
            out.insert(match id.unwrap_or_default() {
                "relations" | "designated" | "restricted" | "family" => Perm::ModifyParameters,
                "appearance" | "density" | "feature_colors" => Perm::ChangeMaterials,
                "sims" => Perm::RunSimulations,
                "annots" | "annot_groups" | "views" | "combos" | "combo_default" => Perm::Annotate,
                "mechanism" => Perm::ModifyMates,
                _ => Perm::EditComponents,
            });
        }
        _ => match (old, new) {
            (_, None) => {
                out.insert(Perm::Delete);
            }
            (None, Some(_)) => {
                out.insert(Perm::EditComponents);
            }
            (Some(a), Some(b)) => feature_changes(a, b, &mut vec![], &mut out),
        },
    }
    out
}

/// Tells sketches, their constraints and plain numbers apart in a changed feature.
fn feature_changes(a: &Value, b: &Value, path: &mut Vec<String>, out: &mut HashSet<Perm>) {
    if a == b {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                path.push(k.clone());
                feature_changes(x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), path, out);
                path.pop();
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x.iter().zip(y).for_each(|(p, q)| feature_changes(p, q, path, out)),
        _ => {
            let within = |n: &str| path.iter().any(|p| p == n);
            let leaf = path.last().map(String::as_str).unwrap_or_default();
            let number = |v: &Value| v.is_number() || v.as_str().is_some_and(|s| s.trim().parse::<f64>().is_ok());
            out.insert(if within("constraints") {
                if matches!(leaf, "value" | "expr" | "label") {
                    Perm::ModifyDimensions
                } else {
                    Perm::EditConstraints
                }
            } else if within("entities") || within("sketch") || within("sections") {
                Perm::EditSketches
            } else if number(a) && number(b) && leaf != "id" {
                Perm::ModifyDimensions
            } else {
                Perm::EditComponents
            });
        }
    }
}
