//! What a client may write into the entries that are not CAD data, and who sees what.

use super::entity::*;
use super::meta::*;
use super::roles::{self, all, allowed, one, read, Perm};
use serde_json::{json, Value};

pub struct Ctx<'a> {
    pub s: &'a Store,
    pub user: &'a str,
    pub now: u64,
    pub rev: u64,
    pub seq: u64,
}

type R = Result<Value, String>;

fn no(p: Perm) -> String {
    format!("Dafür fehlt das Recht „{}“.", p.label())
}

/// Longest text of a message or description.
const TEXT: usize = 16_000;

impl Ctx<'_> {
    fn may(&self, p: Perm) -> bool {
        allowed(self.s, self.user, p, None)
    }
    fn need(&self, p: Perm) -> Result<(), String> {
        if self.may(p) {
            Ok(())
        } else {
            Err(no(p))
        }
    }
    fn next_no<T: serde::de::DeserializeOwned>(&self, kind: &str, no: impl Fn(&T) -> u64) -> u64 {
        all::<T>(self.s, kind).iter().map(no).max().unwrap_or(0) + 1
    }
}

fn val<T: serde::Serialize>(t: &T) -> R {
    serde_json::to_value(t).map_err(|e| e.to_string())
}

fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, String> {
    read(v).ok_or_else(|| "Unlesbarer Eintrag.".into())
}

