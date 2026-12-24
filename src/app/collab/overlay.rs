//! What the others do, drawn over the model: pointers, selections, viewpoints, annotations; and
//! the comparison of two states.

use super::super::render::ModelBuffers;
use super::*;
use crate::collab::client::Client;
use crate::collab::compare::{self, Diff, Face, Shown};
use crate::collab::journal::{blobs_in, Blobs};
use eframe::egui::{self, pos2, vec2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind};
use std::sync::mpsc::channel;

type ToScreen<'a> = &'a dyn Fn(V3) -> Option<Pos2>;

pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Text on a coloured ground that can be read.
pub fn on(c: Color32) -> Color32 {
    if c.r() as u32 * 299 + c.g() as u32 * 587 + c.b() as u32 * 114 > 150_000 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

fn tag(p: &egui::Painter, at: Pos2, text: &str, c: Color32) -> Rect {
    let g = p.layout_no_wrap(text.into(), FontId::proportional(11.5), on(c));
    let r = Rect::from_min_size(at, g.size() + vec2(8.0, 4.0));
    p.rect_filled(r, 3.0, c);
    p.galley(r.min + vec2(4.0, 2.0), g, on(c));
    r
}

/// An annotation being drawn.
#[derive(Clone, Debug)]
pub struct NoteDraft {
    pub kind: NoteKind,
    pub text: String,
    pub color: [u8; 3],
    pub at: Option<Link>,
    pub lines: Vec<Vec<[f64; 3]>>,
    pub drawing: bool,
    /// existing annotation being changed
    pub old: Option<Note>,
}

impl NoteDraft {
    pub fn new(kind: NoteKind, color: [u8; 3]) -> NoteDraft {
        NoteDraft { kind, text: String::new(), color, at: None, lines: vec![], drawing: false, old: None }
    }
    /// How many points on the model it takes.
    pub fn points(&self) -> usize {
        match self.kind {
            NoteKind::Arrow | NoteKind::Measure | NoteKind::Dimension | NoteKind::Region => 2,
            _ => 1,
        }
    }
    pub fn set(&self) -> usize {
        self.lines.first().map_or(0, Vec::len)
    }
}

// ------------------------------------------------------------------ comparison

/// Two states next to or over each other.
pub struct Compare {
    pub doc: Uid,
    pub title: [String; 2],
    pub sides: Option<Arc<[Shown; 2]>>,
    pub diffs: Vec<Diff>,
    pub error: Option<String>,
    pub beside: bool,
    /// removed, added, changed faces are shown
    pub show: [bool; 3],
    job: Option<Receiver<Result<([Shown; 2], Vec<Diff>), String>>>,
    want: Option<([Store; 2], String)>,
    buffers: Option<(u64, Arc<ModelBuffers>, Vec<f32>)>,
    n: u64,
}

const REMOVED: [f32; 3] = [0.92, 0.25, 0.22];
const ADDED: [f32; 3] = [0.20, 0.72, 0.32];
const CHANGED: [f32; 3] = [0.98, 0.66, 0.14];
const SAME: [f32; 3] = [0.74, 0.76, 0.79];

impl Compare {
    /// `scope` limits the list of differences; `doc` is the document shown.
    pub fn new(doc: &str, scope: &str, title: [String; 2], a: Store, b: Store) -> Compare {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Compare { doc: doc.into(), title, sides: None, diffs: vec![], error: None, beside: false, show: [true; 3], job: None, want: Some(([a, b], scope.into())), buffers: None, n: N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) << 8 }
    }

    pub fn busy(&self) -> bool {
        self.sides.is_none() && self.error.is_none()
    }

    /// Starts when all large objects are here; takes the result when it is ready.
    pub fn poll(&mut self, blobs: &Arc<Blobs>, client: Option<&Client>) -> bool {
        if let Some((s, _)) = &self.want {
            let miss: HashSet<String> = s.iter().flat_map(|s| s.iter().flat_map(|(_, e)| blobs_in(&e.val)).collect::<Vec<_>>()).filter(|h| !blobs.has(h)).collect();
            if !miss.is_empty() {
                match client {
                    Some(c) => miss.iter().for_each(|h| c.fetch(h)),
                    None => {
                        self.want = None;
                        self.error = Some("Für den Vergleich fehlen Daten, die nur der Host hat.".into());
                    }
                }
                return false;
            }
            let Some((s, scope)) = self.want.take() else { return false };
            let (tx, rx) = channel();
            let (blobs, doc) = (blobs.clone(), self.doc.clone());
            self.job = Some(rx);
            let r = std::thread::Builder::new().name("collab-compare".into()).stack_size(64 << 20).spawn(move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compare::visual(&s[0], &s[1], &doc, &blobs).map(|v| (v, compare::diff(&s[0], &s[1], &scope)))));
                let _ = tx.send(r.unwrap_or_else(|_| Err("Einer der Stände lässt sich nicht berechnen.".into())));
            });
            if let Err(e) = r {
                self.error = Some(e.to_string());
            }
            return false;
        }
        let Some(r) = self.job.as_ref().and_then(|j| j.try_recv().ok()) else { return false };
        self.job = None;
        match r {
            Ok((s, d)) => (self.sides, self.diffs) = (Some(Arc::new(s)), d),
            Err(e) => self.error = Some(e),
        }
        true
    }

    /// Volume before and after, and number of faces that are gone, new, changed.
    pub fn numbers(&self) -> Option<([f64; 2], [usize; 3])> {
        let s = self.sides.as_ref()?;
        let n = |i: usize, f: Face| s[i].faces.iter().filter(|x| **x == f).count();
        Some(([s[0].volume, s[1].volume], [n(0, Face::Only), n(1, Face::Only), n(1, Face::Changed).max(n(0, Face::Changed))]))
    }

    /// Triangles for the graphics window, and faces drawn see-through over them.
    pub fn frame(&mut self) -> Option<(Arc<ModelBuffers>, Vec<f32>)> {
        let s = self.sides.clone()?;
        let key = self.n + self.beside as u64 + self.show.iter().enumerate().map(|(i, b)| (*b as u64) << (i + 1)).sum::<u64>();
        if let Some((k, b, g)) = &self.buffers {
            if *k == key {
                return Some((b.clone(), g.clone()));
            }
        }
        let (mut solid, mut edges, mut glass) = (vec![], vec![], vec![]);
        let shift = if self.beside { V3::X * (s[0].topo.bbox.max.x - s[1].topo.bbox.min.x).max(0.0) + V3::X * s[1].topo.bbox.diagonal().max(1.0) * 0.15 } else { V3::ZERO };
        for (i, x) in s.iter().enumerate() {
            let t = &x.topo;
            let off = if i == 1 { shift } else { V3::ZERO };
            let whole = i == 1 || self.beside;
            for pi in 0..t.polys.len() {
                let f = x.faces.get(t.poly_face[pi]).copied().unwrap_or(Face::Same);
                let c = match (f, i) {
                    (Face::Same, _) => SAME,
                    (Face::Changed, _) if self.show[2] => CHANGED,
                    (Face::Only, 0) if self.show[0] => REMOVED,
                    (Face::Only, 1) if self.show[1] => ADDED,
                    _ => SAME,
                };
                let p = &t.polys[pi];
                for k in 1..p.len() - 1 {
                    for j in [0, k, k + 1] {
                        let (v, n) = (t.positions[p[j]] + off, t.vnormals[pi][j]);
                        if whole {
                            solid.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32, n.x as f32, n.y as f32, n.z as f32, c[0], c[1], c[2]]);
                        } else if f != Face::Same && c != SAME {
                            // what the older state had there, as if of red glass
                            glass.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32, REMOVED[0], REMOVED[1], REMOVED[2], 0.35]);
                        }
                    }
                }
            }
            if whole {
                for (a, b) in &t.draw_edges {
                    for v in [t.positions[*a] + off, t.positions[*b] + off] {
                        edges.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32]);
                    }
                }
            }
        }
        let b = Arc::new(ModelBuffers { generation: (3u64 << 60) + key, solid, edges, ..Default::default() });
        self.buffers = Some((key, b.clone(), glass.clone()));
        Some((b, glass))
    }
}

// ------------------------------------------------------------------ in the graphics window

impl App {
    /// The comparison instead of the model.
    pub fn collab_frame(&mut self, glass: &mut Vec<f32>) -> Option<(Arc<ModelBuffers>, f32)> {
        let c = self.collab.compare.as_mut()?;
        let (b, g) = c.frame()?;
        glass.extend(g);
        Some((b, 1.0))
    }

    /// Transform from a document's coordinates to what is shown now. None: not on the screen.
    fn collab_place(&self, doc: &str, comp: Option<u64>) -> Option<Vec<crate::model::assembly::Placement>> {
        use crate::model::assembly::Placement;
        match self.asm.as_ref() {
            Some(a) if a.editing.is_none() => {
                if a.data.uid == doc {
                    return Some(vec![Placement::default()]);
                }
                let part = &a.data.parts.iter().find(|p| p.data.uid == doc)?.data.name;
                let at = |id: u64| a.res.shown.get(&id).or_else(|| a.res.placements.get(&id)).copied();
                if let Some(p) = comp.filter(|c| a.data.component(*c).is_some_and(|c| c.part == *part)).and_then(at) {
                    return Some(vec![p]);
                }
                Some(a.data.components.iter().filter(|c| c.part == *part && !c.hidden && !c.suppressed).take(1).filter_map(|c| at(c.id)).collect())
            }
            Some(a) => {
                if self.data.uid == doc {
                    return Some(vec![Placement::default()]);
                }
                // a pointer on the assembly, seen from inside one of its parts
                let id = a.editing.as_ref()?.comp;
                (a.data.uid == doc).then(|| a.res.placements.get(&id).map(|p| vec![p.inverse()]).unwrap_or_default())
            }
            None => (self.data.uid == doc).then(|| vec![Placement::default()]),
        }
    }