/// Checks a change of `m/<kind>/<id>` and returns the value as the host stores it (authors,
/// times and numbers are always the host's).
pub fn check(c: &Ctx, key: &str, old: Option<&Value>, new: Option<&Value>) -> Result<Option<Value>, String> {
    let mut p = key.split('/').skip(1);
    let (Some(kind), Some(id)) = (p.next(), p.next()) else { return Err("Unbekannter Eintrag.".into()) };
    let Some(max) = KINDS.iter().find(|k| k.0 == kind).map(|k| k.1) else { return Err("Unbekannte Art von Eintrag.".into()) };
    if new.is_some_and(|v| serde_json::to_vec(v).map_or(true, |b| b.len() > max)) {
        return Err("Der Eintrag ist zu groß.".into());
    }
    let ses: Session = parse(&c.s.get(SESSION).ok_or("Keine Sitzung.")?.val)?;
    match kind {
        "msg" => message(c, id, old, new, &ses).map(Some),
        "chan" => channel(c, id, old, new).map(Some),
        "task" => task(c, id, old, new),
        "own" => own(c, key, old, new),
        "area" | "tmpl" => {
            c.need(Perm::AssignTasks)?;
            if kind == "area" {
                if let Some(v) = new {
                    let a: Area = parse(v)?;
                    let mut p = a.parent.clone();
                    for _ in 0..32 {
                        let Some(x) = p else { break };
                        if x == a.id {
                            return Err("Ein Bereich kann nicht in sich selbst liegen.".into());
                        }
                        p = one::<Area>(c.s, "area", &x).and_then(|a| a.parent);
                    }
                    same(&a.id, id)?;
                }
            } else if let Some(v) = new {
                same(&parse::<Template>(v)?.id, id)?;
            }
            Ok(new.cloned())
        }
        "note" => note(c, id, old, new),
        "review" => review(c, id, old, new).map(Some),
        "freeze" => {
            c.need(Perm::Approve)?;
            let Some(v) = new else { return Ok(None) };
            let mut f: Freeze = parse(v)?;
            same(&f.id, id)?;
            (f.by, f.time, f.rev) = (c.user.into(), c.now, c.rev);
            val(&f).map(Some)
        }
        "ver" => {
            c.need(Perm::ManageVersions)?;
            let mut v: Version = parse(new.ok_or("Versionen bleiben erhalten.")?)?;
            same(&v.id, id)?;
            if v.name.trim().is_empty() {
                return Err("Die Version braucht einen Namen.".into());
            }
            match old.map(parse::<Version>).transpose()? {
                Some(o) => (v.seq, v.rev, v.by, v.time, v.auto) = (o.seq, o.rev, o.by, o.time, o.auto),
                None => (v.seq, v.rev, v.by, v.time, v.auto) = (c.seq, c.rev, c.user.into(), c.now, false),
            }
            if v.released && !old.is_some_and(|o| o["released"] == true) {
                c.need(Perm::Approve)?;
            }
            val(&v).map(Some)
        }
        "branch" => {
            let o = old.map(parse::<Branch>).transpose()?;
            let mine = o.as_ref().is_some_and(|o| o.by == c.user);
            if !mine {
                // anybody who may change the model may try something out on the side
                if o.is_some() {
                    c.need(Perm::ManageVersions)?;
                } else if !c.may(Perm::EditComponents) && !roles::role_of(c.s, c.user).is_some_and(|r| r.perms.contains(&Perm::EditComponents)) {
                    return Err(no(Perm::EditComponents));
                }
            }
            let Some(v) = new else { return Ok(None) };
            let mut b: Branch = parse(v)?;
            same(&b.id, id)?;
            match o {
                Some(o) => (b.by, b.time, b.from, b.ver) = (o.by, o.time, b.from.max(o.from), o.ver + 1),
                None => (b.by, b.time, b.ver) = (c.user.into(), c.now, 1),
            }
            b.from = b.from.min(c.seq);
            val(&b).map(Some)
        }
        "page" => {
            let o = old.map(parse::<Page>).transpose()?;
            if o.as_ref().is_none_or(|o| o.by != c.user) {
                c.need(if o.is_some() { Perm::ManageVersions } else { Perm::CreateTasks })?;
            }
            let Some(v) = new else { return Ok(None) };
            let mut p: Page = parse(v)?;
            same(&p.id, id)?;
            if p.kind == PageKind::Standard {
                c.need(Perm::Approve)?;
            }
            (p.by, p.time) = (c.user.into(), c.now);
            val(&p).map(Some)
        }
        "report" => {
            let Some(v) = new else {
                if old.is_some_and(|o| o["by"] == c.user) || c.may(Perm::ManageSession) {
                    return Ok(None);
                }
                return Err(no(Perm::ManageSession));
            };
            let mut r: Report = parse(v)?;
            same(&r.id, id)?;
            if old.is_some() {
                return Err("Ergebnisse werden nicht nachträglich geändert.".into());
            }
            if r.kind == ReportKind::Simulation && !roles::role_of(c.s, c.user).is_some_and(|x| x.perms.contains(&Perm::RunSimulations)) {
                return Err(no(Perm::RunSimulations));
            }
            c.need(Perm::Annotate)?;
            (r.by, r.time, r.rev) = (c.user.into(), c.now, c.rev);
            val(&r).map(Some)
        }
        "view" => {
            c.need(Perm::ShareView)?;
            if old.is_some_and(|o| o["by"] != c.user) {
                c.need(Perm::ManageSession)?;
            }
            let Some(v) = new else { return Ok(None) };
            let mut b: Bookmark = parse(v)?;
            same(&b.id, id)?;
            (b.by, b.time) = (c.user.into(), c.now);
            val(&b).map(Some)
        }
        "user" => person(c, id, old, new).map(Some),
        "role" => role(c, id, old, new),
        "grant" => {
            c.need(Perm::ManagePermissions)?;
            let me = roles::role_of(c.s, c.user).ok_or("Keine Rolle.")?;
            let Some(v) = new else { return Ok(None) };
            let g: Grant = parse(v)?;
            same(&g.id, id)?;
            // nobody hands out what he does not have himself
            if let Some(p) = g.allow.iter().find(|p| !me.perms.contains(p)) {
                return Err(no(*p));
            }
            val(&g).map(Some)
        }
        "session" => {
            c.need(Perm::ManageSession)?;
            let mut n: Session = parse(new.ok_or("Die Sitzung hat immer Einstellungen.")?)?;
            n.host = ses.host;
            n.max_people = n.max_people.clamp(1, 250);
            if one::<Role>(c.s, "role", &n.default_role).is_none_or(|r| r.rank >= 90) {
                n.default_role = ses.default_role;
            }
            val(&n).map(Some)
        }
        _ => Err("Dieser Eintrag wird vom Host geschrieben.".into()),
    }
}

fn same(a: &str, id: &str) -> Result<(), String> {
    if a == id {
        Ok(())
    } else {
        Err("Die Kennung passt nicht zum Eintrag.".into())
    }
}