    /// The point of the model under the pointer.
    pub(super) fn collab_hit(&self, px: (f32, f32)) -> Option<(V3, V3, usize)> {
        let (o, d) = self.camera.ray(px, self.viewport_size);
        let t = &self.displayed().topo;
        let clip = self.section_plane();
        let mut best = (f64::INFINITY, V3::Z, 0usize);
        t.ray_accel().visit(o, d, 0.0, || f64::INFINITY, |pi| {
            let p = &t.polys[pi];
            for k in 1..p.len() - 1 {
                let (a, b, c) = (t.positions[p[0]], t.positions[p[k]], t.positions[p[k + 1]]);
                let (e1, e2) = (b - a, c - a);
                let q = d.cross(e2);
                let det = e1.dot(q);
                if det.abs() < 1e-14 {
                    continue;
                }
                let s = o - a;
                let u = s.dot(q) / det;
                let r = s.cross(e1);
                let v = d.dot(r) / det;
                let h = e2.dot(r) / det;
                if u < -1e-9 || v < -1e-9 || u + v > 1.0 + 1e-9 || h < 0.0 || h >= best.0 {
                    continue;
                }
                if clip.is_some_and(|(n, w)| (o + d * h).dot(n) - w > 0.0) {
                    continue;
                }
                best = (h, e1.cross(e2).normalize_or_zero(), t.poly_face[pi]);
            }
        });
        best.0.is_finite().then(|| (o + d * best.0, best.1, best.2))
    }