fn message(c: &Ctx, id: &str, old: Option<&Value>, new: Option<&Value>, ses: &Session) -> R {
    c.need(Perm::Chat)?;
    if !ses.chat {
        return Err("Der Chat ist in dieser Sitzung ausgeschaltet.".into());
    }
    let mut m: Message = parse(new.ok_or("Nachrichten werden zurückgezogen, nicht gelöscht.")?)?;
    same(&m.id, id)?;
    if m.text.len() > TEXT || m.links.len() > 32 {
        return Err("Die Nachricht ist zu lang.".into());
    }
    let ch: Channel = one(c.s, "chan", &m.chan).ok_or("Dieses Gespräch gibt es nicht.")?;
    if !ch.sees(c.user) {
        return Err("Dieses Gespräch ist nicht für dich.".into());
    }
    let Some(o) = old.map(parse::<Message>).transpose()? else {
        if m.text.trim().is_empty() && m.links.is_empty() {
            return Err("Die Nachricht ist leer.".into());
        }
        (m.by, m.time, m.system, m.edited, m.deleted) = (c.user.into(), c.now, false, None, false);
        m.reactions.clear();
        return val(&m);
    };
    // reactions: everybody adds and removes only his own
    let me = c.user.to_string();
    let mut r = o.reactions.clone();
    for (sign, who) in &m.reactions {
        if who.contains(&me) && sign.chars().count() <= 8 && (r.len() < 24 || r.contains_key(sign)) {
            let l = r.entry(sign.clone()).or_default();
            if !l.contains(&me) {
                l.push(me.clone());
            }
        }
    }
    for (sign, who) in r.iter_mut() {
        if !m.reactions.get(sign).is_some_and(|w| w.contains(&me)) {
            who.retain(|w| w != &me);
        }
    }
    r.retain(|_, w| !w.is_empty());
    let mut out = o.clone();
    out.reactions = r;
    if m.text != o.text || m.deleted != o.deleted || m.links != o.links {
        if o.by != c.user && !(m.deleted && c.may(Perm::ManageSession)) {
            return Err("Nur eigene Nachrichten lassen sich ändern.".into());
        }
        if m.deleted {
            (out.deleted, out.text, out.links) = (true, String::new(), vec![]);
        } else {
            (out.text, out.links, out.mentions, out.edited) = (m.text, m.links, m.mentions, Some(c.now));
        }
    }
    val(&out)
}

fn channel(c: &Ctx, id: &str, old: Option<&Value>, new: Option<&Value>) -> R {
    c.need(Perm::Chat)?;
    let mut n: Channel = parse(new.ok_or("Gespräche bleiben erhalten.")?)?;
    same(&n.id, id)?;
    n.pinned.truncate(100);
    let exists = |u: &String| one::<Person>(c.s, "user", u).is_some();
    if !n.members.iter().all(exists) {
        return Err("Unbekannter Teilnehmer.".into());
    }
    match old.map(parse::<Channel>).transpose()? {
        Some(o) => {
            if !o.sees(c.user) {
                return Err("Dieses Gespräch ist nicht für dich.".into());
            }
            (n.kind, n.about) = (o.kind, o.about.clone());
            if n.members != o.members && !matches!(o.kind, ChanKind::Group | ChanKind::Team) {
                return Err("Die Teilnehmer dieses Gesprächs stehen fest.".into());
            }
            if (n.voice != o.voice || n.name != o.name) && !matches!(o.kind, ChanKind::Group) {
                c.need(Perm::ManageSession)?;
            }
        }
        None => {
            match n.kind {
                ChanKind::Global => return Err("Das gemeinsame Gespräch gibt es schon.".into()),
                ChanKind::Direct if n.members.len() != 2 || id != direct_id(&n.members[0], &n.members[1]) => return Err("Ein Direktgespräch hat genau zwei Teilnehmer.".into()),
                ChanKind::Component | ChanKind::Task | ChanKind::Note | ChanKind::Review if n.about.is_none() => return Err("Wozu gehört das Gespräch?".into()),
                _ => {}
            }
            if !n.members.is_empty() && !n.members.iter().any(|m| m == c.user) {
                return Err("Du musst selbst zum Gespräch gehören.".into());
            }
        }
    }
    if n.name.chars().count() > 80 {
        return Err("Der Name ist zu lang.".into());
    }
    val(&n)
}