    /// Follows the pointer and takes the points of an annotation. True when a click was used.
    pub fn collab_input(&mut self, resp: &egui::Response, rect: Rect) -> bool {
        let Some(l) = self.collab.live.as_ref().filter(|l| l.opened && l.attached) else { return false };
        let local = |p: Pos2| (p.x - rect.min.x, p.y - rect.min.y);
        let at = resp.hover_pos();
        let moved = resp.ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down() || !i.events.is_empty());
        let share = l.may(roles::Perm::ShareView, None);
        // the ray is cast only while the pointer moves: a large model is not searched every frame
        let hit = if moved || self.collab.note.is_some() { at.and_then(|p| self.collab_hit(local(p))) } else { None };
        let me = self.collab_view().doc;
        if let Some(l) = &mut self.collab.live {
            if moved && at.is_some() {
                l.active_at = Instant::now();
                l.cursor = hit.filter(|_| share).map(|h| h.0);
            } else if at.is_none() {
                l.cursor = None;
            }
        }
        let Some(mut n) = self.collab.note.take() else { return false };
        let mut used = false;
        let draws = matches!(n.kind, NoteKind::Freehand);
        if draws {
            if resp.drag_started_by(egui::PointerButton::Primary) {
                n.lines.push(vec![]);
                n.drawing = true;
            }
            if n.drawing {
                used = true;
                if let (Some(h), Some(line)) = (hit, n.lines.last_mut()) {
                    let far = line.last().is_none_or(|p| (V3::from_array(*p) - h.0).length() > self.camera.pixel_size(rect.height()) * 3.0);
                    if far && line.len() < 2000 {
                        line.push(h.0.to_array());
                    }
                }
                if resp.drag_stopped() {
                    n.drawing = false;
                    n.lines.retain(|l| l.len() > 1);
                }
            }
        } else if resp.clicked() {
            used = true;
            if let Some(h) = hit {
                if n.set() >= n.points() {
                    n.lines.clear();
                }
                if n.lines.is_empty() {
                    n.lines.push(vec![]);
                }
                n.lines[0].push(h.0.to_array());
                if n.set() == 1 {
                    n.at = self.collab_link_at(&me, h.0, h.1, h.2);
                }
            }
        }
        if n.at.is_none() {
            if let (Some(p), Some(h)) = (n.lines.first().and_then(|l| l.first()).copied(), hit) {
                n.at = self.collab_link_at(&me, V3::from_array(p), h.1, h.2);
            }
        }
        self.collab.note = Some(n);
        used
    }

    fn collab_link_at(&self, _doc: &str, p: V3, n: V3, face: usize) -> Option<Link> {
        let key = self.collab_key_of(Pick::Face(face)).unwrap_or_else(|| format!("D/{}", self.collab_view().doc));
        self.collab_link(Target::Face { owner: key.rsplit('/').next().and_then(|i| i.parse().ok()), key, p: p.to_array(), n: n.to_array() })
    }

    /// A reference with everything needed to notice later that it is out of date.
    pub fn collab_link(&self, to: Target) -> Option<Link> {
        let l = self.collab.live.as_ref()?;
        let mut k = Link { label: String::new(), ver: 0, rev: l.rep.rev, view: Some(self.collab_view()), to };
        k.label = match &k.to {
            Target::Face { key, .. } => format!("Fläche an {}", crate::collab::project::label(&l.rep.view, key)),
            Target::Edge { key, .. } => format!("Kante an {}", crate::collab::project::label(&l.rep.view, key)),
            Target::Point { key, .. } => format!("Punkt an {}", crate::collab::project::label(&l.rep.view, key)),
            Target::Entity(key) => crate::collab::project::label(&l.rep.view, key),
            Target::Measure { text, .. } => text.clone(),
            Target::Task(t) => roles::one::<Task>(&l.rep.view, "task", t).map_or("Aufgabe".into(), |t| format!("#{} {}", t.no, t.title)),
            Target::Annotation(n) => roles::one::<Note>(&l.rep.view, "note", n).map_or("Anmerkung".into(), |n| n.text.chars().take(40).collect()),
            Target::Revision(r) => format!("Revision {r}"),
            Target::View(_) => "Ansicht".into(),
            Target::File { name, .. } => name.clone(),
        };
        // the version it is made from: what `freshness` compares with
        k.ver = version(&l.rep.view, &k.to).unwrap_or(0);
        Some(k)
    }

    /// References to what is selected now.
    pub fn collab_selected(&self) -> Vec<Link> {
        let t = &self.displayed().topo;
        let picks: Vec<Pick> = if self.selection.is_empty() { self.tree_selection.iter().map(|i| Pick::Feature(*i)).collect() } else { self.selection.clone() };
        picks
            .into_iter()
            .take(8)
            .filter_map(|p| {
                let key = self.collab_key_of(p)?;
                let to = match p {
                    Pick::Face(f) => {
                        let x = t.faces.get(f)?;
                        Target::Face { owner: key.rsplit('/').next().and_then(|i| i.parse().ok()), key, p: t.surface_ref(f).point.to_array(), n: x.normal.to_array() }
                    }
                    Pick::Edge(e) => Target::Edge { key, p: t.chains.get(e)?.mid().to_array() },
                    _ => Target::Entity(key),
                };
                self.collab_link(to)
            })
            .collect()
    }

    /// Goes where a reference points: not when what it pointed at is gone.
    pub fn collab_goto(&mut self, k: &Link) {
        let Some(fresh) = self.collab.live.as_ref().map(|l| freshness(&l.rep.view, k)) else { return };
        match fresh {
            Fresh::Gone => {
                self.say(format!("„{}“ gibt es nicht mehr.", k.label), MsgKind::Warning);
                return;
            }
            Fresh::Changed => self.say(format!("„{}“ wurde seit dieser Nachricht geändert.", k.label), MsgKind::Warning),
            Fresh::Current => {}
        }
        match &k.to {
            Target::Task(_) => return self.collab_act(Act::Page(Page::Tasks)),
            Target::Annotation(id) => {
                let n = self.collab.live.as_ref().and_then(|l| roles::one::<Note>(&l.rep.view, "note", id));
                self.collab.note_sel = Some(id.clone());
                if let Some(v) = n.and_then(|n| n.at.view) {
                    self.collab_look(&v);
                }
                return self.collab_act(Act::Page(Page::Notes));
            }
            Target::Revision(r) => {
                self.collab.rev_sel = Some(*r);
                return self.collab_act(Act::Page(Page::Versions));
            }
            Target::View(v) => return self.collab_look(&v.clone()),
            Target::File { hash, name, .. } => return self.collab_open_file(hash, name),
            _ => {}
        }
        let Some(key) = k.to.key().map(str::to_string) else { return };
        if let Some(v) = &k.view {
            self.collab_look(v);
        } else {
            self.collab_find(&key);
        }
        // the face or edge itself, if it is still where it was
        let t = &self.displayed().topo;
        let tol = t.bbox.diagonal().max(1.0) * 1e-4;
        let hit = match &k.to {
            Target::Face { p, n, .. } => {
                let (p, n) = (V3::from_array(*p), V3::from_array(*n));
                t.faces
                    .iter()
                    .position(|f| f.planar && f.normal.dot(n) > 0.999 && (p.dot(f.normal) - f.offset).abs() < tol && f.polys.iter().any(|q| on_poly(t, *q, p, tol)))
                    .or_else(|| t.faces.iter().position(|f| !f.planar && f.polys.iter().any(|q| on_poly(t, *q, p, tol * 10.0))))
                    .map(Pick::Face)
            }
            Target::Edge { p, .. } => t.chains.iter().position(|c| c.distance_to(V3::from_array(*p)) < tol).map(Pick::Edge),
            _ => None,
        };
        let geometry = matches!(k.to, Target::Face { .. } | Target::Edge { .. });
        match hit.or_else(|| key.rsplit('/').next().and_then(|i| i.parse().ok()).map(Pick::Feature)) {
            Some(p) => {
                if geometry && hit.is_none() {
                    self.say(format!("„{}“ hat sich so geändert, dass die Stelle nicht mehr da ist; markiert ist das Element.", k.label), MsgKind::Warning);
                }
                self.selection = vec![p];
                if k.view.is_none() {
                    self.zoom_to(&[p]);
                }
            }
            None => self.collab_find(&key),
        }
    }

    /// Everything the others do, on top of the picture.
    pub fn collab_paint(&mut self, p: &egui::Painter, rect: Rect, to: ToScreen) {
        if self.collab.compare.is_some() {
            return self.collab_paint_compare(p, rect);
        }
        let Some(l) = self.collab.live.as_ref().filter(|l| l.opened && l.attached) else { return };
        let prefs = &self.collab.prefs;
        let now = Instant::now();
        if prefs.notes {
            self.collab_paint_notes(l, p, to);
        }
        if let Some(n) = &self.collab.note {
            paint_lines(p, n.kind, &n.lines, rgb(n.color), &[crate::model::assembly::Placement::default()], to, 1.0);
        }
        let view = self.collab_view();
        for (num, (q, at)) in &l.presences {
            let Some(who) = l.peers.iter().find(|x| x.num == *num && x.user != l.me && x.online) else { continue };
            let Some(m) = l.person(&who.user) else { continue };
            let c = rgb(m.color);
            let fade = if q.idle { 0.45 } else { 1.0 };
            let c = c.gamma_multiply(fade);
            for (key, at, kind) in &q.sel {
                let doc = doc_of(key).unwrap_or(&q.doc);
                let comp = q.comp.filter(|_| doc != view.doc);
                let Some(pl) = self.collab_place(if q.comp.is_some() || doc == q.doc { &q.doc } else { doc }, comp) else { continue };
                if *kind == 0 {
                    // a whole element has no point: outlined where it is
                    let id = key.rsplit('/').next().and_then(|i| i.parse::<u64>().ok());
                    if q.doc == view.doc {
                        if let Some(id) = id {
                            self.collab_outline(p, id, c, to);
                        }
                    }
                    continue;
                }
                for x in &pl {
                    if let Some(s) = to(x.point(V3::from_array(*at))) {
                        p.circle_stroke(s, 7.0, Stroke::new(2.0_f32, c));
                        p.circle_filled(s, 2.5, c);
                    }
                }
            }
            if let Some(key) = q.editing.as_ref().filter(|_| q.doc == view.doc) {
                if let Some(id) = key.rsplit('/').next().and_then(|i| i.parse::<u64>().ok()) {
                    self.collab_outline(p, id, c, to);
                }
            }
            if prefs.cursors && now.duration_since(*at) < Duration::from_secs(20) {
                if let Some(cur) = q.cursor {
                    for x in self.collab_place(&q.doc, q.comp).unwrap_or_default() {
                        if let Some(s) = to(x.point(V3::from_array(cur))) {
                            let arrow = vec![s, s + vec2(0.0, 15.0), s + vec2(4.0, 11.5), s + vec2(10.5, 11.0)];
                            p.add(egui::Shape::convex_polygon(arrow, c, Stroke::new(1.0_f32, Color32::WHITE)));
                            let t = if q.tool.is_empty() { m.name.clone() } else { format!("{} · {}", m.name, q.tool) };
                            tag(p, s + vec2(11.0, 11.0), &t, c);
                        }
                    }
                }
            }
            if prefs.cameras && l.follow.as_deref() != Some(&who.user) {
                if let Some(v) = q.view.as_ref().filter(|v| v.doc == view.doc) {
                    // where he looks from: a small pyramid towards what he looks at
                    let r = glam::DQuat::from_xyzw(v.rot[0], v.rot[1], v.rot[2], v.rot[3]);
                    let t = V3::from_array(v.target);
                    let eye = t + r * V3::Z * v.scale * 1.6;
                    let k = v.scale * 0.12;
                    let far = (eye - (self.camera.target + self.camera.back() * self.camera.scale * 1.6)).length() > self.camera.scale * 0.08;
                    if far && r.is_finite() && eye.is_finite() {
                        let base = [(-1.0, -0.7), (1.0, -0.7), (1.0, 0.7), (-1.0, 0.7)].map(|(x, y)| to(eye + r * V3::new(x * k, y * k, -k * 1.6)));
                        if let (Some(e), [Some(a), Some(b), Some(d), Some(f)]) = (to(eye), base) {
                            let st = Stroke::new(1.4_f32, c);
                            for (x, y) in [(e, a), (e, b), (e, d), (e, f), (a, b), (b, d), (d, f), (f, a)] {
                                p.line_segment([x, y], st);
                            }
                            tag(p, e + vec2(6.0, -8.0), &m.initials(), c);
                        }
                    }
                }
            }
        }
        // whose view one is looking through
        if let Some(u) = &l.follow {
            let c = l.person(u).map_or(Color32::GRAY, |p| rgb(p.color));
            p.rect_stroke(rect.shrink(1.5), 0.0, Stroke::new(3.0_f32, c), StrokeKind::Inside);
            let t = format!("Du folgst {}  –  zum Beenden Ansicht drehen oder Esc", l.name_of(u));
            let w = p.layout_no_wrap(t.clone(), FontId::proportional(11.5), c).size().x + 8.0;
            tag(p, pos2(rect.center().x - w * 0.5, rect.bottom() - 28.0), &t, c);
        } else if l.presents {
            p.rect_stroke(rect.shrink(1.5), 0.0, Stroke::new(3.0_f32, Color32::from_rgb(214, 69, 65)), StrokeKind::Inside);
            tag(p, pos2(rect.center().x - 80.0, rect.bottom() - 28.0), "Du zeigst allen deine Ansicht", Color32::from_rgb(214, 69, 65));
        }
    }

    /// The edges of a feature or component in somebody's colour.
    fn collab_outline(&self, p: &egui::Painter, id: u64, c: Color32, to: ToScreen) {
        let t = &self.displayed().topo;
        let faces: HashSet<usize> = self.faces_of_feature(id).into_iter().collect();
        if faces.is_empty() || faces.len() > 4000 {
            return;
        }
        let mut n = 0;
        for e in t.chains.iter().filter(|e| faces.contains(&e.face_a) || faces.contains(&e.face_b)) {
            let pts: Vec<Pos2> = e.points.iter().filter_map(|q| to(*q)).collect();
            n += pts.len();
            if n > 6000 {
                break;
            }
            p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, c)));
        }
    }

    fn collab_paint_notes(&self, l: &Live, p: &egui::Painter, to: ToScreen) {
        for n in &l.lists.notes {
            let sel = self.collab.note_sel.as_ref() == Some(&n.id);
            if n.resolved.is_some() && !sel && !self.collab.show_resolved {
                continue;
            }
            let Some(v) = n.at.view.as_ref() else { continue };
            let Some(pl) = self.collab_place(&v.doc, None) else { continue };
            let c = rgb(n.color).gamma_multiply(if n.resolved.is_some() { 0.5 } else { 1.0 });
            paint_lines(p, n.kind, &n.lines, c, &pl, to, if sel { 2.0 } else { 1.0 });
            let first = n.lines.first().and_then(|l| l.first()).copied();
            let Some(at) = first else { continue };
            for x in &pl {
                let Some(s) = to(x.point(V3::from_array(at))) else { continue };
                if n.kind == NoteKind::Pin || n.kind == NoteKind::Text {
                    p.circle_filled(s, 4.0, c);
                    p.line_segment([s, s + vec2(12.0, -16.0)], Stroke::new(1.5_f32, c));
                }
                let line = n.text.lines().next().unwrap_or_default();
                let max = if sel { 120 } else { 32 };
                let mut t: String = line.chars().take(max).collect();
                if line.chars().count() > max {
                    t.push('…');
                }
                if t.is_empty() {
                    t = n.kind.label().into();
                }
                if freshness(&l.rep.view, &n.at) != Fresh::Current {
                    t.push_str("  (Modell geändert)");
                }
                tag(p, s + vec2(12.0, -34.0), &t, c);
            }
        }
    }

    fn collab_paint_compare(&self, p: &egui::Painter, rect: Rect) {
        let Some(c) = &self.collab.compare else { return };
        let mut y = rect.top() + 48.0;
        let mut line = |t: &str, k: Color32| {
            y = tag(p, pos2(rect.left() + 12.0, y), t, k).bottom() + 4.0;
        };
        line(&format!("Vergleich: {}  →  {}", c.title[0], c.title[1]), Color32::from_rgb(60, 70, 80));
        if let Some(e) = &c.error {
            line(e, Color32::from_rgb(200, 36, 28));
        } else if c.busy() {
            line("Beide Stände werden berechnet …", Color32::from_rgb(110, 116, 124));
        } else {
            let k = |c: [f32; 3]| Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
            for (i, (t, col)) in [("entfernt", REMOVED), ("neu", ADDED), ("geändert", CHANGED)].into_iter().enumerate() {
                if c.show[i] {
                    line(t, k(col));
                }
            }
        }
    }
}

fn on_poly(t: &crate::kernel::topology::Topology, q: usize, p: V3, tol: f64) -> bool {
    let v = &t.polys[q];
    (1..v.len() - 1).any(|k| {
        let (a, b, c) = (t.positions[v[0]], t.positions[v[k]], t.positions[v[k + 1]]);
        let n = (b - a).cross(c - a);
        let l = n.length();
        if l < 1e-14 {
            return false;
        }
        let n = n / l;
        let near = (p - a).dot(n).abs() < tol;
        near && [(a, b), (b, c), (c, a)].iter().all(|(x, y)| (*y - *x).cross(p - *x).dot(n) > -tol * (*y - *x).length().max(tol))
    })
}

fn paint_lines(p: &egui::Painter, kind: NoteKind, lines: &[Vec<[f64; 3]>], c: Color32, pl: &[crate::model::assembly::Placement], to: ToScreen, w: f32) {
    let st = Stroke::new(2.0_f32 * w, c);
    for x in pl {
        for l in lines {
            let pts: Vec<Pos2> = l.iter().filter_map(|q| to(x.point(V3::from_array(*q)))).collect();
            let [a, .., b] = pts[..] else { continue };
            match kind {
                NoteKind::Arrow => {
                    let d = (b - a).normalized();
                    let n = vec2(-d.y, d.x);
                    p.line_segment([a, b], st);
                    p.add(egui::Shape::convex_polygon(vec![a, a + d * 12.0 + n * 5.0, a + d * 12.0 - n * 5.0], c, Stroke::NONE));
                }
                NoteKind::Measure | NoteKind::Dimension => {
                    let d = (b - a).normalized();
                    let n = vec2(-d.y, d.x) * 6.0;
                    p.line_segment([a, b], st);
                    p.line_segment([a - n, a + n], st);
                    p.line_segment([b - n, b + n], st);
                    let (q, r) = (V3::from_array(l[0]), V3::from_array(l[l.len() - 1]));
                    tag(p, a + (b - a) * 0.5 + vec2(4.0, 4.0), &format!("{:.2} mm", (r - q).length()).replace('.', ","), c);
                }
                NoteKind::Region => {
                    let r = Rect::from_two_pos(a, b);
                    p.rect_filled(r, 2.0, c.gamma_multiply(0.15));
                    p.rect_stroke(r, 2.0, st, StrokeKind::Inside);
                }
                _ => {
                    p.add(egui::Shape::line(pts, st));
                }
            }
        }
    }
}