fn task(c: &Ctx, id: &str, old: Option<&Value>, new: Option<&Value>) -> Result<Option<Value>, String> {
    let o = old.map(parse::<Task>).transpose()?;
    let lead = c.may(Perm::AssignTasks);
    let Some(v) = new else {
        return if lead || o.is_some_and(|o| o.by == c.user) { Ok(None) } else { Err(no(Perm::AssignTasks)) };
    };
    let mut t: Task = parse(v)?;
    same(&t.id, id)?;
    if t.title.trim().is_empty() || t.title.len() > 400 || t.text.len() > TEXT {
        return Err("Die Aufgabe braucht einen kurzen Titel.".into());
    }
    if t.needs.contains(&t.id) || t.parent.as_deref() == Some(id) {
        return Err("Eine Aufgabe kann nicht von sich selbst abhängen.".into());
    }
    let mut list = all::<Task>(c.s, "task");
    list.retain(|x| x.id != t.id);
    list.push(t.clone());
    if circular(&list, id) {
        return Err("Die Aufgaben würden im Kreis aufeinander warten.".into());
    }
    let mut p = t.parent.clone();
    for _ in 0..64 {
        let Some(x) = p else { break };
        if x == t.id {
            return Err("Eine Aufgabe kann nicht unter sich selbst stehen.".into());
        }
        p = list.iter().find(|q| q.id == x).and_then(|q| q.parent.clone());
    }
    let before = o.as_ref().map(|o| o.assignees.clone()).unwrap_or_default();
    if t.assignees != before && !lead && !(t.assignees.iter().all(|a| a == c.user || before.contains(a)) && before.iter().all(|a| a == c.user || t.assignees.contains(a))) {
        return Err(no(Perm::AssignTasks));
    }
    match &o {
        None => {
            c.need(Perm::CreateTasks)?;
            (t.by, t.time, t.rev) = (c.user.into(), c.now, c.rev);
            t.no = c.next_no::<Task>("task", |x| x.no);
            t.done_rev = None;
            if matches!(t.status, Work::Approved | Work::Completed) {
                t.status = Work::Assigned;
            }
        }
        Some(o) => {
            let mine = o.assignees.iter().any(|a| a == c.user) || o.by == c.user;
            if !lead && !mine && t.assignees == before {
                return Err("Nur wer sie bearbeitet oder verteilt, ändert eine Aufgabe.".into());
            }
            (t.by, t.time, t.no, t.rev, t.done_rev) = (o.by.clone(), o.time, o.no, o.rev, o.done_rev);
            if t.status != o.status {
                match t.status {
                    Work::Approved => c.need(Perm::Approve)?,
                    Work::ChangesRequested => c.need(Perm::Reject)?,
                    // work that is being checked is finished by whoever checks it
                    Work::Completed if o.status == Work::AwaitingReview && !lead => c.need(Perm::Approve)?,
                    Work::Completed | Work::AwaitingReview => {
                        if let Some(w) = t.waits_for(&list).first() {
                            return Err(format!("Zuerst muss „{}“ fertig werden.", w.title));
                        }
                        if t.criteria.iter().any(|k| !k.done) {
                            return Err("Es sind noch nicht alle Abnahmekriterien erfüllt.".into());
                        }
                    }
                    _ => {}
                }
                t.done_rev = t.finished().then_some(c.rev);
            }
        }
    }
    if t.status == Work::Unassigned && !t.assignees.is_empty() {
        t.status = Work::Assigned;
    } else if t.status == Work::Assigned && t.assignees.is_empty() {
        t.status = Work::Unassigned;
    }
    val(&t).map(Some)
}

fn own(c: &Ctx, key: &str, old: Option<&Value>, new: Option<&Value>) -> Result<Option<Value>, String> {
    let o = old.map(parse::<Ownership>).transpose()?;
    let lead = c.may(Perm::AssignTasks);
    let Some(v) = new else {
        c.need(Perm::AssignTasks)?;
        return Ok(None);
    };
    let mut n: Ownership = parse(v)?;
    if roles::own_key(&n.scope) != key {
        return Err("Die Kennung passt nicht zum Bereich.".into());
    }
    if !n.owners.iter().chain(n.guests.iter().map(|g| &g.0)).all(|u| one::<Person>(c.s, "user", u).is_some()) {
        return Err("Unbekannter Teilnehmer.".into());
    }
    n.guests.retain(|g| g.1 > c.now);
    let b = o.unwrap_or_else(|| Ownership::new(&n.scope));
    let owner = b.owners.iter().any(|u| u == c.user);
    if !lead {
        // others only ask for access, and only for themselves
        let mut asked = b.clone();
        asked.guests.retain(|g| g.1 > c.now);
        asked.requests = n.requests.clone();
        let foreign = |l: &[(Uid, u64, String)]| l.iter().filter(|r| r.0 != c.user).cloned().collect::<Vec<_>>();
        if n == asked && foreign(&n.requests) == foreign(&b.requests) {
            n.requests.iter_mut().filter(|r| r.0 == c.user).for_each(|r| r.2.truncate(500));
            return val(&n).map(Some);
        }
        if !owner {
            return Err(no(Perm::AssignTasks));
        }
        if n.due != b.due || n.priority != b.priority {
            return Err("Termin und Vorrang legt die Projektleitung fest.".into());
        }
    }
    if n.status != b.status {
        match n.status {
            Work::Approved => c.need(Perm::Approve)?,
            Work::ChangesRequested => c.need(Perm::Reject)?,
            _ => {}
        }
    }
    n.owners.sort();
    n.owners.dedup();
    // whoever got access is no longer asking for it
    let has: Vec<Uid> = n.owners.iter().cloned().chain(n.guests.iter().map(|g| g.0.clone())).collect();
    n.requests.retain(|r| !has.contains(&r.0));
    if n.owners.is_empty() {
        n.status = Work::Unassigned;
    } else if n.status == Work::Unassigned {
        n.status = Work::Assigned;
    }
    val(&n).map(Some)
}

fn note(c: &Ctx, id: &str, old: Option<&Value>, new: Option<&Value>) -> Result<Option<Value>, String> {
    c.need(Perm::Annotate)?;
    let o = old.map(parse::<Note>).transpose()?;
    let Some(v) = new else {
        return if o.is_some_and(|o| o.by == c.user) || c.may(Perm::ManageSession) { Ok(None) } else { Err("Nur eigene Anmerkungen lassen sich löschen.".into()) };
    };
    let mut n: Note = parse(v)?;
    same(&n.id, id)?;
    if n.text.len() > TEXT || n.lines.iter().map(Vec::len).sum::<usize>() > 20_000 || n.lines.iter().flatten().flatten().any(|x| !x.is_finite()) {
        return Err("Die Anmerkung ist zu groß.".into());
    }
    match o {
        None => {
            (n.by, n.time, n.resolved, n.history) = (c.user.into(), c.now, None, vec![]);
            n.at.rev = c.rev;
        }
        Some(o) => {
            let resolved = match (o.resolved.clone(), n.resolved.is_some()) {
                (Some(r), true) => Some(r),
                (None, true) => Some((c.user.to_string(), c.now)),
                _ => None,
            };
            if o.by != c.user && (n.text != o.text || n.lines != o.lines || n.at != o.at || n.kind != o.kind) {
                return Err("Nur eigene Anmerkungen lassen sich ändern.".into());
            }
            let mut h = o.history.clone();
            if n.text != o.text {
                h.push((c.user.into(), c.now, o.text.clone()));
            }
            (n.by, n.time, n.resolved, n.history) = (o.by, o.time, resolved, h);
        }
    }
    val(&n).map(Some)
}

/// Checksum of everything in a scope: an approval holds only while it stays the same.
pub fn scope_sum(s: &Store, scope: &str) -> Sum {
    let mut sum = Sum::default();
    for (k, e) in s.iter() {
        if !is_meta(k) && roles::covers(s, scope, k) {
            for (a, b) in sum.iter_mut().zip(e.sum) {
                *a = a.wrapping_add(b);
            }
        }
    }
    sum
}

/// Whether the reviewed revision is still what the project contains.
pub fn review_current(s: &Store, r: &Review) -> bool {
    scope_sum(s, &r.scope) == r.sum
}

fn review(c: &Ctx, id: &str, old: Option<&Value>, new: Option<&Value>) -> R {
    let mut n: Review = parse(new.ok_or("Prüfungen bleiben erhalten.")?)?;
    same(&n.id, id)?;
    let Some(o) = old.map(parse::<Review>).transpose()? else {
        let mine = roles::assigned(c.s, c.user, n.scope.trim()) || c.may(Perm::AssignTasks) || roles::owners(c.s, &n.scope).iter().any(|u| u == c.user);
        if !mine {
            return Err("Zur Prüfung gibt, wer den Bereich bearbeitet oder verteilt.".into());
        }
        if n.reviewers.is_empty() || n.reviewers.iter().any(|r| r == c.user) {
            return Err("Eine Prüfung braucht andere Prüfer als den, der sie einreicht.".into());
        }
        if let Some(u) = n.reviewers.iter().find(|r| !allowed(c.s, r, Perm::Approve, Some(&n.scope))) {
            let name = one::<Person>(c.s, "user", u).map(|p| p.name).unwrap_or_default();
            return Err(format!("{name} darf nicht freigeben."));
        }
        if n.release && !c.may(Perm::Approve) && !mine {
            return Err(no(Perm::Approve));
        }
        n.needed = n.needed.clamp(1, n.reviewers.len().min(20) as u8);
        n.no = c.next_no::<Review>("review", |x| x.no);
        (n.by, n.time, n.rev, n.sum, n.votes, n.state) = (c.user.into(), c.now, c.rev, scope_sum(c.s, &n.scope), vec![], ReviewState::Open);
        if n.from_rev == 0 {
            // compared with the last approved revision of the same scope
            n.from_rev = all::<Review>(c.s, "review").iter().filter(|r| r.scope == n.scope && r.state == ReviewState::Approved).map(|r| r.rev).max().unwrap_or(0);
        }
        return val(&n);
    };
    let mut out = o.clone();
    if o.state != ReviewState::Open {
        return Err("Diese Prüfung ist abgeschlossen.".into());
    }
    if n.state == ReviewState::Withdrawn && (o.by == c.user || c.may(Perm::AssignTasks)) {
        out.state = ReviewState::Withdrawn;
        return val(&out);
    }
    if n.checklist != o.checklist && o.reviewers.iter().any(|r| r == c.user) {
        out.checklist = n.checklist.clone();
    }
    let vote = n.votes.iter().rev().find(|v| v.by == c.user && !o.votes.contains(v)).cloned();
    if let Some(mut v) = vote {
        if !o.reviewers.iter().any(|r| r == c.user) {
            return Err("Du bist nicht als Prüfer eingetragen.".into());
        }
        let p = if v.verdict == ReviewState::Approved { Perm::Approve } else { Perm::Reject };
        if !allowed(c.s, c.user, p, Some(&o.scope)) {
            return Err(no(p));
        }
        if !matches!(v.verdict, ReviewState::Approved | ReviewState::Rejected | ReviewState::Changes) {
            return Err("Ungültiges Urteil.".into());
        }
        if v.verdict != ReviewState::Approved && v.text.trim().is_empty() {
            return Err("Eine Ablehnung braucht eine Begründung.".into());
        }
        if !review_current(c.s, &o) {
            return Err("Der Bereich wurde seit dem Einreichen geändert: bitte neu einreichen.".into());
        }
        if v.verdict == ReviewState::Approved && out.checklist.iter().any(|k| !k.done) {
            return Err("Die Prüfliste ist noch nicht abgehakt.".into());
        }
        (v.time, v.by) = (c.now, c.user.into());
        out.votes.retain(|x| x.by != v.by);
        out.votes.push(v.clone());
        out.state = match v.verdict {
            ReviewState::Approved if out.votes.iter().filter(|x| x.verdict == ReviewState::Approved).count() >= o.needed as usize => ReviewState::Approved,
            ReviewState::Approved => ReviewState::Open,
            x => x,
        };
    } else if out == o {
        return Err("An einer eingereichten Prüfung lässt sich das nicht ändern.".into());
    }
    val(&out)
}

fn person(c: &Ctx, id: &str, old: Option<&Value>, new: Option<&Value>) -> R {
    let o: Person = parse(old.ok_or("Teilnehmer meldet der Host an.")?)?;
    let mut n: Person = parse(new.ok_or("Teilnehmer bleiben für den Verlauf erhalten.")?)?;
    same(&n.id, id)?;
    (n.joined, n.seen) = (o.joined, o.seen);
    n.name = n.name.trim().chars().take(60).collect();
    if n.name.is_empty() || n.name.chars().any(char::is_control) {
        return Err("Der Name fehlt.".into());
    }
    let me: Person = one(c.s, "user", c.user).ok_or("Unbekannt.")?;
    let rank = |r: &str| one::<Role>(c.s, "role", r).map_or(0, |r| r.rank);
    if (n.name != o.name || n.color != o.color) && id != c.user {
        c.need(Perm::ManageSession)?;
    }
    if all::<Person>(c.s, "user").iter().any(|p| p.id != n.id && p.state != PersonState::Removed && p.name.eq_ignore_ascii_case(&n.name)) {
        return Err(format!("„{}“ gibt es schon.", n.name));
    }
    if n.role != o.role {
        c.need(Perm::ManagePermissions)?;
        if o.role == roles::HOST || n.role == roles::HOST {
            return Err("Den Host wechselt man mit „Host übergeben“.".into());
        }
        if one::<Role>(c.s, "role", &n.role).is_none() {
            return Err("Diese Rolle gibt es nicht.".into());
        }
        if me.role != roles::HOST && (rank(&o.role) >= rank(&me.role) || rank(&n.role) >= rank(&me.role)) {
            return Err("Diese Rolle kann nur jemand mit höherem Rang vergeben.".into());
        }
    }
    if n.team != o.team && id != c.user {
        c.need(Perm::AssignTasks)?;
    }
    if n.state != o.state {
        c.need(if o.state == PersonState::Waiting { Perm::Invite } else { Perm::ManageSession })?;
        if o.role == roles::HOST || (me.role != roles::HOST && rank(&o.role) >= rank(&me.role)) {
            return Err("Diesen Teilnehmer kann nur jemand mit höherem Rang entfernen.".into());
        }
        if n.state == PersonState::Waiting {
            n.state = PersonState::Removed;
        }
    }
    val(&n)
}

fn role(c: &Ctx, id: &str, old: Option<&Value>, new: Option<&Value>) -> Result<Option<Value>, String> {
    c.need(Perm::ManagePermissions)?;
    let me = roles::role_of(c.s, c.user).ok_or("Keine Rolle.")?;
    let o = old.map(parse::<Role>).transpose()?;
    if o.as_ref().is_some_and(|o| o.id == roles::HOST || (o.rank >= me.rank && me.id != roles::HOST)) {
        return Err("Diese Rolle lässt sich nicht ändern.".into());
    }
    let Some(v) = new else {
        if o.is_some_and(|o| o.builtin) {
            return Err("Mitgelieferte Rollen bleiben erhalten.".into());
        }
        if all::<Person>(c.s, "user").iter().any(|p| p.role == id) {
            return Err("Die Rolle wird noch verwendet.".into());
        }
        return Ok(None);
    };
    let mut n: Role = parse(v)?;
    same(&n.id, id)?;
    n.builtin = o.is_some_and(|o| o.builtin);
    if n.name.trim().is_empty() || n.rank >= 100 || (n.rank >= me.rank && me.id != roles::HOST) {
        return Err("Die Rolle braucht einen Namen und einen niedrigeren Rang als deine.".into());
    }
    if let Some(p) = n.perms.iter().find(|p| !me.perms.contains(p)) {
        return Err(no(*p));
    }
    n.perms.sort();
    n.perms.dedup();
    val(&n).map(Some)
}

// ---------------------------------------------------------------- who sees what

/// What `user` gets of an entry: the value itself, a stand-in for geometry he may not see, or
/// nothing at all.
pub enum Seen {
    Yes,
    Hidden(Value),
    No,
}

pub fn sees(s: &Store, user: &str, key: &str, v: &Value) -> Seen {
    if !is_meta(key) {
        if allowed(s, user, Perm::View, Some(key)) {
            return Seen::Yes;
        }
        return Seen::Hidden(if let Some(u) = key.strip_prefix("D/") {
            // assemblies name their parts, so a hidden part still needs a name of its own
            let mut h = json!({ "kind": v["kind"], "name": format!("GESPERRT_{}", u.chars().take(6).collect::<String>().to_uppercase()), "locked": true });
            if v["root"] == true {
                h["root"] = json!(true);
            }
            h
        } else {
            json!({ "$hidden": true })
        });
    }
    let kind = key.split('/').nth(1).unwrap_or_default();
    let chan = |id: &str| one::<Channel>(s, "chan", id).is_some_and(|c| c.sees(user));
    let ok = match kind {
        "msg" => v["chan"].as_str().is_some_and(chan),
        "chan" => read::<Channel>(v).is_some_and(|c| c.sees(user)),
        _ => true,
    };
    if ok {
        Seen::Yes
    } else {
        Seen::No
    }
}
