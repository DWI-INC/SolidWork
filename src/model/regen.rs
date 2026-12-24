//! Regeneration: replays the feature list into a solid, datums and display curves.

use super::expr::Vars;
use super::features::*;
use crate::kernel::builders::{self, TagAllocator};
use crate::kernel::csg::{self, CPolygon, CVertex};
use crate::kernel::math::*;
use crate::kernel::topology::EdgeChain;
use crate::kernel::topology::Topology;
use crate::sketch::{sketch::Sketch, solver};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct PlaneInfo {
    pub id: u64,
    pub name: String,
    pub frame: Frame,
    /** display half-size around the origin; 0 = sized from the model */
    pub size: f64,
}
#[derive(Clone, Debug)]
pub struct AxisInfo {
    pub id: u64,
    pub name: String,
    pub point: V3,
    pub dir: V3,
    pub feature: u64,
}
#[derive(Clone, Debug)]
pub struct PointInfo {
    pub id: u64,
    pub name: String,
    pub p: V3,
}
#[derive(Clone, Debug)]
pub struct CsysInfo {
    pub id: u64,
    pub name: String,
    pub frame: Frame,
}
#[derive(Clone, Debug)]
pub struct CurveInfo {
    pub feature: u64,
    pub polylines: Vec<Vec<V3>>,
}

/// Cosmetic thread: display-only thread turns on a modelled cylinder (the solid keeps the
/// drill / shaft diameter).
#[derive(Clone, Debug)]
pub struct Cosmetic {
    pub feature: u64,
    pub base: V3,
    pub dir: V3,
    /// major (nominal) radius
    pub radius: f64,
    pub length: f64,
    pub label: String,
    pub pitch: f64,
    /// radius of the modelled cylinder the thread sits on (drill or shaft)
    pub wall: f64,
    /// inside a hole (nut thread) rather than on a shaft
    pub internal: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Cut,
}

#[derive(Clone)]
pub struct ToolBody {
    pub polys: Vec<CPolygon>,
    pub op: Op,
}

/// The path of an edge chain an exact edge tool can sweep along: a straight edge between two
/// planes, or a circular one (whole or an arc) between planes normal to its axis and
/// cylinders or cones about it.
fn edge_path(c: &EdgeChain, sa: &crate::kernel::brep::Surface, sb: &crate::kernel::brep::Surface, tol: f64) -> Option<crate::kernel::brep::blend::EdgePath> {
    use crate::kernel::brep::blend::EdgePath;
    use crate::kernel::brep::Surface;
    let n = c.points.len();
    if n < 2 {
        return None;
    }
    let p0 = c.points[0];
    let last = c.points[n - 1];
    if !c.closed && n >= 2 {
        let d = safe_norm(last - p0, V3::ZERO);
        let straight = d.length() > 0.5 && c.points.iter().all(|q| ((*q - p0) - d * (*q - p0).dot(d)).length() <= tol * 10.0);
        if straight {
            let planes = matches!(sa, Surface::Plane { .. }) && matches!(sb, Surface::Plane { .. });
            return planes.then_some(EdgePath::Line { a: p0, b: last });
        }
    }
    if n < 3 {
        return None;
    }
    // a circle through three points spread along the chain
    let (p1, p2) = (c.points[n / 3], c.points[(2 * n) / 3]);
    let (a, b) = (p1 - p0, p2 - p0);
    let nn = a.cross(b);
    if nn.length_squared() < 1e-18 {
        return None;
    }
    let centre = p0 + (b.cross(nn) * a.length_squared() + nn.cross(a) * b.length_squared()) / (2.0 * nn.length_squared());
    let axis = nn.normalize();
    let r = (p0 - centre).length();
    let fit = tol * 10.0 + r * 1e-9;
    if c.points.iter().any(|q| ((*q - centre).length() - r).abs() > fit || (*q - centre).dot(axis).abs() > fit) {
        return None;
    }
    let about_axis = |s: &Surface| match s {
        Surface::Plane { x, y, .. } => x.cross(*y).normalize().cross(axis).length() < 1e-9,
        Surface::Cylinder { o, z, .. } | Surface::Cone { o, z, .. } => z.normalize().cross(axis).length() < 1e-9 && (centre - *o).cross(axis).length() <= fit,
        _ => false,
    };
    if !about_axis(sa) || !about_axis(sb) {
        return None;
    }
    let sweep = if c.closed {
        std::f64::consts::TAU
    } else {
        c.points.windows(2).map(|w| {
            let (u, v) = (w[0] - centre, w[1] - centre);
            u.cross(v).dot(axis).atan2(u.dot(v))
        }).sum::<f64>()
    };
    Some(EdgePath::Circle { c: centre, axis, start: p0, sweep })
}

type EdgeItem = (EdgeChain, crate::kernel::brep::blend::EdgeSection, [f64; 2]);

/// The items on their own, and the rounds that share an end point with another one, convex and
/// concave ones apart.
fn meeting_rounds(items: &[EdgeItem], tol: f64) -> (Vec<&EdgeItem>, Vec<Vec<&EdgeItem>>) {
    let rounds = |i: &EdgeItem| matches!(i.1, crate::kernel::brep::blend::EdgeSection::Round { .. });
    let ends = |i: &EdgeItem| if i.0.closed || i.0.points.is_empty() { vec![] } else { vec![i.0.points[0], *i.0.points.last().unwrap()] };
    let all: Vec<Vec<V3>> = items.iter().map(ends).collect();
    let meets = |k: usize| rounds(&items[k]) && (0..items.len()).any(|j| j != k && rounds(&items[j]) && all[k].iter().any(|p| all[j].iter().any(|q| p.distance(*q) <= tol)));
    let (net, single): (Vec<usize>, Vec<usize>) = (0..items.len()).partition(|&k| meets(k));
    let part = |convex: bool| net.iter().map(|&k| &items[k]).filter(|i| i.0.convex == convex).collect::<Vec<_>>();
    (single.into_iter().map(|k| &items[k]).collect(), [part(true), part(false)].into_iter().filter(|n| !n.is_empty()).collect())
}

/// The body with the edges of `net` rounded by one exact tool (`brep::blendnet`). None when an
/// edge or a corner is not one it makes, or the boolean refuses.
fn exact_round_net(t: &Topology, net: &[&EdgeItem], body: crate::kernel::brep::Body, tol: f64, tags: &mut TagAllocator, fid: u64) -> Option<crate::kernel::brep::Body> {
    use crate::kernel::brep::blend::{EdgeFaces, EdgeSection};
    use crate::kernel::brep::blendnet::{round_net, RoundEdge};
    use crate::kernel::brep::boolean::{boolean, BoolOp};
    use crate::kernel::brep::query::volume;
    let mask = (1u32 << crate::kernel::topology::BODY_SHIFT) - 1;
    let mut edges = vec![];
    for (c, section, reach) in net {
        let EdgeSection::Round { r } = *section else { return None };
        let surf = |f: usize| tags.exact.get(&(t.face_tag(f) & mask)).cloned();
        let surfs = [surf(c.face_a)?, surf(c.face_b)?];
        let path = edge_path(c, &surfs[0], &surfs[1], tol)?;
        // the surfaces' own normals, on the side the polygons face
        let normal = |s: &crate::kernel::brep::Surface, n: V3| {
            let uv = s.project(c.points[0]).uv;
            let m = s.normal(uv.x, uv.y);
            if m.dot(n) < 0.0 { -m } else { m }
        };
        let faces = EdgeFaces { n1: normal(&surfs[0], c.n_a[0]), n2: normal(&surfs[1], c.n_b[0]), f1: c.f_a[0], f2: c.f_b[0], convex: c.convex };
        let k0 = tags.counter;
        let own = [0; 5].map(|_: u32| tags.next(fid));
        if let Some(k) = edge_gen_key(t, c, builders::KEY_ROUND) {
            tags.key_since(k0, k);
        }
        edges.push(RoundEdge { path, faces, surfs, r, reach: *reach, tags: own });
    }
    let at = |p: V3| t.chains.iter().filter(|c| !c.closed && c.points.len() > 1).flat_map(|c| [c.points[0], c.points[c.points.len() - 1]]).filter(|q| q.distance(p) <= tol).count();
    let tool = round_net(&edges, tol, &at, &mut || tags.next(fid)).ok()?;
    for f in &tool.body.faces {
        tags.exact.insert(f.tag, f.surface.clone());
    }
    let out = boolean(&body, &tool.body, if net[0].0.convex { BoolOp::Subtract } else { BoolOp::Union }).ok()?;
    // a tool that ends in corners all round takes or adds itself whole, else a round runs over
    // the border of a face
    if tool.flush {
        let (v, change) = (volume(&tool.body), (volume(&body) - volume(&out)).abs());
        if (change - v).abs() > 1e-6 * v + 1e-9 * volume(&body) {
            return None;
        }
    }
    Some(out)
}

/// A body under a rigid motion or a mirror (whichever `x` is).
fn moved_body(b: &crate::kernel::brep::Body, x: &Xform) -> Option<crate::kernel::brep::Body> {
    if x.m.determinant() < 0.0 {
        crate::kernel::brep::query::mirrored(b, x.m, x.t)
    } else {
        crate::kernel::brep::query::transformed(b, x.m, x.t)
    }
}

/// A Sammelfläche: the open sheet a surface feature made.
#[derive(Clone)]
pub struct Quilt {
    pub feature: u64,
    pub polys: Vec<CPolygon>,
}

#[derive(Clone, Default)]
pub struct RegenResult {
    /// features whose solid was combined on the exact B-rep (`brep::boolean`), not the polygons
    pub exact_booleans: Vec<u64>,
    pub polys: Vec<CPolygon>,
    pub topo: Arc<Topology>,
    pub planes: Vec<PlaneInfo>,
    pub axes: Vec<AxisInfo>,
    pub points: Vec<PointInfo>,
    pub csys: Vec<CsysInfo>,
    pub curves: Vec<CurveInfo>,
    pub cosmetics: Vec<Cosmetic>,
    pub errors: HashMap<u64, String>,
    pub tag_owner: HashMap<u32, u64>,
    /// exact surfaces by face tag, for the exact STEP export
    pub exact_surfaces: HashMap<u32, crate::kernel::brep::Surface>,
    pub param_errors: Vec<String>,
    /// shells built from convex wall pieces because a plane offset could not separate a corner
    pub shell_fallback: Vec<u64>,
    pub vars: Vars,
    /// string parameters (Zeichenkette) after parameters and relations, by upper-case name
    pub strings: crate::model::expr::Strs,
    pub tools: HashMap<u64, ToolBody>,
    /// sketch / placement plane of each feature as it was resolved during regeneration
    pub frames: HashMap<u64, Frame>,
    pub rolled_back: HashSet<u64>,
    /// quilts still shown (consumed ones are hidden, as in Creo)
    pub quilts: Vec<Quilt>,
    /// bodies in order: (body id — 0 for Körper 1, else the creating feature — and polygon count)
    pub bodies: Vec<(u64, usize)>,
    pub time: f64,
    pub generation: u64,
    /// Blech: the sheet metal part as regenerated so far
    pub sheet: Option<crate::model::sheet::SheetBody>,
    /// every instance of each pattern (the leader excluded) with its index and whether it is
    /// made: for the instance list of the pattern dialog
    pub pattern_instances: HashMap<u64, Vec<([u32; 2], bool)>>,
    /// Placement of every built instance of a transform pattern (for reference patterns)
    pub pattern_xforms: HashMap<u64, Vec<([u32; 2], Xform)>>,
}

impl RegenResult {
    pub fn plane(&self, id: u64) -> Option<&PlaneInfo> {
        self.planes.iter().find(|p| p.id == id)
    }
    pub fn axis(&self, id: u64) -> Option<&AxisInfo> {
        self.axes.iter().find(|a| a.id == id)
    }
    /// Direction of an axis reference in this result.
    pub fn axis_dir(&self, a: &AxisRef) -> Option<V3> {
        match a {
            AxisRef::WorldX => Some(V3::X),
            AxisRef::WorldY => Some(V3::Y),
            AxisRef::WorldZ => Some(V3::Z),
            AxisRef::Axis(id) => self.axis(*id).map(|x| x.dir),
        }
    }
    /// The plane a sweep's section is drawn on, for its trajectory `path` in world space.
    pub fn sweep_section_plane(&self, d: &SweepDef, path: &[V3], closed: bool) -> Frame {
        let dir = d.orient_dir.as_ref().and_then(|a| self.axis_dir(a)).or_else(|| d.orient_plane.as_ref().and_then(|p| self.frame_for(p)).map(|f| f.z()));
        let sf = sweep_section_frame_oriented(path, closed, d.orient, dir).unwrap_or_else(|_| sweep_section_frame(path));
        // X-Leitkurve: x axis towards the rail, which is sketched on the trajectory's plane
        let rail = d.x_traj.and_then(|i| d.trajectories.get(i)).and_then(|t| t.trajectory().ok()).zip(d.plane.as_ref().and_then(|p| self.frame_for(p)));
        match rail {
            Some(((pts, _), pf)) => {
                let w: Vec<V3> = pts.iter().map(|p| pf.to_world(*p)).collect();
                x_traj_frame(&sf, &w).unwrap_or(sf)
            }
            None => sf,
        }
    }
    /// The parts the graphics window draws from (topology, datums, curves, cosmetics) without
    /// the solid polygons, tool bodies and other per-feature data: cheap enough for every frame.
    pub fn view_clone(&self) -> RegenResult {
        RegenResult {
            topo: self.topo.clone(),
            planes: self.planes.clone(),
            axes: self.axes.clone(),
            points: self.points.clone(),
            csys: self.csys.clone(),
            curves: self.curves.clone(),
            cosmetics: self.cosmetics.clone(),
            generation: self.generation,
            time: self.time,
            ..Default::default()
        }
    }
    pub fn frame_for(&self, r: &PlaneRef) -> Option<Frame> {
        match r {
            PlaneRef::Datum(id) => self.plane(*id).map(|p| p.frame),
            PlaneRef::Face(f) => self.topo.match_ref(f).and_then(|i| self.topo.face_frame(i)),
        }
    }
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A fresh display generation (invalidates GPU buffers).
pub fn next_generation() -> u64 {
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct Regen<'a> {
    data: &'a ModelData,
    vars: Vars,
    polys: Vec<CPolygon>,
    topo: Option<Arc<Topology>>,
    tags: TagAllocator,
    res: RegenResult,
    planes: HashMap<u64, PlaneInfo>,
    axes: HashMap<u64, AxisInfo>,
    auto_axis: usize,
    quilts: Vec<(u64, Vec<CPolygon>)>,
    consumed: HashSet<u64>,
    /// all bodies; the current one's polygons live in `polys`
    bodies: Vec<(u64, Vec<CPolygon>)>,
    cur: usize,
}

/// Regenerates the model as shown (the active family table instance, or the generic).
pub fn run(data: &ModelData) -> RegenResult {
    let shown = data.shown();
    run_features(&shown, &shown.features, shown.insert_index)
}

pub fn run_features(data: &ModelData, features: &[Feature], stop: Option<usize>) -> RegenResult {
    let t0 = std::time::Instant::now();
    let mut r = Regen::start(data);
    r.steps(features, stop);
    r.finish(features, t0)
}

/// Records the owning feature in every face and edge reference that has none (files written
/// before `FaceRef::owner` existed): the model is regenerated once, and before each feature its
/// owner-less references are resolved on the topology it is placed on, exactly as regeneration
/// resolves them. The geometry does not change; from then on a reference whose parent is
/// suppressed or deleted fails instead of re-attaching elsewhere. Returns the model and the
/// number of references anchored. Suppressed features keep their references as they are.
pub fn anchor_references(data: &ModelData) -> (ModelData, usize) {
    let shown = data.shown();
    let mut out = data.clone();
    let mut count = 0;
    let mut r = Regen::start(&shown);
    let stop = shown.insert_index.unwrap_or(usize::MAX);
    for (i, f) in shown.features.iter().enumerate() {
        if i >= stop {
            break;
        }
        if !f.suppressed && !r.polys.is_empty() {
            if let Some((kind, n)) = r.anchor_kind(f) {
                if let Some(g) = out.features.iter_mut().find(|g| g.id == f.id && g.kind == f.kind) {
                    g.kind = kind;
                    count += n;
                }
            }
        }
        r.steps(std::slice::from_ref(f), None);
    }
    (out, count)
}

/// The state of a regeneration after some features, so that the features after them can be
/// regenerated without repeating the work (the preview of a feature being defined).
#[derive(Clone)]
pub struct Snapshot {
    vars: Vars,
    polys: Vec<CPolygon>,
    topo: Option<Arc<Topology>>,
    tags: TagAllocator,
    res: RegenResult,
    planes: HashMap<u64, PlaneInfo>,
    axes: HashMap<u64, AxisInfo>,
    auto_axis: usize,
    quilts: Vec<(u64, Vec<CPolygon>)>,
    consumed: HashSet<u64>,
    bodies: Vec<(u64, Vec<CPolygon>)>,
    cur: usize,
    /// what the snapshot was made from; `run_after` checks it is still the same
    pub features: Vec<Feature>,
    pub parameters: Vec<Parameter>,
    pub relations: String,
    feature_body: HashMap<u64, u64>,
    default_body: u64,
}

/// `run_features(data, features, None)` that also keeps the state for `run_after`.
pub fn run_snapshot(data: &ModelData, features: &[Feature]) -> (RegenResult, Snapshot) {
    let t0 = std::time::Instant::now();
    let mut r = Regen::start(data);
    r.steps(features, None);
    r.topo();
    let snap = Snapshot {
        vars: r.vars.clone(),
        polys: r.polys.clone(),
        topo: r.topo.clone(),
        tags: r.tags.clone(),
        res: r.res.clone(),
        planes: r.planes.clone(),
        axes: r.axes.clone(),
        auto_axis: r.auto_axis,
        quilts: r.quilts.clone(),
        consumed: r.consumed.clone(),
        bodies: r.bodies.clone(),
        cur: r.cur,
        features: features.to_vec(),
        parameters: data.parameters.clone(),
        relations: data.relations.clone(),
        feature_body: data.feature_body.clone(),
        default_body: data.default_body,
    };
    (r.finish(features, t0), snap)
}

impl Snapshot {
    /// The snapshot still describes the start of `data` (same features before, same parameters).
    pub fn fits(&self, data: &ModelData, before: &[Feature]) -> bool {
        self.features.as_slice() == before
            && self.parameters == data.parameters
            && self.relations == data.relations
            && self.feature_body == data.feature_body
            && self.default_body == data.default_body
    }
}

/// Keeps the regeneration state of the last run, so that a change near the end of the model
/// (a new feature, a redefined last feature) regenerates only what comes after the kept state
/// instead of the whole history.
#[derive(Default)]
pub struct Cache {
    snaps: Vec<Snapshot>,
}

impl Cache {
    pub fn clear(&mut self) {
        self.snaps.clear();
    }

    /// The state after all of `features`, if the last run ended there.
    pub fn snapshot(&self, data: &ModelData, features: &[Feature]) -> Option<&Snapshot> {
        self.snaps.iter().find(|s| s.features.len() == features.len() && s.fits(data, features))
    }

    /// Like `run`, starting from the longest kept state that still fits.
    pub fn run(&mut self, data: &ModelData) -> RegenResult {
        let shown = data.shown();
        let n = shown.insert_index.map(|i| i.min(shown.features.len())).unwrap_or(shown.features.len());
        let mut res = self.run_features(&shown, &shown.features[..n]);
        for f in &shown.features[n..] {
            res.rolled_back.insert(f.id);
        }
        res
    }

    /// Like `run_features(data, features, None)`.
    pub fn run_features(&mut self, data: &ModelData, features: &[Feature]) -> RegenResult {
        let t0 = std::time::Instant::now();
        let n = features.len();
        let best = self.snaps.iter().filter(|s| s.features.len() <= n && s.fits(data, &features[..s.features.len()])).max_by_key(|s| s.features.len());
        let (mut r, done) = match best {
            Some(s) => {
                let k = s.features.len();
                let s = s.clone();
                (
                    Regen {
                        data,
                        vars: s.vars,
                        polys: s.polys,
                        topo: s.topo,
                        tags: s.tags,
                        res: s.res,
                        planes: s.planes,
                        axes: s.axes,
                        auto_axis: s.auto_axis,
                        quilts: s.quilts,
                        consumed: s.consumed,
                        bodies: s.bodies,
                        cur: s.cur,
                    },
                    k,
                )
            }
            None => (Regen::start(data), 0),
        };
        let snap = |r: &Regen, k: usize| Snapshot {
            vars: r.vars.clone(),
            polys: r.polys.clone(),
            topo: r.topo.clone(),
            tags: r.tags.clone(),
            res: r.res.clone(),
            planes: r.planes.clone(),
            axes: r.axes.clone(),
            auto_axis: r.auto_axis,
            quilts: r.quilts.clone(),
            consumed: r.consumed.clone(),
            bodies: r.bodies.clone(),
            cur: r.cur,
            features: features[..k].to_vec(),
            parameters: data.parameters.clone(),
            relations: data.relations.clone(),
            feature_body: data.feature_body.clone(),
            default_body: data.default_body,
        };
        // keep the state before the last feature (it is the one most often redefined) and at the end
        let mut keep = vec![];
        if done < n {
            if n >= 1 && done < n - 1 {
                r.steps(&features[done..n - 1], None);
            }
            if n >= 1 && done < n {
                keep.push(snap(&r, n - 1));
                r.steps(&features[n - 1..], None);
            }
        } else if let Some(prev) = self.snaps.iter().find(|s| s.features.len() + 1 == n && s.fits(data, &features[..n - 1])) {
            keep.push(prev.clone());
        }
        r.topo();
        keep.push(snap(&r, n));
        self.snaps = keep;
        r.finish(features, t0)
    }
}

/// Regenerates `extra` on top of a snapshot: the same result as `run_features` over the snapshot's
/// features followed by `extra`.
pub fn run_after(data: &ModelData, snap: &Snapshot, extra: &[Feature]) -> RegenResult {
    let t0 = std::time::Instant::now();
    let s = snap.clone();
    let mut r = Regen {
        data,
        vars: s.vars,
        polys: s.polys,
        topo: s.topo,
        tags: s.tags,
        res: s.res,
        planes: s.planes,
        axes: s.axes,
        auto_axis: s.auto_axis,
        quilts: s.quilts,
        consumed: s.consumed,
        bodies: s.bodies,
        cur: s.cur,
    };
    r.steps(extra, None);
    let all: Vec<Feature> = snap.features.iter().chain(extra.iter()).cloned().collect();
    r.finish(&all, t0)
}

impl<'a> Regen<'a> {
    fn start(data: &'a ModelData) -> Regen<'a> {
        let ev = data.evaluate_all();
        let (vars, perr) = (ev.vars, ev.errors);
        let strings = ev.strings;
        let mut r = Regen {
            data,
            vars: vars.clone(),
            polys: vec![],
            topo: None,
            tags: TagAllocator::default(),
            res: RegenResult::default(),
            planes: HashMap::new(),
            axes: HashMap::new(),
            auto_axis: 0,
            quilts: vec![],
            consumed: HashSet::new(),
            bodies: vec![(0, vec![])],
            cur: 0,
        };
        r.res.vars = vars;
        r.res.param_errors = perr;
        r.res.strings = strings;
        r
    }

    fn steps(&mut self, features: &[Feature], stop: Option<usize>) {
        let data = self.data;
        for (i, f) in features.iter().enumerate() {
            if stop.map(|s| i >= s).unwrap_or(false) {
                self.res.rolled_back.insert(f.id);
                continue;
            }
            if f.suppressed {
                continue;
            }
            // each solid feature works on its own body
            if !matches!(f.kind, FeatureKind::Body(_)) {
                // a feature being created (not yet in the model) goes into the default body
                let b = data.feature_body.get(&f.id).copied().unwrap_or(if data.feature(f.id).is_none() { data.default_body } else { 0 });
                let i = self.bodies.iter().position(|x| x.0 == b).unwrap_or(0);
                self.switch_body(i);
            }
            if let Err(e) = self.missing_ref_owners(f).and_then(|_| self.apply(f)) {
                self.res.errors.insert(f.id, e);
            }
        }
    }

    fn finish(mut self, features: &[Feature], t0: std::time::Instant) -> RegenResult {
        self.sync_out();
        // vertices the booleans left on facet chords go onto the true surfaces
        let single = self.bodies.len() == 1;
        let mut reuse = None;
        for b in &mut self.bodies {
            let (snapped, topo) = crate::model::exact_snap::snap_topo(&b.1, &self.tags.exact);
            match snapped {
                Some((p, _)) => b.1 = p,
                // nothing moved: the topology built for the check is the part's own
                None if single => reuse = topo,
                None => {}
            }
        }
        self.res.bodies = self.bodies.iter().map(|b| (b.0, b.1.len())).collect();
        let all: Vec<CPolygon> = self.bodies.iter_mut().flat_map(|b| std::mem::take(&mut b.1)).collect();
        self.bodies = vec![(0, vec![])];
        self.set_polys(all);
        if let Some(mut t) = reuse {
            t.owners = Arc::new(self.tags.owner.clone());
            t.keys = Arc::new(self.tags.key.clone());
            self.topo = Some(Arc::new(t));
        }
        self.res.quilts = self.quilts.iter().filter(|q| !self.consumed.contains(&q.0)).map(|q| Quilt { feature: q.0, polys: q.1.clone() }).collect();
        let topo = self.topo();
        let mut res = self.res;
        res.polys = self.polys;
        res.topo = topo;
        res.planes = features.iter().filter_map(|f| self.planes.get(&f.id).cloned()).collect();
        let mut axes: Vec<AxisInfo> = self.axes.into_values().collect();
        axes.sort_by_key(|a| a.id);
        res.axes = axes;
        res.exact_surfaces = std::mem::take(&mut self.tags.exact);
        res.tag_owner = self.tags.owner;
        res.time = t0.elapsed().as_secs_f64();
        res.generation = next_generation();
        res
    }
}

/// What an edge chain is, recognised from its points: a straight line (ends), a circle or arc
/// (centre, unit normal, radius, start point), or something else. Tolerance relative to size.
pub enum ChainShape {
    Line(V3, V3),
    Circle { center: V3, normal: V3, radius: f64, start: V3 },
    Other,
}

pub fn chain_shape(pts: &[V3], closed: bool) -> ChainShape {
    if pts.len() < 2 {
        return ChainShape::Other;
    }
    let (a, b) = (pts[0], *pts.last().unwrap());
    let size = pts.iter().map(|p| (*p - a).length()).fold(0.0, f64::max).max(1e-12);
    let tol = size * 1e-6;
    if !closed && (b - a).length() > tol {
        let u = (b - a).normalize();
        if pts.iter().all(|p| (*p - a - u * (*p - a).dot(u)).length() <= tol) {
            return ChainShape::Line(a, b);
        }
    }
    if pts.len() < 3 {
        return ChainShape::Other;
    }
    // circle through the start, a middle and the end point (or three spread points if closed)
    let (p0, p1, p2) = if closed { (pts[0], pts[pts.len() / 3], pts[2 * pts.len() / 3]) } else { (a, pts[pts.len() / 2], b) };
    let (u, v) = (p1 - p0, p2 - p0);
    let w = u.cross(v);
    if w.length() < tol * size {
        return ChainShape::Other;
    }
    let center = p0 + (w.cross(u) * v.dot(v) + v.cross(w) * u.dot(u)) / (2.0 * w.dot(w));
    let radius = (p0 - center).length();
    let normal = w.normalize();
    // tessellation leaves points on the circle: every point must be at the radius, in the plane
    let ok = pts.iter().all(|p| ((*p - center).length() - radius).abs() <= tol.max(radius * 1e-6) && (*p - center).dot(normal).abs() <= tol.max(radius * 1e-6));
    if ok {
        ChainShape::Circle { center, normal, radius, start: a }
    } else {
        ChainShape::Other
    }
}

/// The point at `value` along a chain: a ratio of its length (0…1), or a length with
/// `by_length`, measured from its first point (or its last with `from_end`). Straight edges and
/// circular arcs are evaluated exactly; other chains along their polyline.
pub fn point_on_chain(pts: &[V3], closed: bool, value: f64, by_length: bool, from_end: bool) -> Result<V3, String> {
    // recognise the shape on the chain as it is (a closed chain does not repeat its start)
    let recognised = chain_shape(pts, closed);
    let mut pts: Vec<V3> = pts.to_vec();
    if closed {
        pts.push(pts[0]);
    }
    if from_end {
        pts.reverse();
    }
    let n = pts.len();
    if n < 2 {
        return Err("Die Kante ist zu kurz.".into());
    }
    let shape = match recognised {
        // walk from the (possibly reversed) first point
        ChainShape::Circle { center, normal, radius, .. } => ChainShape::Circle { center, normal, radius, start: pts[0] },
        ChainShape::Line(..) => chain_shape(&pts, false),
        ChainShape::Other => ChainShape::Other,
    };
    let poly_len: f64 = pts.windows(2).map(|w| (w[1] - w[0]).length()).sum();
    // exact length and evaluation for lines and arcs
    let (len, eval): (f64, Box<dyn Fn(f64) -> V3>) = match shape {
        ChainShape::Line(a, b) => ((b - a).length(), Box::new(move |s: f64| a + (b - a).normalize() * s)),
        ChainShape::Circle { center, normal, radius, start } => {
            // sweep angle from the polyline's turning, in the direction it runs
            let x = (start - center).normalize();
            let y = normal.cross(x);
            let mut ang = 0.0;
            for w in pts.windows(2) {
                let (a0, a1) = (w[0] - center, w[1] - center);
                ang += f64::atan2(x.dot(a0) * y.dot(a1) - y.dot(a0) * x.dot(a1), x.dot(a0) * x.dot(a1) + y.dot(a0) * y.dot(a1));
            }
            let sweep = ang.abs();
            let sg = ang.signum();
            (radius * sweep, Box::new(move |s: f64| {
                let t = sg * s / radius;
                center + x * radius * t.cos() + y * radius * t.sin()
            }))
        }
        ChainShape::Other => {
            let p = pts.clone();
            (poly_len, Box::new(move |s: f64| {
                let mut left = s;
                for w in p.windows(2) {
                    let l = (w[1] - w[0]).length();
                    if left <= l || l == 0.0 {
                        return w[0] + (w[1] - w[0]) * if l > 0.0 { left / l } else { 0.0 };
                    }
                    left -= l;
                }
                *p.last().unwrap()
            }))
        }
    };
    let s = if by_length { value } else { value * len };
    if !(-1e-9..=len + 1e-9).contains(&s) {
        return Err(if by_length { format!("Die Länge muss zwischen 0 und {:.4} liegen (Kantenlänge).", len) } else { "Das Verhältnis muss zwischen 0 und 1 liegen.".to_string() });
    }
    Ok(eval(s.clamp(0.0, len)))
}

/// Mittelebene of two planes: halfway between them when parallel (either orientation), else
/// a plane bisecting their angle through their line of intersection. Of the two bisectors the
/// one whose normal is the sum of the (oriented) normals comes first; `other` takes the second.
pub fn midplane(f1: &Frame, f2: &Frame, other: bool) -> Result<Frame, String> {
    let (n1, n2) = (f1.z(), f2.z());
    let (d1, d2) = (n1.dot(f1.origin), n2.dot(f2.origin));
    // points equidistant from both planes: (n1 − s·n2)·x = d1 − s·d2 with s = ±1
    let plus = n1 + n2;
    let minus = n1 - n2;
    let parallel = n1.cross(n2).length() < 1e-9;
    let (n, d) = if parallel {
        // only one equidistant plane; its normal keeps the first reference's side
        if plus.length() > minus.length() {
            (plus, d1 + d2)
        } else {
            (minus, d1 - d2)
        }
    } else if !other {
        (plus, d1 + d2)
    } else {
        (minus, d1 - d2)
    };
    let len = n.length();
    if len < 1e-12 {
        return Err("Aus diesen Referenzen lässt sich keine Mittelebene bilden.".into());
    }
    let n = n / len;
    Ok(Frame::plane_through(n * (d / len), n))
}

/// Owning features recorded in a feature's stored face and edge references (`FaceRef::owner`,
/// `EdgeRef::owners`), found in its serialised form so every feature type is covered.
pub fn ref_owners(kind: &FeatureKind) -> Vec<u64> {
    fn walk(v: &serde_json::Value, out: &mut Vec<u64>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    match (k.as_str(), x) {
                        ("owner", serde_json::Value::Number(n)) => out.extend(n.as_u64()),
                        ("owners", serde_json::Value::Array(a)) if a.len() == 2 => out.extend(a.iter().filter_map(|n| n.as_u64())),
                        _ => walk(x, out),
                    }
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    // cheap test first: most features (sketch-based ones on datum planes) have none
    let Ok(text) = serde_json::to_string(kind) else { return vec![] };
    if !text.contains("\"owner") {
        return vec![];
    }
    let mut out = vec![];
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
        walk(&v, &mut out);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Entfernen: takes the polygons `gone` out of the solid and closes each opening with a flat cap,
/// so the neighbouring faces run on across it (a hole, pocket, boss, round or chamfer disappears).
/// Works when every opening lies in a plane.
pub fn remove_faces(t: &Topology, gone: &HashSet<usize>, new_tag: u32) -> Result<Vec<CPolygon>, String> {
    let poly = |pi: usize| -> Option<CPolygon> {
        let v: Vec<csg::CVertex> =
            t.polys[pi].iter().enumerate().map(|(k, &i)| csg::CVertex { p: t.positions[i], n: t.vnormals[pi].get(k).copied().unwrap_or(t.planes[pi].n) }).collect();
        Some(CPolygon { v, plane: t.planes[pi], tag: t.tags[pi] })
    };
    let mut out: Vec<CPolygon> = (0..t.polys.len()).filter(|pi| !gone.contains(pi)).filter_map(poly).collect();
    if out.is_empty() {
        return Err("Es können nicht alle Flächen des Körpers entfernt werden.".into());
    }
    // directed edges of the removed polygons; the ones without a partner bound the openings
    let mut edges: HashSet<(usize, usize)> = HashSet::new();
    for &pi in gone {
        let p = &t.polys[pi];
        for k in 0..p.len() {
            edges.insert((p[k], p[(k + 1) % p.len()]));
        }
    }
    let mut next: HashMap<usize, usize> = HashMap::new();
    for &(u, v) in &edges {
        if !edges.contains(&(v, u))
            && next.insert(u, v).is_some() {
                return Err("Die gewählten Flächen berühren sich nur in einem Punkt; die Öffnung ist nicht eindeutig.".into());
            }
    }
    if next.is_empty() {
        return Err("Die gewählten Flächen bilden den ganzen Körper.".into());
    }
    // tag of the face on the other side of an edge (u -> v as the removed polygon runs it)
    let mut owner: HashMap<(usize, usize), usize> = HashMap::new();
    for pi in (0..t.polys.len()).filter(|pi| !gone.contains(pi)) {
        let p = &t.polys[pi];
        for k in 0..p.len() {
            owner.insert((p[k], p[(k + 1) % p.len()]), pi);
        }
    }
    let mut loops: Vec<Vec<usize>> = vec![];
    while let Some((&start, _)) = next.iter().next() {
        let mut l = vec![start];
        let mut cur = start;
        loop {
            let Some(n) = next.remove(&cur) else { return Err("Die Öffnung ist nicht geschlossen.".into()) };
            if n == start {
                break;
            }
            l.push(n);
            cur = n;
            if l.len() > 200_000 {
                return Err("Die Öffnung ist nicht geschlossen.".into());
            }
        }
        loops.push(l);
    }
    // each loop must be flat; loops in one plane form caps with holes
    struct Lp {
        idx: Vec<usize>,
        n: V3,
        w: f64,
        area: f64,
    }
    let mut lps: Vec<Lp> = vec![];
    for l in loops {
        let pts: Vec<V3> = l.iter().map(|&i| t.positions[i]).collect();
        let Some(pl) = csg::CPlane::newell(&pts) else { continue };
        let size = pts.iter().fold(0.0f64, |m, p| m.max((*p - pts[0]).length())).max(1e-9);
        if pts.iter().any(|p| (pl.n.dot(*p) - pl.w).abs() > 1e-4 * size.max(1.0)) {
            return Err("Die Öffnung, die beim Entfernen entsteht, liegt nicht in einer Ebene. Flächen wählen, deren Rand eben ist (z. B. Bohrung, Tasche, Nabe, Rundung zwischen ebenen Flächen).".into());
        }
        let mut a = V3::ZERO;
        for k in 1..pts.len() - 1 {
            a += (pts[k] - pts[0]).cross(pts[k + 1] - pts[0]);
        }
        lps.push(Lp { idx: l, n: pl.n, w: pl.w, area: a.length() * 0.5 });
    }
    // a cap that lies in the removed faces themselves would change nothing (a chamfer face)
    if lps.iter().all(|l| gone.iter().any(|pi| t.planes[*pi].n.dot(l.n).abs() > 0.9999 && (t.planes[*pi].n.dot(l.n) * t.planes[*pi].w - l.w).abs() < 1e-4)) {
        return Err("Die Öffnung liegt in den entfernten Flächen selbst.".into());
    }
    lps.sort_by(|a, b| b.area.partial_cmp(&a.area).unwrap());
    let mut used = vec![false; lps.len()];
    for i in 0..lps.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let (n, w) = (lps[i].n, lps[i].w);
        let x = safe_norm(if n.x.abs() < 0.9 { V3::X.cross(n) } else { V3::Y.cross(n) }, V3::X);
        let y = n.cross(x);
        let to2 = |p: V3| V2::new(p.dot(x), p.dot(y));
        let outer: Vec<V2> = lps[i].idx.iter().map(|&k| to2(t.positions[k])).collect();
        let inside = |q: V2| {
            let mut c = false;
            let m = outer.len();
            for a in 0..m {
                let (p0, p1) = (outer[a], outer[(a + 1) % m]);
                if (p0.y > q.y) != (p1.y > q.y) && q.x < (p1.x - p0.x) * (q.y - p0.y) / (p1.y - p0.y) + p0.x {
                    c = !c;
                }
            }
            c
        };
        // smaller loops in the same plane that run the other way round are holes of this cap
        let mut ids: Vec<usize> = lps[i].idx.clone();
        let mut holes: Vec<Vec<V2>> = vec![];
        for j in i + 1..lps.len() {
            if used[j] || lps[j].n.dot(n) > -0.999 || (lps[j].w + w).abs() > 1e-4 {
                continue;
            }
            let h: Vec<V2> = lps[j].idx.iter().map(|&k| to2(t.positions[k])).collect();
            if !inside(h[0]) {
                continue;
            }
            used[j] = true;
            ids.extend(lps[j].idx.iter().copied());
            holes.push(h);
        }
        // the cap continues the face beside it when that face lies in the same plane
        let l0 = &lps[i].idx;
        let beside = owner.get(&(l0[1], l0[0])).copied().filter(|pi| t.planes[*pi].n.dot(n) > 0.9999 && (t.planes[*pi].w - w).abs() < 1e-4);
        let tag = beside.map(|pi| t.tags[pi]).unwrap_or(new_tag);
        for tri in crate::kernel::triangulate::triangulate(&outer, &holes) {
            let v: Vec<csg::CVertex> = tri.iter().map(|&k| csg::CVertex { p: t.positions[ids[k]], n }).collect();
            if let Some(mut p) = CPolygon::new(v, tag) {
                if p.plane.n.dot(n) < 0.0 {
                    p.flip();
                }
                out.push(p);
            }
        }
    }
    Ok(out)
}

/// A box given by a corner frame: centre `c`, half sizes along the unit axes.
fn obox(c: V3, ax: [V3; 3], h: [f64; 3], tag: u32) -> Vec<CPolygon> {
    let p = |i: f64, j: f64, k: f64| c + ax[0] * (i * h[0]) + ax[1] * (j * h[1]) + ax[2] * (k * h[2]);
    let quads = [
        [p(-1., -1., -1.), p(-1., 1., -1.), p(1., 1., -1.), p(1., -1., -1.)],
        [p(-1., -1., 1.), p(1., -1., 1.), p(1., 1., 1.), p(-1., 1., 1.)],
        [p(-1., -1., -1.), p(1., -1., -1.), p(1., -1., 1.), p(-1., -1., 1.)],
        [p(-1., 1., -1.), p(-1., 1., 1.), p(1., 1., 1.), p(1., 1., -1.)],
        [p(-1., -1., -1.), p(-1., -1., 1.), p(-1., 1., 1.), p(-1., 1., -1.)],
        [p(1., -1., -1.), p(1., 1., -1.), p(1., 1., 1.), p(1., -1., 1.)],
    ];
    csg::orient_outward(quads.iter().filter_map(|q| CPolygon::flat(q, tag)).collect())
}

/// Entfernen of faces whose opening is not flat (a round or chamfer between planar faces): the
/// planar faces around them are extended until they meet. Returns the body to add (a convex
/// round or chamfer gets its corner back) or to cut away (a concave one loses its fillet).
pub fn extend_over(t: &Topology, gone: &HashSet<usize>, tag: u32) -> Result<(Vec<CPolygon>, bool), String> {
    // faces beside the removed ones
    let mut edges: HashSet<(usize, usize)> = HashSet::new();
    for &pi in gone {
        let p = &t.polys[pi];
        for k in 0..p.len() {
            edges.insert((p[k], p[(k + 1) % p.len()]));
        }
    }
    let mut planes: Vec<(V3, f64)> = vec![];
    for pi in (0..t.polys.len()).filter(|pi| !gone.contains(pi)) {
        let p = &t.polys[pi];
        if !(0..p.len()).any(|k| edges.contains(&(p[(k + 1) % p.len()], p[k]))) {
            continue;
        }
        if !t.faces[t.poly_face[pi]].planar {
            return Err("Entfernen: die Flächen neben den gewählten sind gekrümmt und lassen sich nicht über die Lücke verlängern.".into());
        }
        let (n, w) = (t.planes[pi].n, t.planes[pi].w);
        if !planes.iter().any(|q| q.0.dot(n) > 0.9999 && (q.1 - w).abs() < 1e-5) {
            planes.push((n, w));
        }
    }
    if planes.len() < 2 {
        return Err(String::new());
    }
    let mut bb = BBox::default();
    let (mut c, mut k) = (V3::ZERO, 0.0);
    for &pi in gone {
        for &i in &t.polys[pi] {
            bb.add(t.positions[i]);
            c += t.positions[i];
            k += 1.0;
        }
    }
    let c = c / k;
    // reach beyond the removed faces far enough to hold the corner they replaced
    let size = bb.size();
    let reach = [size.x, size.y, size.z].into_iter().filter(|v| *v > 1e-6).fold(f64::INFINITY, f64::min);
    let m = if reach.is_finite() { reach * 0.5 } else { 1.0 };
    let big = bb.diagonal() * 4.0 + 10.0;
    let mut plug = obox(bb.center(), [V3::X, V3::Y, V3::Z], [size.x / 2.0 + m, size.y / 2.0 + m, size.z / 2.0 + m], tag);
    // keep, of every neighbouring plane, the side the removed faces are on
    let inside = planes.iter().all(|(n, w)| n.dot(c) - w < 1e-7);
    for (n, w) in &planes {
        let keep_back = n.dot(c) - w < 1e-7;
        let dir = if keep_back { -*n } else { *n };
        let x = safe_norm(if n.x.abs() < 0.9 { V3::X.cross(*n) } else { V3::Y.cross(*n) }, V3::X);
        let slab = obox(*n * *w + dir * big, [x, n.cross(x), *n], [big, big, big], tag);
        plug = csg::intersect(&plug, &slab);
        if plug.is_empty() {
            return Err("Entfernen: die Nachbarflächen schließen die Lücke nicht.".into());
        }
    }
    Ok((plug, inside))
}

/// Joins the chosen edges that continue each other tangentially into one chain, as Creo rounds
/// and chamfers a tangent chain as a single edge. Without this each piece gets its own tool, and
/// the tools leave slivers and gaps where they meet.
pub fn merge_tangent(mut chains: Vec<EdgeChain>) -> Vec<EdgeChain> {
    fn reverse(c: &mut EdgeChain) {
        c.points.reverse();
        c.n_a.reverse();
        c.n_b.reverse();
        c.f_a.reverse();
        c.f_b.reverse();
    }
    let near = |a: V3, b: V3| (a - b).length() < 1e-6;
    loop {
        let mut found = None;
        'search: for i in 0..chains.len() {
            for j in 0..chains.len() {
                if i == j || chains[i].closed || chains[j].closed || chains[i].convex != chains[j].convex || chains[i].points.len() < 2 || chains[j].points.len() < 2 {
                    continue;
                }
                let (a, b) = (&chains[i], &chains[j]);
                let (ae, bs, be) = (*a.points.last().unwrap(), b.points[0], *b.points.last().unwrap());
                // j continues at the end of i, either way round
                for rev in [false, true] {
                    let (start, next) = if rev { (be, b.points[b.points.len() - 2]) } else { (bs, b.points[1]) };
                    if !near(ae, start) {
                        continue;
                    }
                    let da = safe_norm(ae - a.points[a.points.len() - 2], V3::X);
                    let db = safe_norm(next - start, V3::X);
                    if da.dot(db) > 0.98 {
                        found = Some((i, j, rev));
                        break 'search;
                    }
                }
            }
        }
        let Some((i, j, rev)) = found else { break };
        let mut b = chains[j].clone();
        if rev {
            reverse(&mut b);
        }
        let a = &mut chains[i];
        // the same face must stay on the same side along the whole chain
        let na = *a.n_a.last().unwrap();
        if b.n_a[0].dot(na) < b.n_b[0].dot(na) {
            std::mem::swap(&mut b.n_a, &mut b.n_b);
            std::mem::swap(&mut b.f_a, &mut b.f_b);
        }
        a.points.extend(b.points.into_iter().skip(1));
        a.n_a.extend(b.n_a.into_iter().skip(1));
        a.n_b.extend(b.n_b.into_iter().skip(1));
        a.f_a.extend(b.f_a.into_iter().skip(1));
        a.f_b.extend(b.f_b.into_iter().skip(1));
        if a.points.len() > 3 && near(a.points[0], *a.points.last().unwrap()) {
            // the chain closes on itself, tangentially
            let d0 = safe_norm(a.points[1] - a.points[0], V3::X);
            let d1 = safe_norm(*a.points.last().unwrap() - a.points[a.points.len() - 2], V3::X);
            if d0.dot(d1) > 0.98 {
                a.points.pop();
                a.n_a.pop();
                a.n_b.pop();
                a.f_a.pop();
                a.f_b.pop();
                a.closed = true;
            }
        }
        chains.remove(j);
    }
    chains
}

/// Frame of the Zug-Verbund's second section: the sweep's moving frame at the trajectory end.
pub fn sweep_end_frame(path: &[V3]) -> Frame {
    let start = sweep_section_frame(path);
    let rings = builders::sweep_rings(path, false, &start);
    let r = &rings[rings.len() - 1];
    let o = r(V2::ZERO);
    Frame { origin: o, x: safe_norm(r(V2::new(1.0, 0.0)) - o, V3::X), y: safe_norm(r(V2::new(0.0, 1.0)) - o, V3::Y) }
}

/// The polygons of `polys` not lying in any of the planes (point, normal).
pub fn strip_caps(polys: Vec<CPolygon>, planes: &[(V3, V3)]) -> Vec<CPolygon> {
    let mut bb = BBox::default();
    for p in &polys {
        for v in &p.v {
            bb.add(v.p);
        }
    }
    let tol = 1e-6 * (1.0 + bb.diagonal());
    let on = |p: &CPolygon, (o, n): &(V3, V3)| {
        let n = safe_norm(*n, V3::Z);
        p.plane.n.dot(n).abs() > 1.0 - 1e-6 && p.v.iter().all(|v| (v.p - *o).dot(n).abs() <= tol)
    };
    polys.into_iter().filter(|p| !planes.iter().any(|pl| on(p, pl))).collect()
}

/// A quadrilateral (or triangle, where two corners meet) of an open sheet.
fn sheet_quad(c: [V3; 4], tag: u32) -> Option<CPolygon> {
    let mut pts: Vec<V3> = vec![];
    for p in c {
        if pts.last().is_none_or(|q: &V3| (*q - p).length() > 1e-12) {
            pts.push(p);
        }
    }
    if pts.len() > 1 && (pts[0] - *pts.last().unwrap()).length() <= 1e-12 {
        pts.pop();
    }
    if pts.len() < 3 {
        return None;
    }
    let n = safe_norm((pts[1] - pts[0]).cross(pts[2] - pts[0]), V3::Z);
    if n.length() < 0.5 || (pts[1] - pts[0]).cross(pts[2] - pts[0]).length() < 1e-18 {
        return None;
    }
    CPolygon::new(pts.into_iter().map(|p| CVertex { p, n }).collect(), tag)
}

/// A sketch chain swept straight along the frame normal from height z0 to z1: an open sheet.
pub fn extrude_sheet(pts: &[V2], closed: bool, frame: &Frame, z0: f64, z1: f64, tag: u32) -> Vec<CPolygon> {
    let n = pts.len();
    let segs = if closed { n } else { n.saturating_sub(1) };
    (0..segs)
        .filter_map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            sheet_quad([frame.to_world_h(a, z0), frame.to_world_h(b, z0), frame.to_world_h(b, z1), frame.to_world_h(a, z1)], tag)
        })
        .collect()
}

/// A sketch chain turned about the axis (point p, unit direction u) from angle a0 to a1.
#[allow(clippy::too_many_arguments)]
pub fn revolve_sheet(pts: &[V2], closed: bool, frame: &Frame, p: V3, u: V3, a0: f64, a1: f64, tag: u32) -> Vec<CPolygon> {
    let n = pts.len();
    let segs = if closed { n } else { n.saturating_sub(1) };
    let steps = (((a1 - a0).abs() / (std::f64::consts::TAU / 64.0)).ceil() as usize).max(2);
    let at = |q: V2, k: usize| rotate_point(frame.to_world(q), p, u, a0 + (a1 - a0) * k as f64 / steps as f64);
    let mut out = vec![];
    for i in 0..segs {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        for k in 0..steps {
            if let Some(q) = sheet_quad([at(a, k), at(b, k), at(b, k + 1), at(a, k + 1)], tag) {
                out.push(q);
            }
        }
    }
    out
}

/// The part of an open sheet on one side of a plane (keep_neg: below it); polygons are cut.
pub fn clip_sheet(polys: &[CPolygon], plane: &Frame, keep_neg: bool) -> Vec<CPolygon> {
    let n = if keep_neg { plane.z() } else { -plane.z() };
    let d = |p: V3| (p - plane.origin).dot(n);
    let mut out = vec![];
    for poly in polys {
        let m = poly.v.len();
        let mut kept: Vec<CVertex> = vec![];
        for i in 0..m {
            let (a, b) = (&poly.v[i], &poly.v[(i + 1) % m]);
            let (da, db) = (d(a.p), d(b.p));
            if da <= 0.0 {
                kept.push(*a);
            }
            if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
                let t = da / (da - db);
                kept.push(CVertex { p: a.p + (b.p - a.p) * t, n: a.n });
            }
        }
        if kept.len() >= 3 {
            if let Some(p) = CPolygon::new(kept, poly.tag) {
                out.push(p);
            }
        }
    }
    out
}

/// Section axes per trajectory segment for an oriented sweep (`SweepOrient` other than normal to
/// the trajectory), with the direction `dir`. Errors where the orientation is undefined.
pub fn sweep_orient_axes(path: &[V3], closed: bool, orient: SweepOrient, dir: V3) -> Result<(Vec<V3>, Vec<V3>), String> {
    let n = path.len();
    let s = if closed { n } else { n - 1 };
    let dir = safe_norm(dir, V3::Z);
    let (mut xs, mut ys) = (Vec::with_capacity(s), Vec::with_capacity(s));
    let start = Frame::from_normal(V3::ZERO, dir);
    for j in 0..s {
        let t = safe_norm(path[(j + 1) % n] - path[j], V3::Z);
        match orient {
            SweepOrient::ConstantNormal => {
                if t.dot(dir).abs() < 1e-6 {
                    return Err(format!("Konstante Normalenrichtung: das Leitkurvensegment {} verläuft senkrecht zur Richtung – der Querschnitt käme nicht voran.", j + 1));
                }
                xs.push(start.x);
                ys.push(start.y);
            }
            SweepOrient::NormalToProjection => {
                let p = t - dir * t.dot(dir);
                if p.length() < 1e-6 {
                    return Err(format!("Normal zu Projektion: das Leitkurvensegment {} verläuft parallel zur Richtung – seine Projektion ist ein Punkt.", j + 1));
                }
                let nn = p.normalize();
                xs.push(dir.cross(nn));
                ys.push(dir);
            }
            SweepOrient::NormalToTrajectory => unreachable!(),
        }
    }
    Ok((xs, ys))
}

/// Where `rail` crosses the plane through `o` with normal `nrm`: the crossing nearest `o`.
pub fn rail_crossing(rail: &[V3], o: V3, nrm: V3) -> Option<V3> {
    let mut best: Option<V3> = None;
    let mut take = |p: V3| {
        if best.map_or(true, |b| (p - o).length() < (b - o).length()) {
            best = Some(p);
        }
    };
    for w in rail.windows(2) {
        let (ha, hb) = ((w[0] - o).dot(nrm), (w[1] - o).dot(nrm));
        if ha * hb > 0.0 || (ha - hb).abs() < 1e-15 {
            if ha.abs() < 1e-12 {
                take(w[0]);
            }
            continue;
        }
        take(w[0] + (w[1] - w[0]) * (ha / (ha - hb)));
    }
    if let Some(&last) = rail.last() {
        if (last - o).dot(nrm).abs() < 1e-9 {
            take(last);
        }
    }
    best
}

/// The section frame turned in its plane so its x axis points at the X-trajectory `rail`.
pub fn x_traj_frame(f: &Frame, rail: &[V3]) -> Option<Frame> {
    let p = rail_crossing(rail, f.origin, f.z())?;
    let v = p - f.origin;
    let u = v - f.z() * v.dot(f.z());
    if u.length() < 1e-9 {
        return None;
    }
    let x = u.normalize();
    Some(Frame { origin: f.origin, x, y: f.z().cross(x) })
}

/// End cap planes (point, normal along travel) of an open sweep: normal to the trajectory, or
/// the oriented section planes at both ends.
fn sweep_cap_planes(path: &[V3], orient: SweepOrient, dir: Option<V3>, t0: V3, t1: V3) -> Vec<(V3, V3)> {
    let n = path.len();
    if orient == SweepOrient::NormalToTrajectory {
        return vec![(path[0], t0), (path[n - 1], t1)];
    }
    match sweep_orient_axes(path, false, orient, dir.unwrap_or(V3::Z)) {
        Ok((xs, ys)) => {
            let a = xs[0].cross(ys[0]);
            let b = xs[xs.len() - 1].cross(ys[ys.len() - 1]);
            vec![(path[0], a * a.dot(t0).signum()), (path[n - 1], b * b.dot(t1).signum())]
        }
        Err(_) => vec![(path[0], t0), (path[n - 1], t1)],
    }
}

/// The plane the section of a sweep is sketched on (at the start of the trajectory).
pub fn sweep_section_frame_oriented(path: &[V3], closed: bool, orient: SweepOrient, dir: Option<V3>) -> Result<Frame, String> {
    if orient == SweepOrient::NormalToTrajectory || path.len() < 2 {
        return Ok(sweep_section_frame(path));
    }
    let d = dir.ok_or("Für diese Schnittebenensteuerung eine Richtung wählen.")?;
    let (xs, ys) = sweep_orient_axes(path, closed, orient, d)?;
    Ok(Frame { origin: path[0], x: xs[0], y: ys[0] })
}

pub fn sweep_section_frame(path: &[V3]) -> Frame {
    let t = if path.len() >= 2 { safe_norm(path[1] - path[0], V3::Z) } else { V3::Z };
    Frame::from_normal(path.first().copied().unwrap_or(V3::ZERO), t)
}

/// Section planes of a rotational blend: the sketch plane turned about the centerline
/// `(ap, au)` of section 1 by the accumulated angles (degrees). Also returns the angles (radians).
pub fn rotational_blend_frames(base: &Frame, ap: V2, au: V2, angles: &[f64], flip: bool) -> (Vec<Frame>, Vec<f64>) {
    let (p, u) = (base.to_world(ap), base.dir_to_world(au));
    let mut frames = vec![*base];
    let mut rads = vec![0.0];
    let mut acc = 0.0;
    for a in angles {
        acc += a.to_radians() * if flip { -1.0 } else { 1.0 };
        let rot = |v: V3| rotate_vec(v, u, acc);
        frames.push(Frame { origin: p + rot(base.origin - p), x: rot(base.x), y: rot(base.y) });
        rads.push(acc);
    }
    (frames, rads)
}

/// Coordinate system frame (origin, X, Y) from offsets and X → Y → Z rotations (degrees).
pub fn csys_frame(o: V3, rx: f64, ry: f64, rz: f64) -> Frame {
    let r = |v: V3| rotate_vec(rotate_vec(rotate_vec(v, V3::X, rx.to_radians()), V3::Y, ry.to_radians()), V3::Z, rz.to_radians());
    Frame { origin: o, x: r(V3::X), y: r(V3::Y) }
}

/// Cylinder of a curved face for a cosmetic thread: (point on axis at the start, unit axis
/// direction pointing into the material, radius, length, internal).
pub fn thread_cylinder(t: &Topology, fi: usize, flip: bool) -> Option<(V3, V3, f64, f64, bool)> {
    let (p, d, r) = t.surface_axis(fi)?;
    let face = &t.faces[fi];
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut inward = 0.0;
    for &pi in &face.polys {
        for &v in &t.polys[pi] {
            let q = t.positions[v] - p;
            let a = q.dot(d);
            lo = lo.min(a);
            hi = hi.max(a);
        }
        let c = t.polys[pi].iter().map(|&v| t.positions[v]).sum::<V3>() / t.polys[pi].len() as f64 - p;
        inward += (c - d * c.dot(d)).dot(t.planes[pi].n);
    }
    if !(hi > lo) {
        return None;
    }
    let (start, dir) = if flip { (p + d * hi, -d) } else { (p + d * lo, d) };
    Some((start, dir, r, hi - lo, inward < 0.0))
}

/// Thread callout: "M10" for ISO coarse threads, otherwise "M10x1.25".
pub fn thread_label(major: f64, pitch: f64) -> String {
    match super::threads::ISO.iter().find(|t| (t.major - major).abs() < 1e-6) {
        Some(t) if (t.pitch - pitch).abs() < 1e-6 => t.name.to_string(),
        _ => format!("M{}x{}", fmt_num(major, 2), fmt_num(pitch, 2)),
    }
}

/// ISO coarse thread for a cylinder of diameter `dia`: the tap drill size for holes, the
/// major diameter for shafts.
pub fn thread_for_cylinder(dia: f64, internal: bool) -> (f64, f64) {
    let key = |t: &super::threads::ThreadSpec| if internal { t.tap } else { t.major };
    let best = super::threads::ISO.iter().min_by(|a, b| (key(a) - dia).abs().partial_cmp(&(key(b) - dia).abs()).unwrap());
    match best {
        Some(t) if (key(t) - dia).abs() <= dia * 0.08 => (t.major, t.pitch),
        _ => (if internal { dia / 0.85 } else { dia }, ((dia * 0.15).max(0.25) * 4.0).round() / 4.0),
    }
}

pub fn blend_frames(base: &Frame, offsets: &[f64], flip: bool) -> Vec<Frame> {
    let mut out = vec![*base];
    let mut acc = 0.0;
    for o in offsets {
        acc += o;
        out.push(base.offset(if flip { -acc } else { acc }));
    }
    out
}

/// Hole profile as (radius, depth) points.
/// Drill diameter of a hole (standard holes come from the thread tables).
pub fn hole_drill(d: &HoleDef, vars: &Vars) -> Result<f64, String> {
    if d.ty == HoleType::Standard {
        let spec = super::threads::find(d.standard, &d.size).ok_or(format!("Unbekannte Gewindegröße {}.", d.size))?;
        return Ok(super::threads::drill(spec, d.tapped, d.fit));
    }
    d.diameter.eval(vars)
}

/// Solve signed offsets to two reference planes in the placement plane.
/// A missing reference keeps the original local X or Y coordinate.
pub fn hole_position(frame: &Frame, x: f64, y: f64, references: [Option<Frame>; 2]) -> Result<V2, String> {
    let mut rows = [(1.0, 0.0, x), (0.0, 1.0, y)];
    for (i, reference) in references.into_iter().enumerate() {
        if let Some(reference) = reference {
            let normal = reference.z();
            rows[i] = (normal.dot(frame.x), normal.dot(frame.y), [x, y][i] + normal.dot(reference.origin - frame.origin));
        }
    }
    let [(a, b, c), (d, e, f)] = rows;
    let determinant = a * e - b * d;
    if determinant.abs() < 1e-8 {
        return Err("Die Versatzreferenzen müssen die Platzierungsebene in zwei unabhängigen Richtungen schneiden.".into());
    }
    Ok(V2::new((c * e - b * f) / determinant, (a * f - c * d) / determinant))
}

/// Creo's hole note ("Notiz"): size and depth of the hole, e.g. "⌀12.000 ↧ 30.130".
pub fn hole_note_text(d: &HoleDef, vars: &Vars) -> String {
    let num = |x: &Dim| format!("{:.3}", x.value(vars, 0.0));
    let depth = match d.depth_kind() {
        DepthType::ThroughAll => " DURCH ALLE".to_string(),
        DepthType::ToNext => " BIS NÄCHSTE".to_string(),
        DepthType::ToSelected => " BIS FLÄCHE".to_string(),
        _ => format!(" ↧ {}", num(&d.depth)),
    };
    if d.sketched {
        return format!("SKIZZIERTE BOHRUNG{}", if d.depth_kind() == DepthType::ThroughAll { depth } else { String::new() });
    }
    match d.ty {
        HoleType::Standard => match super::threads::find(d.standard, &d.size) {
            Some(s) if d.tapped => {
                let td = if d.through_all { String::new() } else { format!(" ↧ {}", num(&d.thread_depth)) };
                format!("{}{}\n⌀{:.3}{}", super::threads::callout(d.standard, s), td, hole_drill(d, vars).unwrap_or(0.0), depth)
            }
            _ => format!("⌀{:.3}{} ({} DL)", hole_drill(d, vars).unwrap_or(0.0), depth, d.size),
        },
        HoleType::Counterbore => format!("⌀{}{}\n⌴ ⌀{} ↧ {}", num(&d.diameter), depth, num(&d.cb_diameter), num(&d.cb_depth)),
        HoleType::Countersink => format!("⌀{}{}\n⌵ ⌀{} x {}°", num(&d.diameter), depth, num(&d.cs_diameter), num(&d.cs_angle)),
        HoleType::Simple => format!("⌀{}{}", num(&d.diameter), depth),
    }
}

pub fn hole_profile(d: &HoleDef, vars: &Vars, through: f64) -> Result<Vec<V2>, String> {
    let r = hole_drill(d, vars)? / 2.0;
    if r <= 0.0 {
        return Err("Der Bohrungsdurchmesser muss positiv sein.".into());
    }
    let depth = if d.through_all { through } else { d.depth.eval(vars)? };
    if depth <= 0.0 {
        return Err("Die Bohrungstiefe muss positiv sein.".into());
    }
    let eps = (r * 0.02).max(0.01);
    let tip = |depth: f64| if d.drill_tip && !d.through_all { V2::new(0.0, depth + r / 59f64.to_radians().tan()) } else { V2::new(0.0, depth) };
    Ok(match d.ty {
        HoleType::Simple | HoleType::Standard => vec![V2::new(0.0, -eps), V2::new(r, -eps), V2::new(r, depth), tip(depth)],
        HoleType::Counterbore => {
            let (cr, cd) = (d.cb_diameter.eval(vars)? / 2.0, d.cb_depth.eval(vars)?);
            if cr <= r {
                return Err("Der Senkungsdurchmesser muss größer als der Bohrungsdurchmesser sein.".into());
            }
            vec![V2::new(0.0, -eps), V2::new(cr, -eps), V2::new(cr, cd), V2::new(r, cd), V2::new(r, depth), tip(depth)]
        }
        HoleType::Countersink => {
            let sr = d.cs_diameter.eval(vars)? / 2.0;
            let half = (d.cs_angle.eval(vars)? / 2.0).to_radians();
            if sr <= r {
                return Err("Der Kegelsenkungsdurchmesser muss größer als der Bohrungsdurchmesser sein.".into());
            }
            let h = (sr - r) / half.tan();
            vec![V2::new(0.0, -eps), V2::new(sr + eps * half.tan(), -eps), V2::new(r, h), V2::new(r, depth), tip(depth)]
        }
    })
}

/// Profil Skizziert: the sketch's regions revolved once about its centreline. The centreline
/// becomes the hole axis and the top of the profile (the end the centreline points to) sits on
/// the placement plane, as in Creo.
pub fn sketched_hole_tool(s: &Sketch, base: V3, dir: V3, xdir: V3, tags: &mut TagAllocator, fid: u64) -> Result<Vec<CPolygon>, String> {
    let (ap, au0) = s.centerline_axis().ok_or("Im Bohrungsprofil eine Mittellinie als Bohrungsachse skizzieren.")?;
    let regions = s.profile_regions()?;
    if regions.is_empty() {
        return Err("Das Bohrungsprofil muss geschlossen sein.".into());
    }
    // the axis points up, out of the hole
    let au = if au0.y < 0.0 { -au0 } else { au0 };
    let mut side = 0.0;
    let mut top = f64::NEG_INFINITY;
    for r in &regions {
        for p in &r.outer.pts {
            let c = cross2(au, *p - ap);
            top = top.max((*p - ap).dot(au));
            if c.abs() < 1e-7 {
                continue;
            }
            if side == 0.0 {
                side = c;
            } else if side * c < 0.0 {
                return Err("Das Bohrungsprofil muss auf einer Seite der Mittellinie liegen.".into());
            }
        }
    }
    // sketch (x, y) -> world: au -> -dir, its normal -> xdir
    let perp = V2::new(au.y, -au.x);
    let ex = -dir * au.x + xdir * perp.x;
    let ey = -dir * au.y + xdir * perp.y;
    let anchor = ap + au * top;
    let frame = Frame { origin: base - ex * anchor.x - ey * anchor.y, x: ex, y: ey };
    Ok(builders::revolve(&regions, &frame, ap, au, 0.0, std::f64::consts::TAU, tags, fid))
}

/// Corners where edges of a round or chamfer meet: the shared end point and the indices (into
/// `chains`) of the chains ending there. Only corners with two or more chains are returned.
pub fn edge_corners(chains: &[EdgeChain], tol: f64) -> Vec<(V3, Vec<usize>)> {
    let mut out: Vec<(V3, Vec<usize>)> = vec![];
    for (i, c) in chains.iter().enumerate() {
        if c.closed || c.points.is_empty() {
            continue;
        }
        for p in [c.points[0], *c.points.last().unwrap()] {
            match out.iter_mut().find(|(q, _)| (*q - p).length() < tol) {
                Some((_, l)) => {
                    if !l.contains(&i) {
                        l.push(i)
                    }
                }
                None => out.push((p, vec![i])),
            }
        }
    }
    out.retain(|(_, l)| l.len() >= 2);
    out
}

/// The vertex blend for a corner `p` where the rounded chains `list` (of `done`: chain and its
/// constant circular radius) meet: the three faces' normals on the side the blend tool fills,
/// the radius of the round opposite each face and whether the corner is convex. None when the
/// corner is no three-round corner the blend handles (Standard leaves it as the rounds cut it);
/// with `sphere` (Kugelecke) that is an error, and so are unequal radii.
pub fn corner_blend(done: &[(EdgeChain, Option<f64>)], p: V3, list: &[usize], tol: f64, sphere: bool) -> Result<Option<([V3; 3], [f64; 3], bool)>, String> {
    let bad = || {
        if sphere {
            Err("Kugelecke: drei Kanten mit gleichem, konstantem Kreisradius müssen sich in der Ecke treffen.".to_string())
        } else {
            Ok(None)
        }
    };
    if list.len() != 3 || list.iter().any(|&i| done[i].1.is_none()) {
        return bad();
    }
    let convex = done[list[0]].0.convex;
    if list.iter().any(|&i| done[i].0.convex != convex) {
        return bad();
    }
    let mut normals: Vec<V3> = vec![];
    let mut pairs: Vec<(V3, V3, f64)> = vec![];
    for &i in list {
        let c = &done[i].0;
        let k = if (c.points[0] - p).length() < tol { 0 } else { c.points.len() - 1 };
        for n in [c.n_a[k], c.n_b[k]] {
            if !normals.iter().any(|m| m.dot(n) > 1.0 - 1e-4) {
                normals.push(n);
            }
        }
        pairs.push((c.n_a[k], c.n_b[k], done[i].1.unwrap()));
    }
    if normals.len() != 3 {
        return if sphere { Err("Kugelecke: in der Ecke müssen genau drei Flächen zusammenkommen.".into()) } else { Ok(None) };
    }
    // the round opposite face k runs between the other two
    let mut radii = [0.0; 3];
    for k in 0..3 {
        let (a, b) = (normals[(k + 1) % 3], normals[(k + 2) % 3]);
        let same = |x: V3, y: V3| x.dot(y) > 1.0 - 1e-4;
        match pairs.iter().find(|(x, y, _)| (same(*x, a) && same(*y, b)) || (same(*x, b) && same(*y, a))) {
            Some(q) => radii[k] = q.2,
            None => return bad(),
        }
    }
    if sphere && (radii.iter().any(|r| (r - radii[0]).abs() > 1e-6) || !convex) {
        return bad();
    }
    let s = if convex { 1.0 } else { -1.0 };
    Ok(Some(([normals[0] * s, normals[1] * s, normals[2] * s], radii, convex)))
}

/// The transition stored for a corner (Standard when none is).
pub fn transition_at(list: &[Transition], p: V3, tol: f64) -> TransitionKind {
    list.iter().find(|t| (t.point - p).length() < tol).map(|t| t.kind).unwrap_or_default()
}

/// Vollrundung: radius of the circle touching the face between two parallel edges and both side
/// faces; rounding both edges with it replaces the face by one round.
pub fn full_round_radius(c1: &EdgeChain, c2: &EdgeChain) -> Result<f64, String> {
    let err = || "Vollrundung: zwei parallele, gerade Kanten einer gemeinsamen Fläche wählen.".to_string();
    if !(c1.is_straight() && c2.is_straight()) || c1.points.len() < 2 || c2.points.len() < 2 {
        return Err(err());
    }
    let e = safe_norm(c1.points[1] - c1.points[0], V3::X);
    if safe_norm(c2.points[1] - c2.points[0], V3::X).cross(e).length() > 1e-3 {
        return Err(err());
    }
    let (p1, p2) = (c1.points[0], c2.points[0]);
    let (a1, b1, a2, b2) = (c1.n_a[0], c1.n_b[0], c2.n_a[0], c2.n_b[0]);
    // the face both edges border
    let same = |u: V3, v: V3| u.dot(v) > 1.0 - 1e-6;
    let (top, s1, s2) = if same(a1, a2) {
        (a1, b1, b2)
    } else if same(a1, b2) {
        (a1, b1, a2)
    } else if same(b1, a2) {
        (b1, a1, b2)
    } else if same(b1, b2) {
        (b1, a1, a2)
    } else {
        return Err(err());
    };
    // centre x and radius r: n.(x - p) = -r for the top and both sides, e.(x - p1) = 0
    let rows = [(top, top.dot(p1)), (s1, s1.dot(p1)), (s2, s2.dot(p2))];
    let mut m = [[0.0f64; 5]; 4];
    for (i, (n, w)) in rows.iter().enumerate() {
        m[i] = [n.x, n.y, n.z, 1.0, *w];
    }
    m[3] = [e.x, e.y, e.z, 0.0, e.dot(p1)];
    for col in 0..4 {
        let piv = (col..4).max_by(|&a, &b| m[a][col].abs().partial_cmp(&m[b][col].abs()).unwrap()).unwrap();
        if m[piv][col].abs() < 1e-9 {
            return Err(err());
        }
        m.swap(col, piv);
        for r in 0..4 {
            if r != col {
                let f = m[r][col] / m[col][col];
                for k in col..5 {
                    m[r][k] -= f * m[col][k];
                }
            }
        }
    }
    let r = m[3][4] / m[3][3];
    if !(r > 1e-6) {
        return Err(err());
    }
    Ok(r)
}

/// Closest distance from `p` to a polyline.
pub fn polyline_distance(p: V3, line: &[V3]) -> f64 {
    let mut best = f64::INFINITY;
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ab = b - a;
        let t = ((p - a).dot(ab) / ab.dot(ab).max(1e-18)).clamp(0.0, 1.0);
        best = best.min((a + ab * t - p).length());
    }
    if line.len() == 1 {
        best = (line[0] - p).length();
    }
    best
}

impl<'a> Regen<'a> {
    fn topo(&mut self) -> Arc<Topology> {
        if let Some(t) = &self.topo {
            return t.clone();
        }
        // faces of every body can be referenced
        let t = if self.bodies.len() > 1 {
            let mut all: Vec<CPolygon> = self.bodies.iter().enumerate().filter(|(i, _)| *i != self.cur).flat_map(|(_, b)| b.1.iter().cloned()).collect();
            all.extend(self.polys.iter().cloned());
            Arc::new(self.owned_topo(&all))
        } else {
            Arc::new(self.owned_topo(&self.polys))
        };
        self.topo = Some(t.clone());
        t
    }

    /// A topology that knows the owning feature of each surface tag, so references picked on
    /// it record their owners and stored references can be matched by owner.
    fn owned_topo(&self, polys: &[CPolygon]) -> Topology {
        let mut t = Topology::new(polys);
        t.owners = Arc::new(self.tags.owner.clone());
        t.keys = Arc::new(self.tags.key.clone());
        t
    }

    /// `f`'s kind with owners filled into its owner-less face and edge references, resolved on
    /// the current topology (see `anchor_references`), and how many were filled.
    fn anchor_kind(&mut self, f: &Feature) -> Option<(FeatureKind, usize)> {
        use serde_json::Value;
        let text = serde_json::to_string(&f.kind).ok()?;
        if !text.contains("\"normal\"") && !text.contains("\"n1\"") {
            return None;
        }
        let mut v: Value = serde_json::from_str(&text).ok()?;
        let t = self.topo();
        fn walk(v: &mut Value, t: &Topology, n: &mut usize) {
            match v {
                Value::Object(m) => {
                    if m.contains_key("point") && m.contains_key("normal") && !(m.contains_key("owner") && m.contains_key("key")) {
                        if let Ok(fr) = serde_json::from_value::<FaceRef>(Value::Object(m.clone())) {
                            let f = t.match_ref(&fr).filter(|&i| t.faces[i].planar).or_else(|| t.match_surface_ref(&fr));
                            let mut added = false;
                            if let (false, Some(o)) = (m.contains_key("owner"), f.and_then(|i| t.face_owner(i))) {
                                m.insert("owner".into(), Value::from(o));
                                added = true;
                            }
                            if let Some(k) = f.and_then(|i| t.face_key(i)) {
                                m.insert("key".into(), Value::from(k));
                                added = true;
                            }
                            *n += added as usize;
                        }
                        return;
                    }
                    if ["a", "m", "b", "n1", "n2", "closed"].iter().all(|k| m.contains_key(*k)) && !(m.contains_key("owners") && m.contains_key("keys")) {
                        if let Ok(er) = serde_json::from_value::<EdgeRef>(Value::Object(m.clone())) {
                            let c = t.match_chain(&er);
                            let mut added = false;
                            if let (false, Some(os)) = (m.contains_key("owners"), c.and_then(|c| t.chain_owners(c))) {
                                m.insert("owners".into(), serde_json::json!(os));
                                added = true;
                            }
                            if let Some(ks) = c.and_then(|c| t.chain_keys(c)) {
                                m.insert("keys".into(), serde_json::json!(ks));
                                added = true;
                            }
                            *n += added as usize;
                        }
                        return;
                    }
                    for x in m.values_mut() {
                        walk(x, t, n);
                    }
                }
                Value::Array(a) => a.iter_mut().for_each(|x| walk(x, t, n)),
                _ => {}
            }
        }
        let mut n = 0;
        walk(&mut v, &t, &mut n);
        if n == 0 {
            return None;
        }
        Some((serde_json::from_value(v).ok()?, n))
    }

    /// Stored face and edge references whose owning feature is no longer active (suppressed,
    /// deleted, failed or rolled back): the feature must fail with a clear message rather than
    /// bind to the nearest parallel face of another feature.
    fn missing_ref_owners(&self, f: &Feature) -> Result<(), String> {
        let owners = ref_owners(&f.kind);
        if owners.is_empty() {
            return Ok(());
        }
        let active: HashSet<u64> = self.tags.owner.values().copied().collect();
        for o in owners {
            if o == f.id || active.contains(&o) {
                continue;
            }
            let why = match self.data.feature(o) {
                None => "gelöscht wurde".to_string(),
                Some(p) if p.suppressed => format!("„{}“, das unterdrückt ist", p.name),
                Some(p) if self.res.errors.contains_key(&o) => format!("„{}“, das fehlgeschlagen ist", p.name),
                Some(p) if self.res.rolled_back.contains(&o) => format!("„{}“, das zurückgesetzt ist", p.name),
                // the owner exists and regenerated but made no faces now (e.g. it is later in
                // the model after a reorder): fall back to position and normal
                Some(_) => continue,
            };
            let what = if why == "gelöscht wurde" { format!("zu einem KE, das {why}") } else { format!("zu {why}") };
            return Err(format!("Referenz fehlt: eine gewählte Fläche oder Kante gehörte {what}. Referenz neu wählen oder das Eltern-KE zurückholen."));
        }
        Ok(())
    }

    fn set_polys(&mut self, p: Vec<CPolygon>) {
        self.polys = p;
        self.topo = None;
    }

    fn sync_out(&mut self) {
        self.bodies[self.cur].1 = std::mem::take(&mut self.polys);
        self.topo = None;
    }
    fn sync_in(&mut self) {
        self.polys = std::mem::take(&mut self.bodies[self.cur].1);
        self.topo = None;
    }
    fn switch_body(&mut self, i: usize) {
        if i != self.cur && i < self.bodies.len() {
            self.sync_out();
            self.cur = i;
            self.sync_in();
        }
    }
    fn body_index(&self, id: u64) -> Result<usize, String> {
        self.bodies.iter().position(|b| b.0 == id).ok_or("Der Körper fehlt oder ist unterdrückt.".into())
    }

    /// The polygons of the given quilt features, marking them consumed when `consume`.
    fn quilt_inputs(&mut self, ids: &[u64], consume: bool) -> Result<Vec<CPolygon>, String> {
        let mut out = vec![];
        for id in ids {
            let found: Vec<CPolygon> = self.quilts.iter().filter(|q| q.0 == *id).flat_map(|q| q.1.iter().cloned()).collect();
            if found.is_empty() {
                return Err("Eine gewählte Sammelfläche fehlt oder ist verbraucht.".into());
            }
            out.extend(found);
            if consume {
                self.consumed.insert(*id);
            }
        }
        if out.is_empty() {
            return Err("Eine Sammelfläche wählen.".into());
        }
        Ok(out)
    }

    /// The solid's polygons on the given faces.
    fn face_polys(&mut self, faces: &[FaceRef]) -> Result<Vec<CPolygon>, String> {
        let t = self.topo();
        let mut out = vec![];
        for f in faces {
            let i = t.match_ref(f).ok_or("Eine gewählte Fläche wurde nicht gefunden.")?;
            for &pi in &t.faces[i].polys {
                let pts: Vec<V3> = t.polys[pi].iter().map(|&k| t.positions[k]).collect();
                if let Some(mut p) = crate::model::surfaces::poly(&pts, t.tags[pi]) {
                    if p.plane.n.dot(t.faces[i].normal) < 0.0 {
                        p.flip();
                    }
                    out.push(p);
                }
            }
        }
        if out.is_empty() {
            return Err("Flächen wählen.".into());
        }
        Ok(out)
    }

    fn apply_surface(&mut self, d: &SurfaceDef, fid: u64) -> Result<(), String> {
        use crate::model::surfaces as sf;
        let tag = self.tags.next(fid);
        let sg = if d.flip { -1.0 } else { 1.0 };
        match d.op {
            SurfOp::Fill => {
                let frame = self.plane(&d.plane)?;
                let s = self.prepare(&d.sketch)?;
                let regions: Vec<(Vec<V2>, Vec<Vec<V2>>)> = s.profile_regions()?.into_iter().map(|r| (r.outer.pts, r.holes.into_iter().map(|h| h.pts).collect())).collect();
                let q = sf::fill(&regions, &frame, tag);
                if q.is_empty() {
                    return Err("Eine geschlossene Skizze zeichnen.".into());
                }
                self.quilts.push((fid, q));
            }
            SurfOp::Offset => {
                let src = if d.inputs.is_empty() { self.face_polys(&d.faces)? } else { self.quilt_inputs(&d.inputs, false)? };
                let q = sf::offset(&src, self.e(&d.distance)? * sg)
                    .into_iter()
                    .map(|mut p| {
                        p.tag = tag;
                        p
                    })
                    .collect();
                self.quilts.push((fid, q));
            }
            SurfOp::Thicken => {
                let src = self.quilt_inputs(&d.inputs, true)?;
                let t = self.e(&d.distance)?;
                if t <= 0.0 {
                    return Err("Die Dicke muss positiv sein.".into());
                }
                let solid = csg::orient_outward(
                    sf::thicken(&src, t * sg, None, tag)
                        .into_iter()
                        .map(|mut p| {
                            p.tag = tag;
                            p
                        })
                        .collect(),
                );
                self.apply_tool(solid, d.remove, fid)?;
            }
            SurfOp::Solidify => {
                let src = self.quilt_inputs(&d.inputs, true)?;
                if !sf::is_closed(&src) {
                    return Err("Die Sammelfläche ist nicht geschlossen — zuerst zusammenführen oder Aufdicken verwenden.".into());
                }
                let solid = csg::orient_outward(
                    src.into_iter()
                        .map(|mut p| {
                            p.tag = tag;
                            p
                        })
                        .collect(),
                );
                self.apply_tool(solid, d.remove, fid)?;
            }
            SurfOp::Merge => {
                if d.inputs.len() < 2 {
                    return Err("Zwei Sammelflächen wählen.".into());
                }
                let q = self.quilt_inputs(&d.inputs, true)?;
                self.quilts.push((fid, q));
            }
            SurfOp::Trim | SurfOp::Split => {
                let src = self.quilt_inputs(&d.inputs, true)?;
                let frame = self.plane(&d.plane)?;
                let (n, w) = (frame.z(), frame.z().dot(frame.origin));
                let keep = sf::clip(&src, n, w, !d.flip);
                if keep.is_empty() {
                    return Err("Die Ebene schneidet die Sammelfläche nicht.".into());
                }
                self.quilts.push((fid, keep));
                if d.op == SurfOp::Split {
                    self.quilts.push((fid, sf::clip(&src, n, w, d.flip)));
                }
            }
            SurfOp::Intersect => {
                let frame = self.plane(&d.plane)?;
                let src = if d.inputs.is_empty() { self.polys.clone() } else { self.quilt_inputs(&d.inputs, false)? };
                let segs = sf::section(&src, frame.z(), frame.z().dot(frame.origin));
                if segs.is_empty() {
                    return Err("Die Ebene schneidet die Geometrie nicht.".into());
                }
                self.res.curves.push(CurveInfo { feature: fid, polylines: segs });
            }
            SurfOp::Project => {
                use crate::sketch::sketch::SkKind;
                let frame = self.plane(&d.plane)?;
                let s = self.prepare(&d.sketch)?;
                let t = self.topo();
                let mut lines = vec![];
                for e in s.entities.iter().filter(|e| !matches!(e.kind, SkKind::Point | SkKind::Csys | SkKind::Text) && !e.construction) {
                    let pts: Vec<V3> = s
                        .sample(e, 64)
                        .iter()
                        .filter_map(|p| {
                            let w = frame.to_world(*p);
                            t.ray_first_hit(w, -frame.z(), 1e-6).map(|h| w - frame.z() * h).or_else(|| t.ray_first_hit(w, frame.z(), 1e-6).map(|h| w + frame.z() * h))
                        })
                        .collect();
                    if pts.len() >= 2 {
                        lines.push(pts);
                    }
                }
                if lines.is_empty() {
                    return Err("Die Skizze trifft beim Projizieren keine Fläche.".into());
                }
                self.res.curves.push(CurveInfo { feature: fid, polylines: lines });
            }
            SurfOp::Extend => {
                let src = self.quilt_inputs(&d.inputs, true)?;
                self.quilts.push((fid, sf::extend(&src, self.e(&d.distance)?, tag)));
            }
            SurfOp::Copy => {
                let q = self
                    .face_polys(&d.faces)?
                    .into_iter()
                    .map(|mut p| {
                        p.tag = tag;
                        p
                    })
                    .collect();
                self.quilts.push((fid, q));
            }
            SurfOp::Remove => {
                if self.polys.is_empty() {
                    return Err("Das Modell hat keine Flächen, die entfernt werden können.".into());
                }
                if d.faces.is_empty() {
                    return Err("Die zu entfernenden Flächen wählen.".into());
                }
                let t = self.owned_topo(&self.polys);
                let mut gone: HashSet<usize> = HashSet::new();
                for fr in &d.faces {
                    let i = t.match_surface(fr.point, fr.normal).or_else(|| t.match_ref(fr)).ok_or("Eine gewählte Fläche wurde nicht gefunden.")?;
                    gone.extend(t.faces[i].polys.iter().copied());
                }
                // openings that lie in a plane are capped (hole, pocket, boss); otherwise the
                // neighbouring planar faces are extended across the gap (round, chamfer)
                let new = match remove_faces(&t, &gone, tag) {
                    Ok(p) => p,
                    Err(cap_err) => {
                        let (plug, add) = extend_over(&t, &gone, tag).map_err(|e| if e.is_empty() { cap_err } else { e })?;
                        if add {
                            csg::union_local(&self.polys, &plug)
                        } else {
                            csg::subtract_local(&self.polys, &plug)
                        }
                    }
                };
                self.set_polys(new);
            }
            SurfOp::Replace => {
                let faces = self.face_polys(&d.faces)?;
                let target = self.quilt_inputs(&d.inputs, true)?;
                let (n, w) = (target[0].plane.n, target[0].plane.w);
                let nf = faces[0].plane.n;
                let c = faces.iter().map(|p| p.centroid()).fold(V3::ZERO, |a, b| a + b) / faces.len() as f64;
                let den = n.dot(nf);
                if den.abs() < 1e-6 {
                    return Err("Die Ersatzfläche ist zur Fläche parallel ausgerichtet.".into());
                }
                let dist = (w - n.dot(c)) / den;
                let prism = csg::orient_outward(
                    sf::thicken(&faces, 0.0, Some(nf * dist), tag)
                        .into_iter()
                        .map(|mut p| {
                            p.tag = tag;
                            p
                        })
                        .collect(),
                );
                self.apply_tool(prism, dist < 0.0, fid)?;
            }
            SurfOp::Boundary => {
                let mut curves = vec![];
                for id in &d.inputs {
                    for c in self.res.curves.iter().filter(|c| c.feature == *id) {
                        curves.extend(c.polylines.iter().filter(|l| l.len() >= 2).cloned());
                    }
                }
                if curves.len() < 2 {
                    return Err("Zwei oder vier Randkurven (Skizzen oder Kurven) wählen.".into());
                }
                curves.truncate(if curves.len() >= 4 { 4 } else { 2 });
                self.quilts.push((fid, sf::boundary_blend(&curves, tag)));
            }
            SurfOp::Style => {
                let frame = self.plane(&d.plane)?;
                self.quilts.push((fid, sf::style_patch(&frame, d.size[0], d.size[1], &d.heights, tag)));
            }
            SurfOp::Freestyle => {
                let frame = self.plane(&d.plane)?;
                self.quilts.push((fid, sf::freestyle(&frame, d.size, d.level, tag)));
            }
        }
        Ok(())
    }

    fn apply_body(&mut self, d: &BodyDef, fid: u64) -> Result<(), String> {
        self.sync_out();
        let r = (|| -> Result<(), String> {
            match d.op {
                BodyOp::New => self.bodies.push((fid, vec![])),
                BodyOp::Union | BodyOp::Subtract | BodyOp::Intersect => {
                    let (ti, oi) = (self.body_index(d.target)?, self.body_index(d.tool)?);
                    if ti == oi {
                        return Err("Zwei verschiedene Körper wählen.".into());
                    }
                    let (a, b) = (self.bodies[ti].1.clone(), std::mem::take(&mut self.bodies[oi].1));
                    if b.is_empty() {
                        return Err("Der zweite Körper ist leer.".into());
                    }
                    self.bodies[ti].1 = match d.op {
                        BodyOp::Union => csg::union(&a, &b),
                        BodyOp::Subtract => csg::subtract(&a, &b),
                        _ => csg::intersect(&a, &b),
                    };
                }
                BodyOp::Split => {
                    let ti = self.body_index(d.target)?;
                    let mut frame = self.plane(&d.plane)?;
                    if d.flip {
                        frame = Frame { origin: frame.origin, x: frame.x, y: -frame.y };
                    }
                    let body = self.bodies[ti].1.clone();
                    if body.is_empty() {
                        return Err("Der Körper ist leer.".into());
                    }
                    let big = csg::bbox(&body).diagonal() * 2.0 + 10.0;
                    let tag = self.tags.next(fid);
                    let hs = crate::model::surfaces::half_space(&frame, big, tag);
                    let (keep, cut) = (csg::subtract(&body, &hs), csg::intersect(&body, &hs));
                    if keep.is_empty() || cut.is_empty() {
                        return Err("Die Ebene teilt den Körper nicht.".into());
                    }
                    self.bodies[ti].1 = keep;
                    self.bodies.push((fid, cut));
                }
            }
            Ok(())
        })();
        self.sync_in();
        r
    }

    fn plane(&mut self, r: &Option<PlaneRef>) -> Result<Frame, String> {
        match r {
            None => Err("Die Platzierungsebene ist nicht definiert.".into()),
            Some(PlaneRef::Datum(id)) => self.planes.get(id).map(|p| p.frame).ok_or("Die Referenzbezugsebene fehlt oder ist fehlgeschlagen.".into()),
            Some(PlaneRef::Face(f)) => {
                let t = self.topo();
                t.match_ref(f).and_then(|i| t.face_frame(i)).ok_or("Die Referenzfläche wurde nicht gefunden.".into())
            }
        }
    }

    fn axis(&self, r: &AxisRef) -> Result<(V3, V3), String> {
        match r {
            AxisRef::WorldX => Ok((V3::ZERO, V3::X)),
            AxisRef::WorldY => Ok((V3::ZERO, V3::Y)),
            AxisRef::WorldZ => Ok((V3::ZERO, V3::Z)),
            AxisRef::Axis(id) => self.axes.get(id).map(|a| (a.point, a.dir)).ok_or("Die Referenzachse fehlt.".into()),
        }
    }

    /// "Bis zur nächsten": how far the section travels along the sketch normal (times `sg`)
    /// until every sampled section point has met the solid: the farthest of the first hits.
    fn to_next(&mut self, regions: &[crate::sketch::sketch::ProfileRegion], frame: &Frame, sg: f64) -> Option<f64> {
        let t = self.topo();
        let dir = frame.z() * sg;
        let mut best: Option<f64> = None;
        for r in regions {
            for l in std::iter::once(&r.outer).chain(r.holes.iter()) {
                let step = (l.pts.len() / 64).max(1);
                for p in l.pts.iter().step_by(step) {
                    if let Some(h) = t.ray_first_hit(frame.to_world(*p), dir, 1e-4) {
                        best = Some(best.map_or(h, |b: f64| b.max(h)));
                    }
                }
            }
        }
        best
    }

    /// Axis point, unit direction and radius of the cylinder (or the axis of the cone) a face
    /// reference names. The exact surface of the face's tag is used when the face's vertices
    /// still lie on it (patterns and mirrors move polygons); otherwise the axis is fitted to the
    /// facets and the radius is the mean distance of the face's vertices, which exact snapping
    /// puts on the true surface.
    fn cylinder(&mut self, fr: &FaceRef) -> Result<(V3, V3, f64), String> {
        use crate::kernel::brep::Surface;
        let t = self.topo();
        let f = t.match_surface_ref(fr).or_else(|| t.match_ref(fr)).ok_or("Die gewählte Fläche wurde nicht gefunden.")?;
        if t.faces[f].planar {
            return Err("Die Fläche ist eben, sie hat keine Achse.".into());
        }
        let verts: Vec<V3> = t.faces[f].polys.iter().flat_map(|&pi| t.polys[pi].iter().map(|&v| t.positions[v])).collect();
        let dist = |p: V3, a: V3, u: V3| (p - a - u * (p - a).dot(u)).length();
        match self.tags.exact.get(&t.face_tag(f)) {
            Some(Surface::Cylinder { o, z, r, .. }) if verts.iter().all(|p| (dist(*p, *o, *z) - r).abs() < 1e-6 * r.max(1.0)) => return Ok((*o, z.normalize(), *r)),
            Some(Surface::Cone { o, z, .. }) if t.surface_axis(f).is_some_and(|(_, u, _)| u.dot(z.normalize()).abs() > 1.0 - 1e-9) => {
                let u = z.normalize();
                return Ok((*o, u, verts.iter().map(|p| dist(*p, *o, u)).sum::<f64>() / verts.len().max(1) as f64));
            }
            _ => {}
        }
        let (a, u, _) = t.surface_axis(f).ok_or("Die Fläche hat keine Drehachse (kein Zylinder oder Kegel).")?;
        let r = verts.iter().map(|p| dist(*p, a, u)).sum::<f64>() / verts.len().max(1) as f64;
        Ok((a, u, r))
    }

    /// Where a datum point lies.
    fn point_position(&mut self, d: &DatumPointDef) -> Result<V3, String> {
        match d.kind {
            PointKind::Offset => {
                let local = d.coord.to_cartesian(self.e(&d.x)?, self.e(&d.y)?, self.e(&d.z)?);
                let fr = match d.csys {
                    None => return Ok(local),
                    Some(id) => self.res.csys.iter().find(|c| c.id == id).map(|c| c.frame).ok_or_else(|| match self.data.feature(id) {
                        Some(f) if f.suppressed => format!("Das Koordinatensystem „{}“ ist unterdrückt.", f.name),
                        Some(f) => format!("Das Koordinatensystem „{}“ fehlt oder ist fehlgeschlagen.", f.name),
                        None => "Das Referenz-Koordinatensystem wurde gelöscht.".to_string(),
                    })?,
                };
                Ok(fr.origin + fr.x * local.x + fr.y * local.y + fr.z() * local.z)
            }
            PointKind::OnEdge => {
                let er = d.edge.ok_or("Eine Kante wählen.")?;
                let v = self.e(&d.ratio)?;
                let t = self.topo();
                let c = t.match_chain(&er).ok_or("Die gewählte Kante wurde nicht gefunden.")?;
                let ch = &t.chains[c];
                point_on_chain(&ch.points, ch.closed, v, d.by_length, d.from_end)
            }
            PointKind::AxisPlane => {
                let (a, u) = self.axis(&d.axis.ok_or("Eine Achse wählen.")?)?;
                let fr = self.plane(&d.plane)?;
                let n = fr.z();
                let den = u.dot(n);
                if den.abs() < 1e-12 {
                    return Err("Die Achse ist parallel zur Ebene.".into());
                }
                Ok(a + u * ((fr.origin - a).dot(n) / den))
            }
        }
    }

    /// Position of a regenerated datum point.
    /// The pattern a reference pattern follows, with its built instances: the chosen one, or
    /// the earlier pattern that patterns a parent of the leader.
    fn followed_pattern(&self, d: &PatternDef, fid: u64) -> Result<(String, Vec<([u32; 2], Xform)>, u64), String> {
        let rid = match d.ref_pattern {
            Some(r) => r,
            None => {
                let leader = d.features.first().and_then(|s| self.data.feature(*s)).ok_or("Ein zu musterndes KE wählen.")?;
                let mut parents: Vec<u64> = leader.kind.references();
                parents.extend(ref_owners(&leader.kind));
                self.data
                    .features
                    .iter()
                    .take_while(|f| f.id != fid)
                    .filter(|f| !f.suppressed)
                    .find(|f| matches!(&f.kind, FeatureKind::Pattern(p) if p.features.iter().any(|s| parents.contains(s))))
                    .map(|f| f.id)
                    .ok_or("Referenzmuster: das Ausgangs-KE hängt an keinem gemusterten KE; ein Muster zum Folgen wählen.")?
            }
        };
        let name = self.data.feature(rid).map(|f| f.name.clone()).unwrap_or_else(|| rid.to_string());
        if self.data.index_of(rid) >= self.data.index_of(fid) {
            return Err(format!("Referenzmuster: „{}“ liegt im Modellbaum nach diesem Muster.", name));
        }
        if let Some(FeatureKind::Pattern(p)) = self.data.feature(rid).map(|f| &f.kind) {
            if p.kind == PatternKind::Dimension {
                return Err(format!("Referenzmuster: „{}“ ist ein Bemaßungsmuster; ihm kann nur über seine Maße gefolgt werden.", name));
            }
        }
        let followed = self.res.pattern_xforms.get(&rid).cloned().ok_or_else(|| format!("Referenzmuster: „{}“ ist kein regeneriertes Muster.", name))?;
        Ok((name, followed, rid))
    }

    /// For a reference pattern instance: the first face or edge reference with nothing on the
    /// part at its position ("Kante"/"Fläche"), None when all are there.
    fn missing_moved_ref(&mut self, kind: &FeatureKind) -> Option<&'static str> {
        let (faces, edges) = collect_refs(kind);
        let t = self.topo();
        let tol = (t.bbox.diagonal() * 1e-5).max(1e-6);
        for e in &edges {
            let on = (0..t.chains.len()).any(|i| {
                let c = &t.chains[i].points;
                polyline_distance(e.m, c) <= tol && polyline_distance(e.a, c) <= tol
            });
            if !on {
                return Some("Kante");
            }
        }
        for fr in &faces {
            // planar faces: the point lies on the face; curved faces: references keep the face's
            // centre (on the axis of a cylinder), so the moved centre must be a face's centre
            let on = (0..t.faces.len()).any(|f| {
                let face = &t.faces[f];
                if face.planar {
                    face.normal.dot(fr.normal) > 0.99 && t.distance_to_face(fr.point, f) <= tol
                } else {
                    // the instance may be tessellated differently from the leader: accept a
                    // curved face whose facets lie within a fraction of its own size (a hole
                    // elsewhere, or none, is far further away)
                    let mut bb = crate::kernel::math::BBox::default();
                    for &pi in &face.polys {
                        for &v in &t.polys[pi] {
                            bb.add(t.positions[v]);
                        }
                    }
                    (face.center - fr.point).length() <= tol * 10.0 || t.distance_to_face(fr.point, f) <= tol.max(0.35 * bb.diagonal())
                }
            });
            if !on {
return Some("Fläche");
            }
        }
        None
    }

    fn datum_point(&self, id: u64) -> Result<V3, String> {
        self.res.points.iter().find(|p| p.id == id).map(|p| p.p).ok_or_else(|| match self.data.feature(id) {
            Some(f) if f.suppressed => format!("Der Bezugspunkt „{}“ ist unterdrückt.", f.name),
            Some(f) => format!("Der Bezugspunkt „{}“ fehlt oder ist fehlgeschlagen.", f.name),
            None => "Ein gewählter Bezugspunkt wurde gelöscht.".to_string(),
        })
    }

    fn e(&self, d: &Dim) -> Result<f64, String> {
        d.eval(&self.vars)
    }

    fn through(&self, f: &Frame) -> f64 {
        let b = csg::bbox(&self.polys);
        if b.is_empty() {
            1000.0
        } else {
            2.0 * (b.diagonal() + (f.origin - b.center()).length()) + 10.0
        }
    }

    /// A variable section sweep (see `SweepDef::trajectories`): stations at the trajectory's
    /// vertices and at least 48 steps along it; the section is solved again at every station.
    fn variable_sweep(&mut self, d: &SweepDef, frame: &Frame, path: &[V3], closed: bool, sf: &Frame, odir: Option<V3>, fid: u64) -> Result<Vec<CPolygon>, String> {
        // extra trajectories in world coordinates
        let mut rails: Vec<Vec<V3>> = vec![];
        for (i, t) in d.trajectories.iter().enumerate() {
            let tp = self.prepare(t)?;
            let (pts, _) = tp.trajectory().map_err(|e| format!("Leitkurve {}: {}", i + 1, e))?;
            rails.push(pts.iter().map(|p| frame.to_world(*p)).collect());
        }
        // stations
        let n = path.len();
        let segs = if closed { n } else { n - 1 };
        let total: f64 = (0..segs).map(|j| (path[(j + 1) % n] - path[j]).length()).sum();
        if total <= 1e-9 {
            return Err("Die Leitkurve ist zu kurz.".into());
        }
        let step = total / 48.0;
        let mut st: Vec<V3> = vec![path[0]];
        let mut at: Vec<f64> = vec![0.0];
        let mut acc = 0.0;
        for j in 0..segs {
            let (a, b) = (path[j], path[(j + 1) % n]);
            let l = (b - a).length();
            let k = ((l / step).ceil() as usize).max(1);
            for i in 1..=k {
                if closed && j == segs - 1 && i == k {
                    break; // back at the start
                }
                st.push(a + (b - a) * (i as f64 / k as f64));
                at.push(acc + l * i as f64 / k as f64);
            }
            acc += l;
        }
        let mut rings = if d.orient == SweepOrient::NormalToTrajectory {
            builders::sweep_rings(&st, closed, sf)
        } else {
            let (xs, ys) = sweep_orient_axes(&st, closed, d.orient, odir.unwrap_or(V3::Z))?;
            builders::sweep_rings_framed(&st, closed, &xs, &ys)
        };
        // X-Leitkurve: turn every placement in its plane so the section x axis points at the
        // rail's crossing (the start frame `sf` already does)
        if let Some(xi) = d.x_traj {
            let rail = rails.get(xi).ok_or("Die X-Leitkurve gibt es nicht (zusätzliche Leitkurve wählen).")?.clone();
            let mut turned: Vec<Box<dyn Fn(V2) -> V3>> = Vec::with_capacity(rings.len());
            for (k, ring) in rings.into_iter().enumerate() {
                let o = ring(V2::ZERO);
                let (xd, yd) = (ring(V2::X) - o, ring(V2::Y) - o);
                let nrm = safe_norm(xd.cross(yd), V3::Z);
                let p = rail_crossing(&rail, o, nrm).ok_or_else(|| format!("X-Leitkurve reicht nicht bis zur Stelle {:.0} % der Hauptleitkurve.", at[k] / total * 100.0))?;
                let (g11, g12, g22) = (xd.dot(xd), xd.dot(yd), yd.dot(yd));
                let (r1, r2) = ((p - o).dot(xd), (p - o).dot(yd));
                let det = g11 * g22 - g12 * g12;
                let (a, b) = ((r1 * g22 - r2 * g12) / det, (r2 * g11 - r1 * g12) / det);
                if a.hypot(b) < 1e-9 {
                    return Err(format!("Die X-Leitkurve läuft bei {:.0} % durch die Hauptleitkurve – die Richtung ist dort unbestimmt.", at[k] / total * 100.0));
                }
                let (c, s) = (a / a.hypot(b), b / a.hypot(b));
                turned.push(Box::new(move |q: V2| ring(V2::new(c * q.x - s * q.y, s * q.x + c * q.y))));
            }
            rings = turned;
        }
        let mut sections: Vec<Vec<crate::sketch::sketch::ProfileRegion>> = Vec::with_capacity(st.len());
        for (k, ring) in rings.iter().enumerate() {
            let o = ring(V2::ZERO);
            let (xd, yd) = (ring(V2::X) - o, ring(V2::Y) - o);
            let nrm = safe_norm(xd.cross(yd), V3::Z);
            let mut vars = self.vars.clone();
            vars.insert("TRAJPAR".into(), at[k] / total);
            for (i, rail) in rails.iter().enumerate() {
                let best = rail_crossing(rail, o, nrm);
                let p = best.ok_or_else(|| format!("Leitkurve {} reicht nicht bis zur Stelle {:.0} % der Hauptleitkurve.", i + 1, at[k] / total * 100.0))?;
                // section coordinates: p − o = a·xd + b·yd
                let (g11, g12, g22) = (xd.dot(xd), xd.dot(yd), yd.dot(yd));
                let (r1, r2) = ((p - o).dot(xd), (p - o).dot(yd));
                let det = g11 * g22 - g12 * g12;
                let (a, b) = ((r1 * g22 - r2 * g12) / det, (r2 * g11 - r1 * g12) / det);
                vars.insert(format!("TRAJ{}_X", i + 1), a);
                vars.insert(format!("TRAJ{}_Y", i + 1), b);
            }
            let mut s = d.section.clone();
            if s.apply_expressions(&vars)? && !solver::solve(&mut s, None) {
                return Err(format!("Der Querschnitt lässt sich bei {:.0} % der Leitkurve nicht lösen.", at[k] / total * 100.0));
            }
            let regions = s.profile_regions()?;
            if let Some(first) = sections.first() {
                let shape = |r: &Vec<crate::sketch::sketch::ProfileRegion>| -> Vec<(usize, Vec<usize>)> { r.iter().map(|x| (x.outer.pts.len(), x.holes.iter().map(|h| h.pts.len()).collect())).collect() };
                if shape(first) != shape(&regions) {
                    return Err(format!("Der Querschnitt ändert bei {:.0} % der Leitkurve seine Gestalt (andere Zahl von Konturen oder Punkten).", at[k] / total * 100.0));
                }
            }
            sections.push(regions);
        }
        Ok(builders::loft_varying(&sections, &rings, closed, &mut self.tags, fid))
    }

    /// The tool of a Volumen-Spiralzug: the section turned about its own centerline (32 steps),
    /// as points in world space. The tool must be convex (the section together with its mirror
    /// image across the centerline is a convex polygon).
    fn volume_helix_tool(&self, sec: &Sketch, regions: &[crate::sketch::sketch::ProfileRegion], frame: &Frame) -> Result<Vec<V3>, String> {
        let (cp, cu) = sec.centerline_axis().ok_or("Volumen-Spiralzug: im Querschnitt eine Mittellinie als Werkzeugachse skizzieren.")?;
        if regions.len() != 1 || !regions[0].holes.is_empty() {
            return Err("Volumen-Spiralzug: der Querschnitt muss genau eine geschlossene Kontur ohne Löcher sein.".into());
        }
        let pts = &regions[0].outer.pts;
        let side: Vec<f64> = pts.iter().map(|p| cross2(cu, *p - cp)).collect();
        let size = pts.iter().map(|p| (*p - pts[0]).length()).fold(0.0, f64::max).max(1e-9);
        if side.iter().any(|s| *s > 1e-9 * size) && side.iter().any(|s| *s < -1e-9 * size) {
            return Err("Volumen-Spiralzug: der Querschnitt muss auf einer Seite der Werkzeugachse liegen.".into());
        }
        // convex tool: the section and its mirror image fill their convex hull
        let perp = perp_left(cu);
        let both: Vec<V2> = pts.iter().flat_map(|p| {
            let (a, r) = ((*p - cp).dot(cu), cross2(cu, *p - cp));
            [cp + cu * a + perp * r, cp + cu * a - perp * r]
        }).collect();
        let h: Vec<V2> = crate::kernel::hull::hull2(&both).into_iter().map(|i| both[i]).collect();
        let area = |q: &[V2]| -> f64 { (0..q.len()).map(|i| cross2(q[i], q[(i + 1) % q.len()])).sum::<f64>().abs() * 0.5 };
        if (area(&h) - 2.0 * area(pts)).abs() > 1e-9 * area(&h).max(1e-12) {
            return Err("Volumen-Spiralzug: das Werkzeug (Querschnitt um seine Mittellinie gedreht) muss konvex sein, z. B. eine Scheibe oder Kugel mit der Kontur an der Achse.".into());
        }
        let (n, dperp) = (frame.z(), frame.dir_to_world(perp));
        let mut out = vec![];
        for p in pts {
            let (a, r) = ((*p - cp).dot(cu), cross2(cu, *p - cp).abs());
            let c = frame.to_world(cp + cu * a);
            if r < 1e-12 * size {
                out.push(c);
                continue;
            }
            for k in 0..32 {
                let t = k as f64 / 32.0 * std::f64::consts::TAU;
                out.push(c + (dperp * t.cos() + n * t.sin()) * r);
            }
        }
        Ok(out)
    }

    fn prepare(&self, s: &Sketch) -> Result<Sketch, String> {
        let mut s = s.clone();
        if s.constraints.iter().any(|c| c.expr.as_ref().map(|e| !e.trim().is_empty()).unwrap_or(false)) && s.apply_expressions(&self.vars)? && !solver::solve(&mut s, None) {
            return Err("Die Skizze konnte mit den aktuellen Parameterwerten nicht gelöst werden.".into());
        }
        Ok(s)
    }

    /// Give copied geometry fresh surface tags owned by `fid` (one new tag per source tag).
    fn retag(&mut self, mut polys: Vec<CPolygon>, fid: u64) -> Vec<CPolygon> {
        let mut map: HashMap<u32, u32> = HashMap::new();
        for p in &mut polys {
            p.tag = *map.entry(p.tag).or_insert_with(|| self.tags.next(fid));
        }
        polys
    }

    /// `retag` for a copy moved by `x`: the copies keep their exact surfaces, moved along.
    fn retag_moved(&mut self, polys: Vec<CPolygon>, fid: u64, x: &crate::kernel::math::Xform) -> Vec<CPolygon> {
        let mask = (1u32 << crate::kernel::topology::BODY_SHIFT) - 1;
        let old: Vec<u32> = polys.iter().map(|p| p.tag).collect();
        let polys = self.retag(polys, fid);
        for (o, p) in old.iter().zip(&polys) {
            if self.tags.exact.contains_key(&(p.tag & mask)) {
                continue;
            }
            if let Some(s) = self.tags.exact.get(&(o & mask)).and_then(|s| s.transformed(x)) {
                self.tags.exact.insert(p.tag & mask, s);
            }
        }
        polys
    }

    fn add_axis(&mut self, feature: u64, k: u64, point: V3, dir: V3) {
        self.auto_axis += 1;
        let id = feature * 1000 + k;
        self.axes.insert(id, AxisInfo { id, name: format!("A_{}", self.auto_axis), point, dir: safe_norm(dir, V3::Z), feature });
    }

    fn apply_tool(&mut self, tool: Vec<CPolygon>, remove: bool, fid: u64) -> Result<(), String> {
        if tool.is_empty() {
            return Err("Das KE hat keine Geometrie erzeugt.".into());
        }
        let new = match self.exact_boolean(&tool, remove, fid) {
            Some(p) => {
                self.res.exact_booleans.push(fid);
                p
            }
            None => {
                self.tags.solid = None;
                if remove {
                    csg::subtract_local(&self.polys, &tool)
                } else {
                    csg::union_local(&self.polys, &tool)
                }
            }
        };
        self.res.tools.insert(fid, ToolBody { polys: tool, op: if remove { Op::Cut } else { Op::Add } });
        self.set_polys(new);
        Ok(())
    }

    /// The feature's tool combined with the solid on their exact bodies (`brep::boolean`),
    /// when both have one: the tool from the B-rep builders, the solid from the features before
    /// (each checked against its polygons by fingerprint). None falls back to the polygon kernel.
    /// `SW_NO_BREP_BOOL=1` switches it off; `SW_BREP_CHECK=1` compares every result's volume
    /// with the polygon kernel's.
    fn exact_boolean(&mut self, tool: &[CPolygon], remove: bool, fid: u64) -> Option<Vec<CPolygon>> {
        use crate::kernel::brep::boolean::{boolean, BoolOp};
        use crate::kernel::builders::fingerprint;
        if std::env::var_os("SW_NO_BREP_BOOL").is_some() {
            return None;
        }
        let t = self.tags.last_tool.clone().filter(|t| t.0 == fingerprint(tool))?;
        self.tags.tool_bodies.insert(fid, t.clone());
        let body = if self.polys.is_empty() {
            if remove {
                return None;
            }
            t.1.clone()
        } else {
            let s = self.tags.solid.clone().filter(|s| s.0 == fingerprint(&self.polys))?;
            boolean(&s.1, &t.1, if remove { BoolOp::Subtract } else { BoolOp::Union }).ok()?
        };
        let polys = builders::solid_polygons(&self.tags, &body);
        let vol = csg::signed_volume(&polys);
        if polys.is_empty() || !(vol > 0.0) {
            return None;
        }
        if std::env::var_os("SW_BREP_CHECK").is_some() && !self.polys.is_empty() {
            let exact = crate::kernel::brep::query::volume(&body);
            assert!((exact - vol).abs() <= 0.02 * exact, "B-rep body volume {exact} vs its tessellation {vol}");
            let reference = if remove { csg::subtract_local(&self.polys, tool) } else { csg::union_local(&self.polys, tool) };
            let vr = csg::signed_volume(&reference);
            assert!((vr - vol).abs() <= 0.01 * vr.abs().max(vol), "B-rep boolean volume {vol} vs polygon kernel {vr}");
        }
        self.tags.solid = Some(std::sync::Arc::new((crate::kernel::builders::fingerprint(&polys), body)));
        Some(polys)
    }

    /// A new tag, owned by the shell `fid`, for the face offset from the one tagged `base`.
    fn offset_tag(&mut self, base: u32, fid: u64) -> u32 {
        let owner = self.tags.owner.get(&base).copied().unwrap_or(0);
        let src = self.tags.key.get(&base).copied().unwrap_or(base as u64);
        self.tags.next_keyed(fid, crate::kernel::builders::key_hash(crate::kernel::builders::KEY_SHELL, &[owner, src]))
    }

    /// The faces a shell offsets get tags of their own, owned by the shell, each keyed by the
    /// face it was offset from (`KEY_SHELL`), so a reference to an inner wall is not taken for
    /// the outer face it came from and goes missing with the shell.
    fn retag_offset(&mut self, polys: &mut [CPolygon], fid: u64) {
        let mask = (1u32 << crate::kernel::topology::BODY_SHIFT) - 1;
        let mut map: HashMap<u32, u32> = HashMap::new();
        for p in polys.iter_mut() {
            let old = p.tag;
            let new = match map.get(&old) {
                Some(t) => *t,
                None => {
                    let t = self.offset_tag(old & mask, fid) | (old & !mask);
                    map.insert(old, t);
                    t
                }
            };
            p.tag = new;
        }
    }

    /// The topology face each face of the exact body belongs to: the one with its tag its inner
    /// point lies on. None when one is not found (body and polygons do not belong together).
    fn exact_face_map(&self, t: &Topology, body: &crate::kernel::brep::Body) -> Option<Vec<usize>> {
        let mask = (1u32 << crate::kernel::topology::BODY_SHIFT) - 1;
        let mut by_tag: HashMap<u32, Vec<usize>> = HashMap::new();
        for f in 0..t.faces.len() {
            by_tag.entry(t.face_tag(f) & mask).or_default().push(f);
        }
        body.faces
            .iter()
            .map(|face| {
                let p = face.surface.eval(face.hint.x, face.hint.y);
                let n = face.surface.normal(face.hint.x, face.hint.y) * if face.sense { 1.0 } else { -1.0 };
                let fits = |f: &&usize| t.faces[**f].planar == face.surface.is_planar() && (!t.faces[**f].planar || t.faces[**f].normal.dot(n) > 1.0 - 1e-9);
                let c: Vec<usize> = by_tag.get(&(face.tag & mask))?.iter().filter(fits).copied().collect();
                match c.as_slice() {
                    [one] => Some(*one),
                    _ => c.into_iter().min_by(|&a, &b| t.distance_to_face(p, a).total_cmp(&t.distance_to_face(p, b))),
                }
            })
            .collect()
    }

    /// The solid's exact body, when the polygons still are its tessellation.
    fn exact_solid(&self) -> Option<Arc<(u64, crate::kernel::brep::Body)>> {
        if std::env::var_os("SW_NO_BREP_BOOL").is_some() {
            return None;
        }
        self.tags.solid.clone().filter(|s| s.0 == crate::kernel::builders::fingerprint(&self.polys))
    }

    /// Makes `body` the solid and returns its polygons (None, changing nothing, when it does not
    /// tessellate to a solid).
    fn take_exact(&mut self, body: crate::kernel::brep::Body) -> Option<Vec<CPolygon>> {
        let polys = builders::solid_polygons(&self.tags, &body);
        let vol = csg::signed_volume(&polys);
        if polys.is_empty() || !(vol > 0.0) {
            return None;
        }
        if std::env::var_os("SW_BREP_CHECK").is_some() {
            let exact = crate::kernel::brep::query::volume(&body);
            assert!((exact - vol).abs() <= 0.02 * exact, "B-rep body volume {exact} vs its tessellation {vol}");
        }
        for f in &body.faces {
            self.tags.exact.insert(f.tag, f.surface.clone());
        }
        self.tags.solid = Some(Arc::new((crate::kernel::builders::fingerprint(&polys), body)));
        Some(polys)
    }

    /// An imported exact body as the feature's tool: its polygons, one tag per face of the file.
    /// None (the triangles are used) when it does not make a solid.
    fn imported_solid(&mut self, body: &crate::kernel::brep::Body, fid: u64) -> Option<Vec<CPolygon>> {
        if std::env::var_os("SW_NO_BREP").is_some() || body.validate().is_err() {
            return None;
        }
        let mut body = body.clone();
        let mut tag: BTreeMap<u32, u32> = body.faces.iter().map(|f| (f.tag, 0)).collect();
        tag.values_mut().for_each(|t| *t = self.tags.next(fid));
        for f in &mut body.faces {
            f.tag = tag[&f.tag];
            self.tags.exact.insert(f.tag, f.surface.clone());
        }
        let polys = csg::orient_outward(crate::kernel::brep::tess::tessellate(&body, &Default::default()));
        if polys.is_empty() || !(csg::signed_volume(&polys) > 0.0) {
            return None;
        }
        self.tags.last_tool = Some(Arc::new((crate::kernel::builders::fingerprint(&polys), body)));
        Some(polys)
    }

    /// The solid shelled on its exact body (`brep::offset::shell`): `wall` gives each topology
    /// face's thickness, None opens it. Returns the new solid's polygons and the cut tool's.
    /// None when there is no exact body or it cannot be offset; the caller shells the polygons.
    fn exact_shell(&mut self, t: &Topology, wall: &dyn Fn(usize) -> Option<f64>, outward: bool, fid: u64) -> Option<(Vec<CPolygon>, Vec<CPolygon>)> {
        let s = self.exact_solid()?;
        let walls: Vec<Option<f64>> = self.exact_face_map(t, &s.1)?.into_iter().map(wall).collect();
        let tags = self.tags.clone();
        let mut new_tag: HashMap<u32, u32> = HashMap::new();
        let made = crate::kernel::brep::offset::shell(&s.1, &walls, outward, &mut |old| *new_tag.entry(old).or_insert_with(|| self.offset_tag(old, fid)));
        let done = made.ok().and_then(|r| {
            let tool = csg::orient_outward(crate::kernel::brep::tess::tessellate(&r.tool, &Default::default()));
            let polys = self.take_exact(r.body)?;
            self.tags.tool_bodies.insert(fid, Arc::new((crate::kernel::builders::fingerprint(&tool), r.tool)));
            Some((polys, tool))
        });
        if done.is_none() {
            self.tags = tags;
        }
        done
    }

    /// The solid with planar faces tilted onto new planes (topology face → outward normal and
    /// offset) on its exact body. None when there is none or the faces do not meet any more.
    fn exact_draft(&mut self, t: &Topology, planes: &HashMap<usize, (V3, f64)>) -> Option<Vec<CPolygon>> {
        let s = self.exact_solid()?;
        let tilted: HashMap<usize, (V3, f64)> = self.exact_face_map(t, &s.1)?.into_iter().enumerate().filter_map(|(b, f)| planes.get(&f).map(|p| (b, *p))).collect();
        let body = crate::kernel::brep::offset::tilt_faces(&s.1, &tilted).ok()?;
        self.take_exact(body)
    }

    /// Chamfers and constant rounds on the exact solid: each edge's section swept as an exact
    /// tool (`brep::blend`), cut away (convex edge) or added (concave edge) by `brep::boolean`.
    /// None when the solid has no exact body, an edge is neither straight between planes nor
    /// circular between surfaces about its axis, or a boolean refuses; the caller keeps the
    /// polygon result `reference` then. `SW_BREP_CHECK=1` compares the volumes.
    fn exact_edge_tools(&mut self, t: &Topology, items: &[(EdgeChain, crate::kernel::brep::blend::EdgeSection, [f64; 2])], reference: &[CPolygon], fine: bool, fid: u64) -> Option<Vec<CPolygon>> {
        use crate::kernel::brep::blend::{edge_tool, EdgeFaces};
        use crate::kernel::brep::boolean::{boolean, BoolOp};
        use crate::kernel::builders::fingerprint;
        if std::env::var_os("SW_NO_BREP_BOOL").is_some() || items.is_empty() {
            return None;
        }
        let mut body = self.tags.solid.clone().filter(|s| s.0 == fingerprint(&self.polys))?.1.clone();
        let tol = (t.bbox.diagonal() * 1e-7).max(1e-9);
        let mask = (1u32 << crate::kernel::topology::BODY_SHIFT) - 1;
        let mut tags = self.tags.clone();
        let before = tags.counter;
        // rounded edges that meet are cut with one tool for them and their corners
        let (single, nets) = meeting_rounds(items, tol);
        for net in &nets {
            body = exact_round_net(t, net, body, tol, &mut tags, fid)?;
        }
        for (c, section, reach) in single {
            let sa = tags.exact.get(&(t.face_tag(c.face_a) & mask))?.clone();
            let sb = tags.exact.get(&(t.face_tag(c.face_b) & mask))?.clone();
            let path = edge_path(c, &sa, &sb, tol)?;
            let faces = EdgeFaces { n1: c.n_a[0], n2: c.n_b[0], f1: c.f_a[0], f2: c.f_b[0], convex: c.convex };
            let k0 = tags.counter;
            let tool = edge_tool(path, faces, *section, *reach, &mut tags, fid)?;
            let family = if matches!(section, crate::kernel::brep::blend::EdgeSection::Round { .. }) { crate::kernel::builders::KEY_ROUND } else { crate::kernel::builders::KEY_CHAMFER };
            if let Some(k) = edge_gen_key(t, c, family) {
                tags.key_since(k0, k);
            }
            for f in &tool.faces {
                tags.exact.insert(f.tag, f.surface.clone());
            }
            body = boolean(&body, &tool, if c.convex { BoolOp::Subtract } else { BoolOp::Union }).ok()?;
        }
        if fine {
            let new: Vec<u32> = body.faces.iter().filter(|f| f.tag > before && !f.surface.is_planar()).map(|f| f.tag).collect();
            tags.fine.extend(new);
        }
        let polys = builders::solid_polygons(&tags, &body);
        let vol = csg::signed_volume(&polys);
        if polys.is_empty() || !(vol > 0.0) {
            return None;
        }
        if std::env::var_os("SW_BREP_CHECK").is_some() {
            let vr = csg::signed_volume(reference);
            // the polygon tools are faceted: allow their chord error
            assert!((vr - vol).abs() <= 0.01 * vr.abs().max(vol), "B-rep edge tool volume {vol} vs polygon kernel {vr}");
        }
        tags.solid = Some(Arc::new((fingerprint(&polys), body)));
        self.tags = tags;
        Some(polys)
    }

    /// The whole solid united with its mirror image on the exact bodies (a mirror without
    /// chosen features). The copy keeps the solid's tags, as its polygons do.
    fn exact_mirror_solid(&mut self, x: &Xform) -> Option<Vec<CPolygon>> {
        use crate::kernel::brep::boolean::{boolean, BoolOp};
        use crate::kernel::builders::fingerprint;
        if std::env::var_os("SW_NO_BREP_BOOL").is_some() {
            return None;
        }
        let body = self.tags.solid.clone().filter(|s| s.0 == fingerprint(&self.polys))?.1.clone();
        let m = moved_body(&body, x)?;
        let body = boolean(&body, &m, BoolOp::Union).ok()?;
        let polys = builders::solid_polygons(&self.tags, &body);
        let vol = csg::signed_volume(&polys);
        if polys.is_empty() || !(vol > 0.0) {
            return None;
        }
        if std::env::var_os("SW_BREP_CHECK").is_some() {
            let copy: Vec<CPolygon> = self.polys.iter().map(|p| p.transformed(x)).collect();
            let vr = csg::signed_volume(&csg::union(&self.polys, &copy));
            assert!((vr - vol).abs() <= 0.01 * vr.abs().max(vol), "B-rep mirror volume {vol} vs polygon kernel {vr}");
        }
        self.tags.solid = Some(std::sync::Arc::new((fingerprint(&polys), body)));
        Some(polys)
    }

    /// A pattern's instances combined with the solid on the exact bodies: each source's tool
    /// body moved and retagged like its polygons. None when the solid or a source has no
    /// exact body, a motion is not rigid, or a boolean fails.
    fn exact_pattern(&mut self, instances: &[(u64, Xform, HashMap<u32, u32>, Vec<CPolygon>, Op)]) -> Option<Vec<CPolygon>> {
        use crate::kernel::brep::boolean::{boolean, BoolOp};
        use crate::kernel::builders::fingerprint;
        if std::env::var_os("SW_NO_BREP_BOOL").is_some() || instances.is_empty() {
            return None;
        }
        let mut body = self.tags.solid.clone().filter(|s| s.0 == fingerprint(&self.polys))?.1.clone();
        // each instance's body and box (its polygons' box, padded for the sag of curved faces)
        let mut moved: Vec<(crate::kernel::brep::Body, crate::kernel::math::BBox, Op)> = vec![];
        for (src, x, map, copy, op) in instances {
            let tb = self.tags.tool_bodies.get(src)?;
            let mut m = moved_body(&tb.1, x)?;
            for f in &mut m.faces {
                f.tag = *map.get(&f.tag)?;
            }
            let mut bb = crate::kernel::math::BBox::default();
            copy.iter().flat_map(|p| &p.v).for_each(|v| bb.add(v.p));
            // chords sag by at most r·(1 − cos(step/2)) with r below the diagonal
            let step = crate::kernel::brep::geom::TessOptions::default().max_angle;
            let pad = (1.0 - (step / 2.0).cos()).max(1e-3) * 1.5 * (bb.max - bb.min).length() + 1e-6;
            bb.min -= V3::splat(pad);
            bb.max += V3::splat(pad);
            moved.push((m, bb, *op));
        }
        // runs of instances with the same operation whose boxes are apart go in one boolean:
        // the solid is prepared once instead of once per instance
        let mut i = 0;
        while i < moved.len() {
            let op = moved[i].2;
            let mut tool = moved[i].0.clone();
            let mut taken = vec![moved[i].1];
            let mut j = i + 1;
            while j < moved.len() && moved[j].2 == op && !taken.iter().any(|b| b.intersects(&moved[j].1, 1e-6)) {
                tool.append(&moved[j].0);
                taken.push(moved[j].1);
                j += 1;
            }
            body = boolean(&body, &tool, if op == Op::Cut { BoolOp::Subtract } else { BoolOp::Union }).ok()?;
            i = j;
        }
        let polys = builders::solid_polygons(&self.tags, &body);
        let vol = csg::signed_volume(&polys);
        if polys.is_empty() || !(vol > 0.0) {
            return None;
        }
        if std::env::var_os("SW_BREP_CHECK").is_some() {
            let mut reference = self.polys.clone();
            for (_, _, _, copy, op) in instances {
                reference = if *op == Op::Cut { csg::subtract_local(&reference, copy) } else { csg::union_local(&reference, copy) };
            }
            let vr = csg::signed_volume(&reference);
            assert!((vr - vol).abs() <= 0.01 * vr.abs().max(vol), "B-rep pattern volume {vol} vs polygon kernel {vr}");
        }
        self.tags.solid = Some(std::sync::Arc::new((fingerprint(&polys), body)));
        Some(polys)
    }

    /// Keeps a feature's geometry as a Sammelfläche: without the end caps (the polygons lying
    /// in one of the `caps` planes) unless `capped`.
    fn apply_quilt(&mut self, tool: Vec<CPolygon>, caps: &[(V3, V3)], capped: bool, fid: u64) -> Result<(), String> {
        if tool.is_empty() {
            return Err("Das KE hat keine Geometrie erzeugt.".into());
        }
        let q = if capped { tool } else { strip_caps(tool, caps) };
        if q.is_empty() {
            return Err("Die Fläche besteht nur aus Abschlussflächen.".into());
        }
        self.quilts.push((fid, q));
        Ok(())
    }

    fn add_curves(&mut self, s: &Sketch, f: &Frame, fid: u64) {
        use crate::sketch::sketch::SkKind;
        let mut lines: Vec<Vec<V3>> = vec![];
        for e in s.entities.iter().filter(|e| !matches!(e.kind, SkKind::Point | SkKind::Csys)) {
            if e.kind == SkKind::Text {
                for mut l in s.text_loops(e) {
                    if let Some(p) = l.first().copied() {
                        l.push(p);
                    }
                    lines.push(l.iter().map(|p| f.to_world(*p)).collect());
                }
            } else {
                lines.push(s.sample(e, 64).iter().map(|p| f.to_world(*p)).collect());
            }
        }
        self.res.curves.push(CurveInfo { feature: fid, polylines: lines });
    }

    fn apply(&mut self, f: &Feature) -> Result<(), String> {
        let fid = f.id;
        let placement = match &f.kind {
            FeatureKind::Hole(d) => d.plane,
            k => k.sketch_plane(),
        };
        if placement.is_some() {
            if let Ok(fr) = self.plane(&placement) {
                self.res.frames.insert(fid, fr);
            }
        }
        match &f.kind {
            FeatureKind::DatumPlane(d) => {
                let frame = match d.kind {
                    PlaneKind::Front => Frame { origin: V3::ZERO, x: V3::X, y: V3::Y },
                    PlaneKind::Top => Frame { origin: V3::ZERO, x: V3::X, y: -V3::Z },
                    PlaneKind::Right => Frame { origin: V3::ZERO, x: -V3::Z, y: V3::Y },
                    PlaneKind::Offset => {
                        let base = self.plane(&d.reference)?;
                        let o = self.e(&d.offset)?;
                        base.offset(if d.flip { -o } else { o })
                    }
                    PlaneKind::Angle => {
                        let base = self.plane(&d.reference)?;
                        let ax = d.axis.ok_or("Eine Achse für die geneigte Ebene wählen.")?;
                        let (a, u) = self.axis(&ax)?;
                        let n0 = safe_norm(base.z() - u * base.z().dot(u), base.z());
                        let ang = self.e(&d.angle)? * if d.flip { -1.0 } else { 1.0 };
                        Frame::plane_through(a, rotate_vec(n0, u, ang.to_radians()))
                    }
                    PlaneKind::Midplane => {
                        let f1 = self.plane(&d.reference)?;
                        let f2 = self.plane(&d.reference2).map_err(|_| "Die zweite Referenz der Mittelebene wählen.".to_string())?;
                        midplane(&f1, &f2, d.flip)?
                    }
                    PlaneKind::ThreePoints => {
                        if d.points.len() != 3 {
                            return Err("Drei Bezugspunkte wählen.".into());
                        }
                        let p: Vec<V3> = d.points.iter().map(|id| self.datum_point(*id)).collect::<Result<_, _>>()?;
                        let n = (p[1] - p[0]).cross(p[2] - p[0]);
                        let scale = ((p[1] - p[0]).length() * (p[2] - p[0]).length()).max(1e-30);
                        if n.length() / scale < 1e-9 {
                            return Err("Die drei Bezugspunkte liegen auf einer Geraden.".into());
                        }
                        Frame::plane_through(p[0], if d.flip { -n } else { n })
                    }
                    PlaneKind::NormalToAxis => {
                        let ax = d.axis.ok_or("Eine Achse wählen, zu der die Ebene normal steht.")?;
                        let (a, u) = self.axis(&ax)?;
                        let p = match d.points.first() {
                            Some(id) => self.datum_point(*id)?,
                            None => a,
                        };
                        Frame::plane_through(p, if d.flip { -u } else { u })
                    }
                    PlaneKind::Tangent => {
                        let fr = d.face.ok_or("Eine Zylinderfläche wählen.")?;
                        let (a, u, r) = self.cylinder(&fr)?;
                        let base = self.plane(&d.reference).map_err(|_| "Eine Ebene wählen, zu der die Tangentialebene parallel ist.".to_string())?;
                        let n0 = base.z();
                        if n0.dot(u).abs() > 1e-6 {
                            return Err("Die Referenzebene muss parallel zur Zylinderachse liegen.".into());
                        }
                        let n = if d.flip { -n0 } else { n0 };
                        Frame::plane_through(a + n * r, n)
                    }
                    PlaneKind::ParallelThroughPoint => {
                        let base = self.plane(&d.reference)?;
                        let id = d.points.first().ok_or("Einen Bezugspunkt wählen, durch den die Ebene geht.")?;
                        let p = self.datum_point(*id)?;
                        // same in-plane axes as the reference (x reversed when flipped, so the
                        // normal turns over), origin moved along the normal to the point
                        Frame { origin: base.origin + base.z() * (p - base.origin).dot(base.z()), x: if d.flip { -base.x } else { base.x }, y: base.y }
                    }
                };
                self.planes.insert(fid, PlaneInfo { id: fid, name: f.name.clone(), frame, size: 0.0 });
            }
            FeatureKind::DatumAxis(d) => {
                let (p, dir) = match d.kind {
                    AxisKind::TwoPlanes => {
                        let (f1, f2) = (self.plane(&d.p1)?, self.plane(&d.p2)?);
                        let (n1, n2) = (f1.z(), f2.z());
                        let dd = n1.cross(n2);
                        if dd.length() < 1e-6 {
                            return Err("Die gewählten Ebenen sind parallel.".into());
                        }
                        let (w1, w2) = (n1.dot(f1.origin), n2.dot(f2.origin));
                        ((w1 * n2.cross(dd) + w2 * dd.cross(n1)) / dd.dot(dd), dd.normalize())
                    }
                    AxisKind::World => (V3::ZERO, [V3::X, V3::Y, V3::Z][d.world.min(2) as usize]),
                    AxisKind::TwoPoints => {
                        if d.points.len() != 2 {
                            return Err("Zwei Bezugspunkte wählen.".into());
                        }
                        let (a, b) = (self.datum_point(d.points[0])?, self.datum_point(d.points[1])?);
                        if (b - a).length() < 1e-9 {
                            return Err("Die beiden Bezugspunkte fallen zusammen.".into());
                        }
                        (a, (b - a).normalize())
                    }
                    AxisKind::Edge => {
                        let er = d.edge.ok_or("Eine gerade oder kreisförmige Kante wählen.")?;
                        let t = self.topo();
                        let c = t.match_chain(&er).ok_or("Die gewählte Kante wurde nicht gefunden.")?;
                        match chain_shape(&t.chains[c].points, t.chains[c].closed) {
                            ChainShape::Line(a, b) => (a, (b - a).normalize()),
                            ChainShape::Circle { center, normal, .. } => (center, normal),
                            ChainShape::Other => return Err("Die Kante ist weder gerade noch kreisförmig.".into()),
                        }
                    }
                    AxisKind::Surface => {
                        let fr = d.face.ok_or("Eine Zylinder- oder Kegelfläche wählen.")?;
                        let (p, u, _) = self.cylinder(&fr)?;
                        (p, u)
                    }
                    AxisKind::Normal => {
                        let fr = self.plane(&d.p1)?;
                        (fr.to_world(V2::new(self.e(&d.x)?, self.e(&d.y)?)), fr.z())
                    }
                };
                self.axes.insert(fid, AxisInfo { id: fid, name: f.name.clone(), point: p, dir, feature: fid });
            }
            FeatureKind::DatumPoint(d) => {
                let p = self.point_position(d)?;
                self.res.points.push(PointInfo { id: fid, name: f.name.clone(), p });
            }
            FeatureKind::Csys => {}
            FeatureKind::Sketch(d) => {
                let frame = self.plane(&d.plane)?;
                let s = self.prepare(&d.sketch)?;
                self.add_curves(&s, &frame, fid);
            }
            FeatureKind::Extrude(d) => {
                let frame = self.plane(&d.plane)?;
                let s = self.prepare(&d.sketch)?;
                // a surface may come from an open sketch: then the chain itself is swept
                let regions = if d.thin {
                    thin_regions(&s, self.e(&d.thickness)?)?
                } else if d.surface {
                    s.profile_regions().unwrap_or_default()
                } else {
                    s.profile_regions()?
                };
                let sg = if d.flip { -1.0 } else { 1.0 };
                let big = self.through(&frame);
                let mut z0 = 0.0;
                let z1;
                match d.depth_type {
                    DepthType::Blind => {
                        // 0 is allowed: with a second side the profile then grows to that side only
                        let dep = self.e(&d.depth)?;
                        if dep < 0.0 {
                            return Err("Die Tiefe darf nicht negativ sein (Richtung mit „Umkehren“ ändern).".into());
                        }
                        if dep == 0.0 && d.side2 == Side2::None {
                            return Err("Bei Tiefe 0 entsteht kein Volumen: eine Tiefe größer als 0 eingeben oder eine zweite Seite festlegen.".into());
                        }
                        z1 = dep * sg;
                    }
                    DepthType::Symmetric => {
                        let dep = self.e(&d.depth)?;
                        if dep <= 0.0 {
                            return Err("Die Tiefe muss positiv sein.".into());
                        }
                        z0 = -dep / 2.0 * sg;
                        z1 = dep / 2.0 * sg;
                    }
                    DepthType::ToSelected if d.to_point.is_some() => {
                        let h = (self.datum_point(d.to_point.unwrap())? - frame.origin).dot(frame.z()) * sg;
                        if h <= 1e-9 {
                            return Err("Bis zur ausgewählten: der Bezugspunkt liegt nicht in Profilrichtung („Umkehren“ ändert die Richtung).".into());
                        }
                        z1 = h * sg;
                    }
                    DepthType::ThroughAll | DepthType::ToSelected | DepthType::ThroughUntil => z1 = big * sg,
                    DepthType::ToNext => {
                        z1 = self.to_next(&regions, &frame, sg).ok_or("Bis zur nächsten: keine Fläche in Profilrichtung gefunden.")? * sg;
                    }
                }
                if d.depth_type != DepthType::Symmetric {
                    match d.side2 {
                        Side2::None => {
                            if d.remove && !d.surface {
                                z0 = -0.001 * sg
                            }
                        }
                        Side2::Blind => {
                            let dep2 = self.e(&d.depth2)?;
                            if dep2 < 0.0 {
                                return Err("Die Tiefe der zweiten Seite darf nicht negativ sein.".into());
                            }
                            z0 = -dep2 * sg;
                        }
                        Side2::ThroughAll => z0 = -big * sg,
                        Side2::ToNext => {
                            z0 = -self.to_next(&regions, &frame, -sg).ok_or("Seite 2, bis zur nächsten: keine Fläche entgegen der Profilrichtung gefunden.")? * sg;
                        }
                        Side2::ToSelected => match d.to_point2 {
                            Some(p) => {
                                let h = -(self.datum_point(p)? - frame.origin).dot(frame.z()) * sg;
                                if h <= 1e-9 {
                                    return Err("Seite 2: der Bezugspunkt liegt nicht auf der zweiten Seite der Skizzierebene.".into());
                                }
                                z0 = -h * sg;
                            }
                            None => z0 = -big * sg,
                        },
                    }
                }
                if (z1 - z0).abs() < 1e-9 {
                    return Err("Die Gesamttiefe ist 0: auf mindestens einer Seite eine Tiefe größer als 0 eingeben.".into());
                }
                let taper = if d.depth_type == DepthType::Symmetric || d.side2 != Side2::None { 0.0 } else { self.e(&d.taper)? };
                let twist = self.e(&d.twist)?;
                if twist != 0.0 && (taper != 0.0 || d.thin || regions.is_empty() || !matches!(d.depth_type, DepthType::Blind | DepthType::Symmetric)) {
                    return Err("Eine Verdrehung ist nur bei einer Tiefe mit festem Maß, ohne Schräge und ohne dünnes Profil möglich.".into());
                }
                if twist.abs() >= 360.0 {
                    return Err("Die Verdrehung muss kleiner als 360° sein.".into());
                }
                let mut tool = if twist != 0.0 {
                    // twisted extrusion: rings rotated about the sketch normal through its origin,
                    // fine enough that a facet spans at most 1° of turn
                    let steps = ((twist.abs()).ceil() as usize).clamp(4, 360);
                    let rings: Vec<Box<dyn Fn(V2) -> V3>> = (0..=steps)
                        .map(|k| {
                            let t = k as f64 / steps as f64;
                            let (sa, ca) = (twist.to_radians() * t * sg).sin_cos();
                            let z = z0 + (z1 - z0) * t;
                            let fr = frame;
                            Box::new(move |q: V2| fr.to_world_h(V2::new(q.x * ca - q.y * sa, q.x * sa + q.y * ca), z)) as Box<dyn Fn(V2) -> V3>
                        })
                        .collect();
                    // loft orients its faces from the ring order, so a reversed depth needs no flip
                    builders::loft(&regions, &rings, false, &mut self.tags, fid)
                } else if regions.is_empty() {
                    // Fläche from an open (or single closed) chain: the chain swept straight
                    let (pts, closed) = s.trajectory().map_err(|e| format!("Fläche: {e}"))?;
                    let tag = self.tags.next(fid);
                    extrude_sheet(&pts, closed, &frame, z0, z1, tag)
                } else {
                    builders::extrude(&regions, &frame, z0, z1, taper, &mut self.tags, fid)
                };
                let mut caps = vec![(frame.to_world_h(V2::ZERO, z0), frame.z()), (frame.to_world_h(V2::ZERO, z1), frame.z())];
                // side 2 up to a plane: cut the tool there, keeping the sketch plane's side
                if d.depth_type != DepthType::Symmetric && d.side2 == Side2::ToSelected && d.to_point2.is_none() {
                    let target = self.plane(&d.to_ref2).map_err(|_| "Seite 2, bis zur ausgewählten: eine Ebene, ebene Fläche oder einen Bezugspunkt als Endreferenz wählen.".to_string())?;
                    let h = target.height(frame.origin);
                    let keep_neg = if h.abs() > 1e-9 { h < 0.0 } else { target.z().dot(frame.z() * sg) < 0.0 };
                    let l = big * 2.0;
                    let sq = builders::simple_loop(vec![V2::new(-l, -l), V2::new(l, -l), V2::new(l, l), V2::new(-l, l)]);
                    let region = crate::sketch::sketch::ProfileRegion { outer: sq, holes: vec![] };
                    let half = if keep_neg {
                        builders::extrude(&[region], &target, -l, 0.0, 0.0, &mut self.tags, fid)
                    } else {
                        builders::extrude(&[region], &target, 0.0, l, 0.0, &mut self.tags, fid)
                    };
                    caps.push((target.origin, target.z()));
                    tool = if regions.is_empty() { clip_sheet(&tool, &target, keep_neg) } else { csg::intersect(&tool, &half) };
                    if tool.is_empty() {
                        return Err("Seite 2, bis zur ausgewählten: die Endreferenz wird nicht erreicht.".into());
                    }
                }
                if d.depth_type == DepthType::ToSelected && d.to_point.is_none() {
                    let target = self.plane(&d.to_ref).map_err(|_| "Bis zur ausgewählten: eine Ebene, ebene Fläche oder einen Bezugspunkt als Endreferenz wählen.".to_string())?;
                    let h = target.height(frame.origin);
                    let keep_neg = if h.abs() > 1e-9 { h < 0.0 } else { target.z().dot(frame.z() * sg) > 0.0 };
                    let l = big * 2.0;
                    let sq = builders::simple_loop(vec![V2::new(-l, -l), V2::new(l, -l), V2::new(l, l), V2::new(-l, l)]);
                    let region = crate::sketch::sketch::ProfileRegion { outer: sq, holes: vec![] };
                    let half = if keep_neg {
                        builders::extrude(&[region], &target, -l, 0.0, 0.0, &mut self.tags, fid)
                    } else {
                        builders::extrude(&[region], &target, 0.0, l, 0.0, &mut self.tags, fid)
                    };
                    caps.push((target.origin, target.z()));
                    tool = if regions.is_empty() { clip_sheet(&tool, &target, keep_neg) } else { csg::intersect(&tool, &half) };
                    if tool.is_empty() {
                        return Err("Bis zur ausgewählten: die Endreferenz wird in Profilrichtung nicht erreicht.".into());
                    }
                }
                if d.depth_type == DepthType::ThroughUntil {
                    let fr = d.until_face.ok_or("Durch bis: eine ebene oder zylindrische Fläche des Teils wählen.")?;
                    if regions.is_empty() {
                        return Err("Durch bis: nur für geschlossene Profile.".into());
                    }
                    // the side of the face the section starts on is kept
                    let start = frame.to_world(regions[0].outer.pts[0]);
                    let t = self.topo();
                    let tol = (t.bbox.diagonal() * 1e-4).max(1e-6);
                    let planar = t.match_ref(&fr).filter(|&i| t.faces[i].planar && (t.match_surface_ref(&fr).is_none() || t.distance_to_face(fr.point, i) <= tol));
                    let l = big * 2.0;
                    tool = match planar {
                        Some(i) => {
                            let target = Frame::plane_through(t.faces[i].center, t.faces[i].normal);
                            let keep_neg = target.height(start) < 0.0;
                            let sq = builders::simple_loop(vec![V2::new(-l, -l), V2::new(l, -l), V2::new(l, l), V2::new(-l, l)]);
                            let region = crate::sketch::sketch::ProfileRegion { outer: sq, holes: vec![] };
                            let half = if keep_neg {
                                builders::extrude(&[region], &target, -l, 0.0, 0.0, &mut self.tags, fid)
                            } else {
                                builders::extrude(&[region], &target, 0.0, l, 0.0, &mut self.tags, fid)
                            };
                            caps.push((target.origin, target.z()));
                            csg::intersect(&tool, &half)
                        }
                        None => {
                            let (a, u, r) = self.cylinder(&fr).map_err(|e| format!("Durch bis: {e}"))?;
                            let x = safe_norm(u.cross(if u.x.abs() < 0.9 { V3::X } else { V3::Y }), V3::X);
                            let cf = Frame { origin: a, x, y: u.cross(x) };
                            let circle = Sketch::circle(r, 0.0, 0.0).profile_regions()?;
                            let cyl = builders::extrude(&circle, &cf, -l, l, 0.0, &mut self.tags, fid);
                            let inside = (start - a - u * (start - a).dot(u)).length() < r;
                            if inside {
                                csg::intersect(&tool, &cyl)
                            } else {
                                // from outside: the cylinder and everything behind it (seen along
                                // the extrusion) is cut away, so the tool ends where it meets the face
                                let dir = frame.z() * sg;
                                let w = u.cross(dir);
                                if w.length() < 1e-9 {
                                    return Err("Durch bis: die Zylinderachse liegt in Profilrichtung; eine Seitenfläche ist so nicht erreichbar.".into());
                                }
                                let w = w.normalize();
                                let y = if u.cross(w).dot(dir) > 0.0 { w } else { -w };
                                let bf = Frame { origin: a, x: u, y };
                                let rect = builders::simple_loop(vec![V2::new(-l, -r), V2::new(l, -r), V2::new(l, r), V2::new(-l, r)]);
                                let shadow = builders::extrude(&[crate::sketch::sketch::ProfileRegion { outer: rect, holes: vec![] }], &bf, 0.0, l, 0.0, &mut self.tags, fid);
                                csg::subtract(&tool, &csg::union(&cyl, &shadow))
                            }
                        }
                    };
                    if tool.is_empty() {
                        return Err("Durch bis: die Fläche wird in Profilrichtung nicht erreicht.".into());
                    }
                }
                if d.surface {
                    self.apply_quilt(tool, &caps, d.capped, fid)?;
                    self.add_curves(&s, &frame, fid);
                    return Ok(());
                }
                self.apply_tool(tool, d.remove, fid)?;
                let mut k = 0;
                for e in &s.entities {
                    if matches!(e.kind, crate::sketch::sketch::SkKind::Circle | crate::sketch::sketch::SkKind::Arc) && !e.construction {
                        k += 1;
                        self.add_axis(fid, k, frame.to_world(s.point(e.pts[0])), frame.z());
                    }
                }
            }
            FeatureKind::Revolve(d) => {
                let frame = self.plane(&d.plane)?;
                let s = self.prepare(&d.sketch)?;
                // the axis: an edge or axis chosen in the dashboard, else the sketch's first
                // centerline
                let edge_axis = match &d.axis_edge {
                    Some(er) => {
                        let t = self.topo();
                        let c = t.match_chain(er).ok_or("Die als Drehachse gewählte Kante wurde nicht gefunden.")?;
                        Some(match chain_shape(&t.chains[c].points, t.chains[c].closed) {
                            ChainShape::Line(a, b) => (a, (b - a).normalize()),
                            ChainShape::Circle { center, normal, .. } => (center, normal),
                            ChainShape::Other => return Err("Die als Drehachse gewählte Kante ist weder gerade noch kreisförmig.".into()),
                        })
                    }
                    None => None,
                };
                let chosen = match (&d.axis, edge_axis) {
                    (_, Some(x)) => Some(x),
                    (Some(a), None) => Some(self.axis(a)?),
                    (None, None) => None,
                };
                let (ap, au) = match chosen {
                    Some((wp, wd)) => {
                        let span = 1.0 + self.through(&frame);
                        if frame.z().dot(wd).abs() > 1e-6 || frame.height(wp).abs() > 1e-6 * span {
                            return Err("Die gewählte Drehachse liegt nicht in der Skizzierebene: eine Achse in der Ebene wählen oder eine Mittellinie skizzieren.".into());
                        }
                        let p2 = frame.to_local(wp);
                        let d2 = frame.to_local(wp + wd) - p2;
                        (p2, safe_norm2(d2, V2::Y))
                    }
                    None => s.centerline_axis().ok_or("Keine Drehachse: eine Mittellinie skizzieren oder in der Registerkarte eine Achse wählen.")?,
                };
                let extent = s.bounds().map(|(a, b)| (b - a).length()).unwrap_or(1.0);
                let tol = 1e-7 * (1.0 + extent + (ap.length()));
                // which side of the axis the section is drawn on (most of its length)
                let side_of = |s: &Sketch| -> f64 {
                    let mut acc = 0.0;
                    for e in s.profile_entities() {
                        for p in s.sample(e, 16) {
                            acc += cross2(au, p - ap);
                        }
                    }
                    acc.signum()
                };
                let regions = if d.thin {
                    if d.surface {
                        return Err("„Dünn“ gilt nur für Volumen, nicht für Flächen.".into());
                    }
                    let t = self.e(&d.thickness)?;
                    if t <= 0.0 {
                        return Err("Die Dicke muss größer als 0 sein.".into());
                    }
                    // the thickened curves stop at the axis (a wall drawn from the axis would
                    // otherwise reach across it by half the thickness)
                    let side = side_of(&s);
                    let clipped = clip_regions_to_side(thin_chain_regions(&s, t, d.thin_side.left_share())?, ap, au, side, tol);
                    if clipped.is_empty() {
                        return Err("Der dünne Querschnitt liegt ganz auf der Drehachse.".into());
                    }
                    clipped
                } else if d.surface {
                    s.profile_regions().unwrap_or_default()
                } else {
                    // a contour on one side of the axis is closed along it, its ends led there
                    // at right angles if they do not touch it
                    match s.profile_regions() {
                        Ok(r) => r,
                        Err(e) => match s.closed_on_axis(ap, au, tol * 10.0).or_else(|| s.closed_to_axis(ap, au, tol * 10.0)) {
                            Some(c) => c.profile_regions().map_err(|_| e)?,
                            None => return Err(format!("{e} (Offen darf nur eine einzelne Kontur auf einer Seite der Drehachse sein, deren Enden gerade zur Achse geführt werden können.)")),
                        },
                    }
                };
                let mut side = 0.0;
                for r in &regions {
                    for p in &r.outer.pts {
                        let c = cross2(au, *p - ap);
                        if c.abs() < tol * 10.0 {
                            continue;
                        }
                        if side == 0.0 {
                            side = c
                        } else if side * c < 0.0 {
                            return Err("Der Querschnitt muss auf einer Seite der Drehachse liegen (er kreuzt sie): den Querschnitt an der Achse teilen oder die Achse verschieben.".into());
                        }
                    }
                }
                if regions.is_empty() && !d.surface {
                    return Err("Die Skizze enthält keinen geschlossenen Querschnitt.".into());
                }
                let sg = if d.flip { -1.0 } else { 1.0 };
                let (wp, wu) = (frame.to_world(ap), safe_norm(frame.dir_to_world(au), V3::Y));
                // the section's direction away from the axis at angle 0 (Bis ausgewählt measures
                // from there)
                let side_sign = if side != 0.0 {
                    side.signum()
                } else {
                    let p = s.trajectory().ok().and_then(|(p, _)| p.into_iter().find(|q| cross2(au, *q - ap).abs() > tol * 10.0));
                    p.map(|q| cross2(au, q - ap).signum()).unwrap_or(1.0)
                };
                let r0 = safe_norm(frame.dir_to_world(perp_left(au) * side_sign), V3::X);
                let to_sel = |this: &mut Self, plane: &Option<PlaneRef>, point: &Option<u64>, rot: f64| -> Result<Option<f64>, String> {
                    let cands: Vec<V3> = if let Some(id) = point {
                        let v = this.datum_point(*id)? - wp;
                        let v = v - wu * v.dot(wu);
                        if v.length() < tol * 10.0 {
                            return Err("Der Endpunkt der Drehung liegt auf der Drehachse.".into());
                        }
                        vec![v.normalize()]
                    } else if plane.is_some() {
                        let pf = this.plane(plane)?;
                        let n = pf.z();
                        if n.dot(wu).abs() > 1e-6 || pf.height(wp).abs() > 1e-6 * (1.0 + this.through(&frame)) {
                            return Err("Die Endebene der Drehung muss die Drehachse enthalten.".into());
                        }
                        let rt = n.cross(wu).normalize();
                        vec![rt, -rt]
                    } else {
                        return Ok(None);
                    };
                    let tau = std::f64::consts::TAU;
                    let best = cands
                        .iter()
                        .map(|rt| {
                            let th = (rot * wu.cross(r0).dot(*rt)).atan2(r0.dot(*rt));
                            if th < 1e-9 { th + tau } else { th }
                        })
                        .filter(|th| *th > 1e-6 && *th <= tau + 1e-9)
                        .fold(f64::INFINITY, f64::min);
                    if !best.is_finite() {
                        return Err("Die Drehung erreicht die gewählte Endreferenz nicht.".into());
                    }
                    Ok(Some(best))
                };
                let sel1 = to_sel(self, &d.to_ref, &d.to_point, sg)?;
                let sel2 = to_sel(self, &d.to_ref2, &d.to_point2, -sg)?;
                let ang = match sel1 {
                    Some(a) => a,
                    None => self.e(&d.angle)?.to_radians(),
                };
                if ang <= 0.0 {
                    return Err("Der Winkel muss positiv sein.".into());
                }
                let symmetric = d.symmetric && sel1.is_none() && sel2.is_none();
                let ang2 = match (sel2, &d.angle2, symmetric) {
                    (Some(a), _, _) => a,
                    (None, Some(a), false) => {
                        let v = self.e(a)?.to_radians();
                        if v < 0.0 {
                            return Err("Der Winkel der zweiten Seite darf nicht negativ sein.".into());
                        }
                        v
                    }
                    _ => 0.0,
                };
                if ang + ang2 > std::f64::consts::TAU + 1e-9 {
                    return Err("Beide Seiten zusammen dürfen höchstens 360° drehen.".into());
                }
                let (a0, a1) = if symmetric { (-ang / 2.0, ang / 2.0) } else { (-ang2, ang) };
                let tool = if regions.is_empty() {
                    let (pts, closed) = s.trajectory().map_err(|e| format!("Fläche: {e}"))?;
                    if pts.iter().any(|p| cross2(au, *p - ap) * cross2(au, pts[0] - ap) < -1e-9) {
                        return Err("Der Querschnitt muss auf einer Seite der Drehachse liegen.".into());
                    }
                    let tag = self.tags.next(fid);
                    revolve_sheet(&pts, closed, &frame, wp, wu, a0 * sg, a1 * sg, tag)
                } else {
                    builders::revolve(&regions, &frame, ap, au, a0 * sg, a1 * sg, &mut self.tags, fid)
                };
                if d.surface {
                    // the end caps lie in the planes through the axis at the start and end angle
                    let n0 = frame.z();
                    let caps: Vec<(V3, V3)> = [a0, a1, -a0, -a1].iter().map(|a| (wp, rotate_vec(n0, wu, *a))).collect();
                    let full = (a1 - a0 - std::f64::consts::TAU).abs() < 1e-9;
                    self.apply_quilt(tool, if full { &[] } else { &caps }, d.capped, fid)?;
                    self.add_axis(fid, 1, wp, wu);
                    return Ok(());
                }
                self.apply_tool(tool, d.remove, fid)?;
                self.add_axis(fid, 1, frame.to_world(ap), frame.dir_to_world(au));
            }
            FeatureKind::Sweep(d) => {
                let frame = self.plane(&d.plane)?;
                let traj = self.prepare(&d.trajectory)?;
                let (pts, closed) = traj.trajectory()?;
                let path: Vec<V3> = pts.iter().map(|p| frame.to_world(*p)).collect();
                if path.len() < 2 {
                    return Err("Die Leitkurve ist zu kurz.".into());
                }
                if d.orient != SweepOrient::NormalToTrajectory && d.mode != SweepMode::Normal {
                    return Err("Die Schnittebenensteuerung gilt nur für das normale Zug-KE.".into());
                }
                let odir = match (&d.orient_dir, &d.orient_plane) {
                    (Some(a), _) => Some(self.axis(a)?.1),
                    (None, Some(p)) => Some(self.plane(&Some(*p))?.z()),
                    _ => None,
                };
                let mut sf = sweep_section_frame_oriented(&path, closed, d.orient, odir)?;
                if let Some(i) = d.x_traj {
                    let t = d.trajectories.get(i).ok_or("Die X-Leitkurve gibt es nicht (zusätzliche Leitkurve wählen).")?;
                    let tp = self.prepare(t)?;
                    let (pts, _) = tp.trajectory().map_err(|e| format!("X-Leitkurve: {}", e))?;
                    let rail: Vec<V3> = pts.iter().map(|p| frame.to_world(*p)).collect();
                    sf = x_traj_frame(&sf, &rail).ok_or("Die X-Leitkurve schneidet die Querschnittsebene am Anfang nicht (oder läuft durch die Hauptleitkurve).")?;
                }
                // variable section: the section's dimensions use TRAJPAR or TRAJn_X/Y, or there are
                // extra trajectories
                let uses_traj = d.section.constraints.iter().filter_map(|c| c.expr.as_ref()).any(|e| {
                    crate::model::expr::identifiers(e).iter().any(|v| v == "TRAJPAR" || (v.starts_with("TRAJ") && (v.ends_with("_X") || v.ends_with("_Y"))))
                });
                if d.x_traj.is_some() && d.mode != SweepMode::Normal {
                    return Err("Die X-Leitkurve gilt nur für das normale Zug-KE.".into());
                }
                if (uses_traj || !d.trajectories.is_empty()) && d.mode == SweepMode::Normal {
                    let tool = self.variable_sweep(d, &frame, &path, closed, &sf, odir, fid)?;
                    if d.surface {
                        let n = path.len();
                        let (t0, t1) = (safe_norm(path[1] - path[0], V3::Z), safe_norm(path[n - 1] - path[n - 2], V3::Z));
                        let caps: Vec<(V3, V3)> = if closed { vec![] } else { sweep_cap_planes(&path, d.orient, odir, t0, t1) };
                        self.apply_quilt(tool, &caps, d.capped, fid)?;
                        self.add_curves(&traj, &frame, fid);
                        return Ok(());
                    }
                    self.apply_tool(tool, d.remove, fid)?;
                    self.add_curves(&traj, &frame, fid);
                    for t in &d.trajectories {
                        if let Ok(tp) = self.prepare(t) {
                            self.add_curves(&tp, &frame, fid);
                        }
                    }
                    return Ok(());
                }
                if uses_traj {
                    return Err("TRAJPAR und Leitkurvenwerte gibt es nur im normalen Zug (nicht im Volumenzug oder Zug-Verbund).".into());
                }
                let sec = self.prepare(&d.section)?;
                let regions = sec.profile_regions()?;
                let tool = match d.mode {
                    SweepMode::Normal if d.orient != SweepOrient::NormalToTrajectory => {
                        let (xs, ys) = sweep_orient_axes(&path, closed, d.orient, odir.unwrap_or(V3::Z))?;
                        let rings = builders::sweep_rings_framed(&path, closed, &xs, &ys);
                        builders::loft(&regions, &rings, closed, &mut self.tags, fid)
                    }
                    SweepMode::Normal => builders::sweep(&regions, &path, closed, &sf, &mut self.tags, fid),
                    SweepMode::Volume => {
                        // the tool keeps the start orientation and only moves along the trajectory
                        let rings: Vec<Box<dyn Fn(V2) -> V3>> = path
                            .iter()
                            .map(|p| {
                                let o = *p;
                                let (x, y) = (sf.x, sf.y);
                                Box::new(move |q: V2| o + x * q.x + y * q.y) as Box<dyn Fn(V2) -> V3>
                            })
                            .collect();
                        builders::loft(&regions, &rings, closed, &mut self.tags, fid)
                    }
                    SweepMode::Blend => {
                        if closed {
                            return Err("Ein Zug-Verbund braucht eine offene Leitkurve.".into());
                        }
                        let sec2 = self.prepare(&d.section2)?;
                        let r2 = sec2.profile_regions().map_err(|_| "Den zweiten Querschnitt am Ende der Leitkurve skizzieren.".to_string())?;
                        let tag = self.tags.next(fid);
                        swept_blend(&regions[0].outer.pts, &r2[0].outer.pts, &path, &sf, tag)?
                    }
                };
                if d.surface {
                    let n = path.len();
                    let (t0, t1) = (safe_norm(path[1] - path[0], V3::Z), safe_norm(path[n - 1] - path[n - 2], V3::Z));
                    let caps: Vec<(V3, V3)> = if closed {
                        vec![]
                    } else if d.mode == SweepMode::Volume {
                        vec![(path[0], sf.z()), (path[n - 1], sf.z())]
                    } else {
                        sweep_cap_planes(&path, d.orient, odir, t0, t1)
                    };
                    self.apply_quilt(tool, &caps, d.capped, fid)?;
                    self.add_curves(&traj, &frame, fid);
                    return Ok(());
                }
                self.apply_tool(tool, d.remove, fid)?;
                self.add_curves(&traj, &frame, fid);
            }
            FeatureKind::Blend(d) => {
                let base = self.plane(&d.plane)?;
                if d.sections.len() < 2 {
                    return Err("Ein Verbund benötigt mindestens zwei Querschnitte.".into());
                }
                let offs: Vec<f64> = d.offsets.iter().take(d.sections.len() - 1).map(|o| self.e(o)).collect::<Result<_, _>>()?;
                if offs.len() < d.sections.len() - 1 || offs.iter().any(|o| *o <= 0.0) {
                    return Err(if d.rotational { "Querschnittswinkel müssen positiv sein." } else { "Querschnittsabstände müssen positiv sein." }.into());
                }
                let mut secs = vec![];
                let mut axis = None;
                for (i, s) in d.sections.iter().enumerate() {
                    let s = self.prepare(s)?;
                    if i == 0 {
                        axis = s.centerline_axis();
                    }
                    let r = s.profile_regions().map_err(|_| format!("Querschnitt {} muss eine einzelne geschlossene Schleife sein.", i + 1))?;
                    secs.push(r[0].outer.pts.clone());
                }
                let mut ends: Vec<Frame> = vec![];
                let tool = if d.rotational {
                    let (ap, au) = axis.ok_or("Im ersten Querschnitt eine Mittellinie als Drehachse skizzieren.")?;
                    if offs.iter().sum::<f64>() >= 360.0 {
                        return Err("Der Gesamtwinkel eines Rotationsverbunds muss kleiner als 360° sein.".into());
                    }
                    let (fr, rads) = rotational_blend_frames(&base, ap, au, &offs, d.flip);
                    ends = vec![fr[0], *fr.last().unwrap()];
                    let (p, u) = (base.to_world(ap), base.dir_to_world(au));
                    let tool = builders::rotational_blend(&secs, &base, p, u, &rads, &mut self.tags, fid);
                    self.add_axis(fid, 1, p, u);
                    tool
                } else {
                    let fr = blend_frames(&base, &offs, d.flip);
                    ends = vec![fr[0], *fr.last().unwrap()];
                    builders::blend(&secs, &fr, &mut self.tags, fid)
                };
                if d.surface {
                    let caps: Vec<(V3, V3)> = ends.iter().map(|f| (f.origin, f.z())).collect();
                    return self.apply_quilt(tool, &caps, d.capped, fid);
                }
                self.apply_tool(tool, d.remove, fid)?;
            }
            FeatureKind::Hole(d) => {
                let frame = self.plane(&d.plane)?;
                let z = frame.z();
                // where the axis meets the placement plane
                let on_plane = |p: V3, u: V3| -> Result<V3, String> {
                    let k = u.dot(z);
                    if k.abs() < 1e-6 {
                        return Err("Die Achse liegt parallel zur Platzierungsebene.".into());
                    }
                    Ok(p + u * ((frame.origin - p).dot(z) / k))
                };
                let base = match d.placement {
                    HolePlacement::Linear => {
                        let reference_x = d.offset_x.map(|r| self.plane(&Some(r))).transpose()?;
                        let reference_y = d.offset_y.map(|r| self.plane(&Some(r))).transpose()?;
                        frame.to_world(hole_position(&frame, self.e(&d.x)?, self.e(&d.y)?, [reference_x, reference_y])?)
                    }
                    HolePlacement::Radial | HolePlacement::Diameter => {
                        let (ap, au) = self.axis(d.axis_ref.as_ref().ok_or("Eine Achse als Versatzreferenz wählen.")?)?;
                        let c = on_plane(ap, au)?;
                        let zero = match d.angle_ref {
                            Some(r) => {
                                let rf = self.plane(&Some(r))?;
                                let v = z.cross(rf.z());
                                if v.length() < 1e-6 {
                                    return Err("Die Winkelreferenz darf nicht parallel zur Platzierungsebene sein.".into());
                                }
                                safe_norm(v, frame.x)
                            }
                            None => frame.x,
                        };
                        let rad = self.e(&d.x)? * if d.placement == HolePlacement::Diameter { 0.5 } else { 1.0 };
                        let ang = self.e(&d.angle)?.to_radians();
                        c + (zero * ang.cos() + z.cross(zero) * ang.sin()) * rad
                    }
                    HolePlacement::Coaxial => {
                        let (ap, au) = self.axis(d.axis_ref.as_ref().ok_or("Eine Achse für die koaxiale Bohrung wählen.")?)?;
                        on_plane(ap, au)?
                    }
                    HolePlacement::OnPoint => {
                        let id = d.point_ref.ok_or("Einen Bezugspunkt für die Bohrung wählen.")?;
                        let p = self.res.points.iter().find(|q| q.id == id).map(|q| q.p).ok_or("Der Bezugspunkt fehlt.")?;
                        p - z * (p - frame.origin).dot(z)
                    }
                };
                let dir = if d.flip { z } else { -z };
                // Bohrungsorientierung: turns the hole's own x direction (profile seam, sketch)
                let mut xdir = frame.x;
                if let Some(o) = d.orient_ref {
                    let of = self.plane(&Some(o))?;
                    let target = if d.orient_normal { of.z() } else { of.z().cross(z) };
                    xdir = safe_norm(target - z * target.dot(z), frame.x);
                }
                // depth option -> plain depth
                let kind = d.depth_kind();
                let mut dd = d.clone();
                let mut base = base;
                match kind {
                    DepthType::Symmetric => {
                        let dep = self.e(&d.depth)?;
                        base -= dir * (dep / 2.0);
                    }
                    DepthType::ToNext => {
                        let t = self.topo();
                        let hit = t.ray_first_hit(base + dir * 1e-3, dir, 1e-4).ok_or("Bis zur nächsten: in Bohrrichtung liegt keine Fläche.")?;
                        dd.depth = Dim::v(hit + 1e-3);
                        dd.depth_type = DepthType::Blind;
                    }
                    DepthType::ToSelected => {
                        let pf = self.plane(&d.depth_ref)?;
                        let k = pf.z().dot(dir);
                        if k.abs() < 1e-6 {
                            return Err("Die Tiefenreferenz liegt parallel zur Bohrrichtung.".into());
                        }
                        let t = (pf.origin - base).dot(pf.z()) / k;
                        if t <= 1e-6 {
                            return Err("Die Tiefenreferenz liegt nicht in Bohrrichtung.".into());
                        }
                        dd.depth = Dim::v(t);
                        dd.depth_type = DepthType::Blind;
                    }
                    _ => {}
                }
                let through = self.through(&frame);
                let depth_shown = if kind == DepthType::ThroughAll { through } else { self.e(&dd.depth)? };
                if d.lightweight {
                    // Geometrielos: axis plus the outline at both ends, no material removed
                    let r = hole_drill(d, &self.vars)? / 2.0;
                    let depth = if kind == DepthType::ThroughAll {
                        let t = self.topo();
                        let mut far = 0.0f64;
                        let mut o = base + dir * 1e-3;
                        while let Some(h) = t.ray_first_hit(o, dir, 1e-4) {
                            far += h + 1e-3;
                            o += dir * (h + 1e-3);
                            if far > through {
                                break;
                            }
                        }
                        far.max(r)
                    } else {
                        depth_shown
                    };
                    let w = xdir;
                    let v2 = dir.cross(w);
                    let ring = |off: f64| -> Vec<V3> {
                        (0..=64)
                            .map(|k| {
                                let a = std::f64::consts::TAU * k as f64 / 64.0;
                                base + dir * off + (w * a.cos() + v2 * a.sin()) * r
                            })
                            .collect()
                    };
                    self.res.curves.push(CurveInfo { feature: fid, polylines: vec![ring(0.0), ring(depth)] });
                    self.add_axis(fid, 1, base, dir);
                    return Ok(());
                }
                let tool = if d.sketched {
                    sketched_hole_tool(&self.prepare(&d.sketch)?, base, dir, xdir, &mut self.tags, fid)?
                } else {
                    let prof = hole_profile(&dd, &self.vars, through)?;
                    builders::hole_tool(&prof, base, dir, xdir, &mut self.tags, fid)
                };
                self.apply_tool(tool, true, fid)?;
                self.add_axis(fid, 1, base, dir);
                if d.ty == HoleType::Standard && d.tapped && !d.sketched {
                    let spec = super::threads::find(d.standard, &d.size).ok_or("Unbekannte Gewindegröße.")?;
                    let extent = self.polys.iter().flat_map(|q| q.v.iter()).map(|v| (v.p - base).dot(dir)).fold(0.0f64, f64::max);
                    let depth = if d.through_all { extent } else { self.e(&dd.depth)? };
                    let len = if d.through_all { extent } else { self.e(&d.thread_depth)?.min(depth) };
                    if len > 0.0 {
                        self.res.cosmetics.push(Cosmetic {
                            feature: fid,
                            base,
                            dir,
                            radius: spec.major / 2.0,
                            length: len,
                            label: super::threads::callout(d.standard, spec),
                            pitch: spec.pitch,
                            wall: spec.tap / 2.0,
                            internal: true,
                        });
                    }
                }
            }
            FeatureKind::Round(d) => {
                if d.edge_count() == 0 {
                    return Err("Kanten für die Rundung wählen.".into());
                }
                let t = self.topo();
                let tol = (t.bbox.diagonal() * 1e-5).max(1e-6);
                let mut cur = self.polys.clone();
                // every rounded chain with its (constant) radius, for the transitions
                let mut done: Vec<(EdgeChain, Option<f64>)> = vec![];
                // the same rounds as exact tools, while every one can be (None once one cannot)
                let mut exact_items: Option<Vec<(EdgeChain, crate::kernel::brep::blend::EdgeSection, [f64; 2])>> = (!d.surface).then(Vec::new);
                let mut shown: Vec<CPolygon> = vec![];
                let mut surfaces: Vec<CPolygon> = vec![];
                for (si, set) in d.sets.iter().enumerate() {
                    let edges: Vec<&EdgeRef> = set.edges.iter().enumerate().filter(|(i, _)| !set.excluded.contains(i)).map(|(_, e)| e).collect();
                    if edges.is_empty() {
                        continue;
                    }
                    let mut picked: Vec<(EdgeChain, V3)> = vec![];
                    for e in &edges {
                        let ci = t.match_chain(e).ok_or(format!("Satz {}: eine Kantenreferenz wurde nicht gefunden.", si + 1))?;
                        picked.push((t.chains[ci].clone(), e.a));
                    }
                    if set.full {
                        exact_items = None;
                        if picked.len() != 2 {
                            return Err(format!("Satz {}: eine Vollrundung braucht genau zwei Kanten.", si + 1));
                        }
                        let r = full_round_radius(&picked[0].0, &picked[1].0).map_err(|e| format!("Satz {}: {}", si + 1, e))?;
                        for (c, _) in &picked {
                            if !c.convex {
                                return Err(format!("Satz {}: eine Vollrundung geht nur über konvexe Kanten.", si + 1));
                            }
                            if d.surface {
                                let k0 = self.tags.counter;
                                let q = builders::edge_surface(c, &builders::round_section(r, r, true), &mut self.tags, fid);
                                if let Some(k) = edge_gen_key(&t, c, builders::KEY_ROUND) { self.tags.key_since(k0, k); }
                                shown.extend(q.iter().cloned());
                                surfaces.extend(q);
                                continue;
                            }
                            let k0 = self.tags.counter;
                            let tool = builders::edge_tool_ends(c, &builders::round_section(r, r, true), t.tool_end_reach(c, r * 0.02), &mut self.tags, fid);
                            if let Some(k) = edge_gen_key(&t, c, builders::KEY_ROUND) { self.tags.key_since(k0, k); }
                            shown.extend(tool.iter().cloned());
                            cur = csg::subtract_local(&cur, &tool);
                            done.push((c.clone(), Some(r)));
                        }
                        continue;
                    }
                    let r0 = self.e(&set.radius)?;
                    let r1 = if set.variable { self.e(&set.radius_end)? } else { r0 };
                    if r0 <= 0.0 || r1 <= 0.0 {
                        return Err(format!("Satz {}: der Radius muss positiv sein.", si + 1));
                    }
                    let rho = self.e(&set.rho)?;
                    if set.section.has_rho() && !(0.05..=0.95).contains(&rho) {
                        return Err(format!("Satz {}: der konische Parameter muss zwischen 0.05 und 0.95 liegen.", si + 1));
                    }
                    let d2 = self.e(&set.d2)?;
                    if set.section.two_distances() && d2 <= 0.0 {
                        return Err(format!("Satz {}: D2 muss positiv sein.", si + 1));
                    }
                    let driving: Option<Vec<V3>> = match &set.curve {
                        Some(cr) => Some(t.chains[t.match_chain(cr).ok_or(format!("Satz {}: die Steuerkurve wurde nicht gefunden.", si + 1))?].points.clone()),
                        None => None,
                    };
                    // the exact tools take each chain on its own two surfaces
                    let raw: Vec<EdgeChain> = picked.iter().map(|p| p.0.clone()).collect();
                    // a constant radius rounds tangent chains as one edge
                    if !set.variable && driving.is_none() {
                        let anchor = picked[0].1;
                        picked = merge_tangent(picked.into_iter().map(|p| p.0).collect()).into_iter().map(|c| (c, anchor)).collect();
                    }
                    // Feine Rundungen: where exactly two chains of the set meet at an end (and turn
                    // there), each round is cut at the plane halfway between them, so the two
                    // rounds meet in a mitre; the tools of the set go on together in one boolean
                    let fine = d.fine && !d.surface;
                    let ends: Vec<[Option<(V3, V3)>; 2]> = picked
                        .iter()
                        .enumerate()
                        .map(|(i, (c, _))| {
                            let end = |k: usize| -> Option<(V3, V3)> {
                                if !fine || c.closed || c.points.len() < 2 {
                                    return None;
                                }
                                let l = c.points.len();
                                let (v, into) = if k == 0 { (c.points[0], safe_norm(c.points[1] - c.points[0], V3::X)) } else { (c.points[l - 1], safe_norm(c.points[l - 2] - c.points[l - 1], V3::X)) };
                                let partners: Vec<V3> = picked
                                    .iter()
                                    .enumerate()
                                    .filter(|(j, (o, _))| *j != i && !o.closed && o.points.len() >= 2 && o.convex == c.convex)
                                    .filter_map(|(_, (o, _))| {
                                        let m = o.points.len();
                                        if (o.points[0] - v).length() < tol {
                                            Some(safe_norm(o.points[1] - o.points[0], V3::X))
                                        } else if (o.points[m - 1] - v).length() < tol {
                                            Some(safe_norm(o.points[m - 2] - o.points[m - 1], V3::X))
                                        } else {
                                            None
                                        }
                                    })
                                    .collect();
                                if partners.len() != 1 {
                                    return None;
                                }
                                let nrm = into - partners[0];
                                (nrm.length() > 1e-6).then(|| (v, nrm.normalize()))
                            };
                            [end(0), end(1)]
                        })
                        .collect();
                    for (ci, (c, anchor)) in picked.iter().enumerate() {
                        // keep the variable radius anchored to the end that was picked first
                        let rev = (c.points[0] - *anchor).length() > (c.points[c.points.len() - 1] - *anchor).length();
                        let (a, b) = if rev { (r1, r0) } else { (r0, r1) };
                        let curve_kind = |rho| match set.section {
                            RoundSection::Conic | RoundSection::D1xD2Conic => builders::SectionCurve::Conic(rho),
                            _ => builders::SectionCurve::C2(rho),
                        };
                        let section = if let Some(line) = driving.clone() {
                            // Durch Kurve: the round's edge on the surface runs along the curve
                            builders::round_section_by(Box::new(move |p, n1, n2, _| polyline_distance(p, &line) / builders::round_tangent_distance(1.0, n1, n2).max(1e-6)), c.convex)
                        } else if set.chord {
                            builders::round_section_chord(a, b, c.convex, set.shape)
                        } else if set.section.two_distances() {
                            builders::round_section_curve(Box::new(move |_, _, _, frac| (a + (b - a) * frac, d2)), c.convex, curve_kind(rho))
                        } else if set.section.has_rho() {
                            builders::round_section_curve(
                                Box::new(move |_, n1, n2, frac| {
                                    let td = builders::round_tangent_distance(a + (b - a) * frac, n1, n2);
                                    (td, td)
                                }),
                                c.convex,
                                curve_kind(rho),
                            )
                        } else if set.shape == crate::kernel::corner::CornerShape::Circular && set.variable && set.method == RoundMethod::RollingBall && (a - b).abs() > 1e-9 {
                            builders::round_section_rolling(a, b, c.convex, c.points.clone())
                        } else if set.shape == crate::kernel::corner::CornerShape::Circular {
                            builders::round_section_n(a, b, c.convex, if fine { builders::ROUND_SEGMENTS_FINE } else { builders::ROUND_SEGMENTS })
                        } else {
                            builders::round_section_shape(a, b, c.convex, set.shape)
                        };
                        // the round must stay on its two surfaces; past a surface's border it only
                        // goes on over the surface's extension (Flächen verlängern)
                        if !set.extend_surfaces && driving.is_none() {
                            for w in c.points.windows(2).chain(if c.closed { vec![[*c.points.last().unwrap(), c.points[0]]] } else { vec![] }.iter().map(|x| &x[..])) {
                                let k = c.points.iter().position(|q| *q == w[0]).unwrap_or(0);
                                let (na, nb) = (c.n_a[k], c.n_b[k]);
                                let m = (w[0] + w[1]) * 0.5;
                                let frac = {
                                    let total: f64 = c.points.windows(2).map(|x| (x[1] - x[0]).length()).sum::<f64>().max(1e-9);
                                    let upto: f64 = c.points.windows(2).take(k).map(|x| (x[1] - x[0]).length()).sum::<f64>();
                                    (upto + (w[1] - w[0]).length() * 0.5) / total
                                };
                                let rr = a + (b - a) * frac;
                                let (da, db) = if set.chord {
                                    let half = 0.5 * na.dot(nb).clamp(-0.999, 0.999).acos();
                                    let td = rr / (2.0 * half.sin()).max(1e-6) * half.tan();
                                    (td, td)
                                } else if set.section.two_distances() {
                                    (rr, d2)
                                } else {
                                    let td = builders::round_tangent_distance(rr, na, nb);
                                    (td, td)
                                };
                                let (fa, fb) = (c.f_a[k], c.f_b[k]);
                                let eps = (da.max(db) * 1e-3).max(1e-4);
                                let on_face = |dir: V3, n: V3, dist: f64| t.contains(m + dir * (dist * 0.995) - n * eps);
                                if !on_face(fa, na, da) || !on_face(fb, nb, db) {
                                    return Err(format!(
                                        "Satz {}: die Rundung läuft über den Rand einer angrenzenden Fläche hinaus. „Flächen verlängern“ aktivieren oder den Radius verkleinern.",
                                        si + 1
                                    ));
                                }
                            }
                        }
                        let mut reach = if set.extend_surfaces && !c.closed { [a.max(b), a.max(b)] } else { t.tool_end_reach(c, a.max(b) * 0.02) };
                        // a mitred end runs on past the corner far enough for the mitre plane to
                        // cut the whole section
                        for k in 0..2 {
                            if let Some((_, nrm)) = ends[ci][k] {
                                let l = c.points.len();
                                let into = if k == 0 { safe_norm(c.points[1] - c.points[0], V3::X) } else { safe_norm(c.points[l - 2] - c.points[l - 1], V3::X) };
                                let cos = nrm.dot(into).abs().max(0.05);
                                let sin = (1.0 - cos * cos).max(0.0).sqrt();
                                reach[k] = reach[k].max(a.max(b) * 2.5 * sin / cos + a.max(b));
                            }
                        }
                        if d.surface {
                            let k0 = self.tags.counter;
                            let q = builders::edge_surface(c, &section, &mut self.tags, fid);
                            if let Some(k) = edge_gen_key(&t, c, builders::KEY_ROUND) { self.tags.key_since(k0, k); }
                            shown.extend(q.iter().cloned());
                            surfaces.extend(q);
                            done.push((c.clone(), None));
                            continue;
                        }
                        let k0 = self.tags.counter;
                        let mut tool = builders::edge_tool_ends(c, &section, reach, &mut self.tags, fid);
                        for (v, nrm) in ends[ci].iter().flatten() {
                            let tag = self.tags.next(fid);
                            tool = builders::clip_halfspace(&tool, *v, *nrm, tag);
                        }
                        if let Some(k) = edge_gen_key(&t, c, builders::KEY_ROUND) { self.tags.key_since(k0, k); }
                        shown.extend(tool.iter().cloned());
                        cur = if c.convex { csg::subtract_local(&cur, &tool) } else { csg::union_local(&cur, &tool) };
                        let constant = !set.variable && driving.is_none() && !set.chord && set.section == RoundSection::Circular && set.shape == crate::kernel::corner::CornerShape::Circular;
                        done.push((c.clone(), if constant { Some(a) } else { None }));
                    }
                    // a chord round of constant chord is a circular round of the radius that chord
                    // spans between the faces (the same along the edges the exact tools take,
                    // whose face angle does not change)
                    let circular = !set.variable && driving.is_none() && set.shape == crate::kernel::corner::CornerShape::Circular;
                    if !circular || (!set.chord && set.section != RoundSection::Circular) {
                        exact_items = None;
                    }
                    if let Some(items) = &mut exact_items {
                        for c in raw {
                            let r = if set.chord { r0 / (2.0 * (0.5 * c.n_a[0].dot(c.n_b[0]).clamp(-0.999, 0.999).acos()).sin()).max(1e-6) } else { r0 };
                            let reach = if set.extend_surfaces && !c.closed { [r0; 2] } else { t.tool_end_reach(&c, r0 * 0.02) };
                            items.push((c, crate::kernel::brep::blend::EdgeSection::Round { r }, reach));
                        }
                    }
                }
                // Übergänge: where three rounds meet in a corner, a vertex blend joins them
                // tangentially (Standard); with Kugelecke the three radii must be equal, so the
                // corner is a sphere octant
                let chains: Vec<EdgeChain> = done.iter().map(|x| x.0.clone()).collect();
                let corners = edge_corners(&chains, tol);
                for (p, list) in corners {
                    if d.surface {
                        continue;
                    }
                    let sphere = transition_at(&d.transitions, p, tol) == TransitionKind::Sphere;
                    match corner_blend(&done, p, &list, tol, sphere) {
                        Ok(Some((normals, radii, convex))) => {
                            let tool = builders::vertex_blend_tool(p, normals, radii, &mut self.tags, fid);
                            match tool {
                                Some(tool) => cur = if convex { csg::subtract_local(&cur, &tool) } else { csg::union_local(&cur, &tool) },
                                None if sphere => return Err("Kugelecke: die Flächen der Ecke sind nicht unabhängig.".into()),
                                None => {}
                            }
                        }
                        Ok(None) => {}
                        Err(e) => return Err(e),
                    }
                }
                self.res.tools.insert(fid, ToolBody { polys: shown, op: Op::Cut });
                if d.surface {
                    self.quilts.push((fid, surfaces));
                    return Ok(());
                }
                match exact_items.and_then(|items| self.exact_edge_tools(&t, &items, &cur, d.fine, fid)) {
                    Some(p) => {
                        self.res.exact_booleans.push(fid);
                        cur = p;
                    }
                    None => self.tags.solid = None,
                }
                self.set_polys(cur);
            }
            FeatureKind::Chamfer(d) => {
                if d.edge_count() == 0 {
                    return Err("Kanten für die Fase wählen.".into());
                }
                let t = self.topo();
                let tol = (t.bbox.diagonal() * 1e-5).max(1e-6);
                if d.corner {
                    let d1 = self.e(&d.d1)?;
                    if d1 <= 0.0 {
                        return Err("Der Fasenabstand muss positiv sein.".into());
                    }
                    let tag = self.tags.next(fid);
                    let tool = corner_tool(&t, &d.edges, d1, tag)?;
                    return self.apply_tool(tool, true, fid);
                }
                let mut cur = self.polys.clone();
                let mut done: Vec<(EdgeRef, f64)> = vec![];
                let mut shown: Vec<CPolygon> = vec![];
                let mut surfaces: Vec<CPolygon> = vec![];
                let mut exact_items: Option<Vec<(EdgeChain, crate::kernel::brep::blend::EdgeSection, [f64; 2])>> = (!d.surface).then(Vec::new);
                for (si, set) in d.sets().enumerate() {
                    let edges: Vec<&EdgeRef> = set.edges.iter().enumerate().filter(|(i, _)| !set.excluded.contains(i)).map(|(_, e)| e).collect();
                    if edges.is_empty() {
                        continue;
                    }
                    let v1 = if set.by_reference {
                        // Referenz: D runs from the edge to the picked datum point
                        let id = set.d_ref.ok_or(format!("Satz {}: einen Bezugspunkt als Referenz für D wählen.", si + 1))?;
                        let q = self.res.points.iter().find(|x| x.id == id).map(|x| x.p).ok_or(format!("Satz {}: der Referenzpunkt fehlt.", si + 1))?;
                        let ci = t.match_chain(edges[0]).ok_or(format!("Satz {}: eine Kantenreferenz wurde nicht gefunden.", si + 1))?;
                        polyline_distance(q, &t.chains[ci].points)
                    } else {
                        self.e(&set.d1)?
                    };
                    let v2 = match set.kind {
                        ChamferKind::D1xD2 | ChamferKind::O1xO2 if !set.by_reference => self.e(&set.d2)?,
                        ChamferKind::AnglexD => {
                            let angle = self.e(&set.angle)?;
                            if !(0.0..90.0).contains(&angle) || angle == 0.0 {
                                return Err(format!("Satz {}: der Fasenwinkel muss zwischen 0° und 90° liegen.", si + 1));
                            }
                            v1 * angle.to_radians().tan()
                        }
                        _ => v1,
                    };
                    if v1 <= 0.0 || v2 <= 0.0 {
                        return Err(format!("Satz {}: Fasenabstände müssen positiv sein.", si + 1));
                    }
                    let mut picked = vec![];
                    for e in &edges {
                        let ci = t.match_chain(e).ok_or(format!("Satz {}: eine Kantenreferenz wurde nicht gefunden.", si + 1))?;
                        picked.push(t.chains[ci].clone());
                        done.push((*(*e), v1.max(v2)));
                    }
                    for c in &merge_tangent(picked) {
                        if set.kind == ChamferKind::Deg45xD && c.n_a.iter().zip(&c.n_b).any(|(a, b)| a.dot(*b).abs() > 0.02) {
                            return Err(format!("Satz {}: 45 x D geht nur zwischen senkrecht aufeinander stehenden Flächen.", si + 1));
                        }
                        let section = match set.kind {
                            ChamferKind::OxO | ChamferKind::O1xO2 => {
                                let (o1, o2) = (v1, v2);
                                // the point at depth o1 under surface 1 and o2 under surface 2,
                                // projected back onto both surfaces
                                builders::chamfer_section_by(
                                    Box::new(move |n1, n2, f1, f2| {
                                        let b = o1 / n1.dot(f2).abs().max(1e-6);
                                        let a = o2 / n2.dot(f1).abs().max(1e-6);
                                        let k = f1.dot(f2);
                                        (a + b * k, a * k + b)
                                    }),
                                    c.convex,
                                )
                            }
                            ChamferKind::AnglexD => builders::chamfer_section(v1, v2, c.convex),
                            // Versatzflächen: each chamfer edge is where the other surface,
                            // offset by its distance, meets this one; Tangentialer Abstand:
                            // the distances run along the surfaces' tangents
                            _ if set.method == ChamferMethod::OffsetSurfaces => {
                                let (o1, o2) = (v1, v2);
                                builders::chamfer_section_by(Box::new(move |n1, n2, f1, f2| (o2 / f1.dot(n2).abs().max(1e-6), o1 / f2.dot(n1).abs().max(1e-6))), c.convex)
                            }
                            _ => builders::chamfer_section(v1, v2, c.convex),
                        };
                        if d.surface {
                            let k0 = self.tags.counter;
                            let q = builders::edge_surface(c, &section, &mut self.tags, fid);
                            if let Some(k) = edge_gen_key(&t, c, builders::KEY_CHAMFER) { self.tags.key_since(k0, k); }
                            shown.extend(q.iter().cloned());
                            surfaces.extend(q);
                            continue;
                        }
                        let reach = t.tool_end_reach(c, v1.max(v2) * 0.02);
                        let k0 = self.tags.counter;
                        let tool = builders::edge_tool_ends(c, &section, reach, &mut self.tags, fid);
                        if let Some(k) = edge_gen_key(&t, c, builders::KEY_CHAMFER) { self.tags.key_since(k0, k); }
                        shown.extend(tool.iter().cloned());
                        cur = if c.convex { csg::subtract_local(&cur, &tool) } else { csg::union_local(&cur, &tool) };
                        // the same distances along the two faces at the edge's start (constant
                        // along it for the edges the exact tools take), as the sections above
                        let (n1, n2, f1, f2) = (c.n_a[0], c.n_b[0], c.f_a[0], c.f_b[0]);
                        let (e1, e2) = match set.kind {
                            ChamferKind::OxO | ChamferKind::O1xO2 => {
                                let b = v1 / n1.dot(f2).abs().max(1e-6);
                                let a = v2 / n2.dot(f1).abs().max(1e-6);
                                let k = f1.dot(f2);
                                (a + b * k, a * k + b)
                            }
                            ChamferKind::AnglexD => (v1, v2),
                            _ if set.method == ChamferMethod::OffsetSurfaces => (v2 / f1.dot(n2).abs().max(1e-6), v1 / f2.dot(n1).abs().max(1e-6)),
                            _ => (v1, v2),
                        };
                        if let Some(v) = &mut exact_items {
                            v.push((c.clone(), crate::kernel::brep::blend::EdgeSection::Chamfer { d1: e1, d2: e2 }, reach));
                        }
                    }
                }
                // Übergänge: Eckfase cuts the tip where three chamfers meet
                let all: Vec<EdgeChain> = done.iter().filter_map(|(e, _)| t.match_chain(e).map(|ci| t.chains[ci].clone())).collect();
                let corners = edge_corners(&all, tol);
                if corners.iter().any(|(p, _)| transition_at(&d.transitions, *p, tol) == TransitionKind::CornerChamfer) {
                    exact_items = None; // corner chamfers are polygon tools
                }
                for (p, list) in corners {
                    if d.surface || transition_at(&d.transitions, p, tol) != TransitionKind::CornerChamfer {
                        continue;
                    }
                    let refs: Vec<EdgeRef> = list.iter().map(|&i| done[i].0).collect();
                    let size = list.iter().map(|&i| done[i].1).fold(0.0, f64::max);
                    let tag = self.tags.next(fid);
                    let tool = corner_tool(&t, &refs, 2.0 * size, tag)?;
                    cur = csg::subtract_local(&cur, &tool);
                }
                self.res.tools.insert(fid, ToolBody { polys: shown, op: Op::Cut });
                if d.surface {
                    self.quilts.push((fid, surfaces));
                    return Ok(());
                }
                match exact_items.and_then(|items| self.exact_edge_tools(&t, &items, &cur, false, fid)) {
                    Some(p) => {
                        self.res.exact_booleans.push(fid);
                        cur = p;
                    }
                    None => self.tags.solid = None,
                }
                self.set_polys(cur);
            }
            FeatureKind::Shell(d) => {
                if self.polys.is_empty() {
                    return Err("Nichts zu schalen.".into());
                }
                let th = self.e(&d.thickness)?;
                if th <= 0.0 {
                    return Err("Die Dicke muss positiv sein.".into());
                }
                let t = self.topo();
                let mut removed = HashSet::new();
                for fr in &d.faces {
                    removed.insert(t.match_ref(fr).ok_or("Eine entfernte Fläche wurde nicht gefunden.")?);
                }
                // faces with their own thickness (planar or curved)
                let mut own: HashMap<usize, f64> = HashMap::new();
                for o in &d.other {
                    let v = self.e(&o.thickness)?;
                    if v <= 0.0 {
                        return Err("Jede Flächendicke muss positiv sein.".into());
                    }
                    let fr = &o.face;
                    let tol = (t.bbox.diagonal() * 1e-4).max(1e-6);
                    let fi = t.match_ref(fr).filter(|&i| t.distance_to_face(fr.point, i) <= tol).or_else(|| t.match_surface_ref(fr)).or_else(|| t.match_ref(fr)).ok_or("Eine Fläche mit eigener Dicke wurde nicht gefunden.")?;
                    if removed.contains(&fi) {
                        return Err("Eine entfernte Fläche kann keine eigene Dicke haben.".into());
                    }
                    own.insert(fi, v);
                }
                // excluded faces: the bodies of the features they belong to stay solid
                let mut keep: Vec<u64> = vec![];
                for fr in &d.excluded {
                    let tol = (t.bbox.diagonal() * 1e-4).max(1e-6);
                    let fi = t.match_ref(fr).filter(|&i| t.distance_to_face(fr.point, i) <= tol).or_else(|| t.match_surface_ref(fr)).or_else(|| t.match_ref(fr)).ok_or("Eine ausgeschlossene Fläche wurde nicht gefunden.")?;
                    if removed.contains(&fi) {
                        return Err("Eine entfernte Fläche kann nicht ausgeschlossen werden.".into());
                    }
                    let owner = self.res.tag_owner.get(&t.face_tag(fi)).copied().or(fr.owner).ok_or("Die ausgeschlossene Fläche gehört zu keinem KE.")?;
                    if !keep.contains(&owner) {
                        keep.push(owner);
                    }
                }
                let mut solid_keep: Vec<CPolygon> = vec![];
                for owner in &keep {
                    let name = self.data.feature(*owner).map(|f| f.name.clone()).unwrap_or_default();
                    match self.res.tools.get(owner) {
                        Some(tb) if tb.op == Op::Add => {
                            // the kept body grown by the wall thickness, so the cavity stays a wall
                            // away from it (the wall behind a boss is not opened)
                            let tt = Topology::new(&tb.polys);
                            let grown = match builders::move_planes_checked(&tt, &|_, n, w| (n, w + th)) {
                                Ok(g) if !g.is_empty() => g,
                                Ok(_) => tb.polys.clone(),
                                Err(_) => csg::union(&tb.polys, &builders::shell_walls(&tt, &|_| Some(th), true)),
                            };
                            solid_keep = if solid_keep.is_empty() { grown } else { csg::union(&solid_keep, &grown) };
                        }
                        _ => return Err(format!("Ausgeschlossene Flächen: „{}“ fügt kein Material hinzu; nur Flächen materialhinzufügender KEs ausschließen.", name)),
                    }
                }
                if d.outward && !solid_keep.is_empty() {
                    return Err("Ausgeschlossene Flächen und „Nach außen“ lassen sich nicht kombinieren.".into());
                }
                let max = own.values().copied().fold(th, f64::max);
                let thick = |f: usize| own.get(&f).copied().unwrap_or(th);
                let exact = if solid_keep.is_empty() { self.exact_shell(&t, &|f| (!removed.contains(&f)).then(|| thick(f)), d.outward, fid) } else { None };
                if let Some((new, tool)) = exact {
                    self.res.exact_booleans.push(fid);
                    self.res.tools.insert(fid, ToolBody { polys: tool, op: Op::Cut });
                    self.set_polys(new);
                } else if d.outward {
                    // material outside: the offset body minus the original, opened at the removed faces
                    let planes = builders::move_planes_checked(&t, &|f, n, w| if removed.contains(&f) { (n, w) } else { (n, w + thick(f)) })
                        .and_then(|outer| builders::move_planes_checked(&t, &|f, n, w| if removed.contains(&f) { (n, w + max * 2.0) } else { (n, w) }).map(|cut| (outer, cut)));
                    let (new, cut) = match planes {
                        Ok((mut outer, cut)) => {
                            self.retag_offset(&mut outer, fid);
                            (csg::subtract(&outer, &cut), cut)
                        }
                        // corners a plane offset cannot separate: walls from convex pieces
                        Err(_) => {
                            let walls = builders::shell_walls(&t, &|f| (!removed.contains(&f)).then(|| thick(f)), true);
                            (csg::subtract(&walls, &self.polys), self.polys.clone())
                        }
                    };
                    self.res.tools.insert(fid, ToolBody { polys: cut, op: Op::Cut });
                    self.set_polys(new);
                } else {
                    let mut inner = match builders::move_planes_checked(&t, &|f, n, w| if removed.contains(&f) { (n, w + max * 1.5) } else { (n, w - thick(f)) }) {
                        Ok(mut inner) => {
                            self.retag_offset(&mut inner, fid);
                            inner
                        }
                        // corners a plane offset cannot separate (e.g. a boss flush over an edge):
                        // the wall from convex pieces, the cavity is the rest of the part
                        Err(_) => {
                            self.res.shell_fallback.push(fid);
                            let walls = builders::shell_walls(&t, &|f| (!removed.contains(&f)).then(|| thick(f)), false);
                            if walls.is_empty() {
                                return Err("Schale: die Wand ließ sich nicht aufbauen.".into());
                            }
                            csg::subtract(&self.polys, &walls)
                        }
                    };
                    if !solid_keep.is_empty() {
                        inner = csg::subtract(&inner, &solid_keep);
                        let before = csg::signed_volume(&self.polys);
                        if inner.is_empty() || csg::signed_volume(&csg::subtract(&self.polys, &inner)) > before * (1.0 - 1e-9) {
                            return Err("Ausgeschlossene Flächen: von der Höhlung bleibt nichts übrig — das KE umfasst das ganze Teil; nur Flächen aufgesetzter KEs (Zapfen, Rippe …) ausschließen.".into());
                        }
                    }
                    let new = csg::subtract(&self.polys, &inner);
                    self.res.tools.insert(fid, ToolBody { polys: inner, op: Op::Cut });
                    self.set_polys(new);
                }
            }
            FeatureKind::Draft(d) => {
                if d.faces.is_empty() {
                    return Err("Flächen für die Formschräge wählen.".into());
                }
                let hinge = self.plane(&d.hinge)?;
                let ang = self.e(&d.angle)?.to_radians();
                let t = self.topo();
                let pull = if d.flip { -hinge.z() } else { hinge.z() };
                let mut drafted: HashMap<usize, (V3, f64)> = HashMap::new();
                // Variable Zugschräge: the angle runs from `angle` to `angle2` across the faces along the hinge x direction
                let ang2 = match &d.angle2 {
                    Some(a) => Some(self.e(a)?.to_radians()),
                    None => None,
                };
                let xs: Vec<f64> = d.faces.iter().map(|f| f.point.dot(hinge.x)).collect();
                let (x0, x1) = (xs.iter().cloned().fold(f64::INFINITY, f64::min), xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
                for (k, fr) in d.faces.iter().enumerate() {
                    let ang = match ang2 {
                        Some(a2) if x1 > x0 + 1e-9 => ang + (a2 - ang) * (xs[k] - x0) / (x1 - x0),
                        Some(a2) => (ang + a2) / 2.0,
                        None => ang,
                    };
                    let fi = t.match_ref(fr).ok_or("Eine Formschrägenfläche wurde nicht gefunden.")?;
                    let (n, w) = (t.faces[fi].normal, t.faces[fi].offset);
                    let dd = n.cross(hinge.z());
                    if dd.length() < 1e-6 {
                        return Err("Formschrägenflächen dürfen nicht parallel zur Scharnierebene sein.".into());
                    }
                    let hw = hinge.z().dot(hinge.origin);
                    let q = (w * hinge.z().cross(dd) + hw * dd.cross(n)) / dd.dot(dd);
                    let np = safe_norm(n * ang.cos() + pull * ang.sin(), n);
                    drafted.insert(fi, (np, np.dot(q)));
                }
                if let Some(new) = self.exact_draft(&t, &drafted) {
                    self.res.exact_booleans.push(fid);
                    self.set_polys(new);
                    return Ok(());
                }
                // the tilted planes must still meet in single points at every corner; otherwise
                // the result would hold polygons off their own planes
                let new = builders::move_planes_checked(&t, &|f, n, w| *drafted.get(&f).unwrap_or(&(n, w))).map_err(|p| {
                    format!(
                        "Schräge: an der Ecke ({}, {}, {}) treffen sich die geneigten Flächen nicht in einem Punkt (mehr als drei Flächen an der Ecke oder ein bündig überstehendes Element); andere Flächen oder ein kleinerer Winkel.",
                        fmt_num(p.x, 3),
                        fmt_num(p.y, 3),
                        fmt_num(p.z, 3)
                    )
                })?;
                self.set_polys(new);
            }
            FeatureKind::Pattern(d) if d.kind == PatternKind::Dimension => {
                if d.features.is_empty() {
                    return Err("Ein zu musterndes KE wählen.".into());
                }
                if d.dim_incs.is_empty() {
                    return Err("Bemaßungsmuster: mindestens ein Maß mit Inkrement wählen.".into());
                }
                let n = self.e(&d.count1)?.round().max(1.0) as usize;
                if n > 400 {
                    return Err("Das Muster hat zu viele Elemente (max. 400).".into());
                }
                let incs: Vec<(String, f64)> = d.dim_incs.iter().map(|x| Ok((x.path.clone(), self.e(&x.inc)?))).collect::<Result<_, String>>()?;
                if d.excluded.contains(&[1, 1]) {
                    return Err("Das Ausgangs-KE eines Musters kann nicht ausgelassen werden.".into());
                }
                let labels: Vec<[u32; 2]> = (1..n).map(|k| [k as u32 + 1, 1]).collect();
                self.res.pattern_instances.insert(fid, labels.iter().map(|l| (*l, !d.excluded.contains(l))).collect());
                let mut copies = vec![];
                let mut op = Op::Add;
                for src in &d.features {
                    let leader = self.data.feature(*src).ok_or("Das Ausgangs-KE wurde gelöscht.")?;
                    if !self.res.tools.contains_key(src) {
                        return Err(format!("„{}“ ist kein regeneriertes Volumen-KE (unterdrückt, fehlgeschlagen oder ohne Werkzeugkörper).", leader.name));
                    }
                    for k in 1..n {
                        if d.excluded.contains(&[k as u32 + 1, 1]) {
                            continue;
                        }
                        let mut kind = leader.kind.clone();
                        for (path, inc) in &incs {
                            kind = bump_field(&kind, path, inc * k as f64)?;
                        }
                        // the instance is the leader regenerated with its changed dimensions;
                        // its faces belong to the pattern
                        let inst = Feature { id: fid, name: format!("{}[{}]", f.name, k + 1), suppressed: false, hidden: false, kind };
                        self.topo = None;
                        self.apply(&inst).map_err(|e| format!("Instanz {}: {}", k + 1, e))?;
                        if let Some(t) = self.res.tools.remove(&fid) {
                            op = t.op;
                            copies.extend(t.polys);
                        }
                    }
                }
                self.res.tools.insert(fid, ToolBody { polys: copies, op });
            }
            FeatureKind::Pattern(d) => {
                if d.features.is_empty() {
                    return Err("Ein zu musterndes KE wählen.".into());
                }
                let mut xf = vec![];
                let mut labels: Vec<[u32; 2]> = vec![];
                match d.kind {
                    // handled in its own arm above
                    PatternKind::Dimension => return Err("Bemaßungsmuster".into()),
                    PatternKind::Point => {
                        let fr = self.plane(&d.sketch_plane).map_err(|_| "Punktmuster: zuerst die Musterebene wählen.".to_string())?;
                        let leader = d.features.first().and_then(|s| self.res.tools.get(s)).map(|t| csg::bbox(&t.polys).center()).ok_or("Das gemusterte KE hat keine Geometrie.")?;
                        let anchor = fr.to_local(leader);
                        let mut pts: Vec<V2> = vec![];
                        if !d.sketch.is_empty() {
                            let sk = self.prepare(&d.sketch)?;
                            for e in sk.entities.iter().filter(|e| e.kind == crate::sketch::sketch::SkKind::Point && !e.construction) {
                                pts.push(sk.point(e.pts[0]));
                            }
                        }
                        for id in &d.point_ids {
                            pts.push(fr.to_local(self.datum_point(*id)?));
                        }
                        if pts.is_empty() {
                            return Err("Punktmuster: Punkte skizzieren oder Bezugspunkte wählen.".into());
                        }
                        // a point at the leader carries the leader itself
                        let tol = (self.topo().bbox.diagonal() * 1e-6).max(1e-6);
                        for p in pts {
                            if (p - anchor).length() > tol {
                                xf.push(Xform::translation(fr.dir_to_world(p - anchor)));
                            }
                        }
                    }
                    PatternKind::Reference => {
                        let (rid, followed, rpid) = self.followed_pattern(d, fid)?;
                        let sources: Vec<u64> = match self.data.feature(rpid).map(|f| &f.kind) {
                            Some(FeatureKind::Pattern(p)) => p.features.clone(),
                            _ => vec![],
                        };
                        // every instance's moved references must lie on the part (they carry no
                        // owner, so nothing else would stop them binding to another edge/face)
                        for src in &d.features {
                            let leader = self.data.feature(*src).ok_or("Das Ausgangs-KE wurde gelöscht.")?.kind.clone();
                            for (l, x) in followed.iter().filter(|(l, _)| !d.excluded.contains(l)) {
                                let kind = moved_refs(&leader, x, &sources, rpid)?;
                                if let Some(what) = self.missing_moved_ref(&kind) {
                                    return Err(format!("Instanz {} (nach Muster {}): an der Stelle der gefolgten Instanz gibt es keine passende {}.", l[0], rid, what));
                                }
                            }
                        }
                        let all_tools = d.features.iter().all(|s| self.res.tools.contains_key(s));
                        if !all_tools {
                            // rounds, chamfers and other features without a tool body: each
                            // instance is the leader again on the moved references
                            if d.excluded.contains(&[1, 1]) {
                                return Err("Das Ausgangs-KE eines Musters kann nicht ausgelassen werden.".into());
                            }
                            self.res.pattern_instances.insert(fid, followed.iter().map(|(l, _)| (*l, !d.excluded.contains(l))).collect());
                            for src in &d.features {
                                let leader = self.data.feature(*src).ok_or("Das Ausgangs-KE wurde gelöscht.")?.clone();
                                for (l, x) in followed.iter().filter(|(l, _)| !d.excluded.contains(l)) {
                                    let kind = moved_refs(&leader.kind, x, &sources, rpid)?;
                                    self.topo = None;
                                    let inst = Feature { id: fid, name: format!("{}[{}]", f.name, l[0]), suppressed: false, hidden: false, kind };
                                    self.apply(&inst).map_err(|e| format!("Instanz {} (nach Muster {}): {}", l[0], rid, e))?;
                                }
                            }
                            self.res.pattern_xforms.insert(fid, followed.iter().filter(|(l, _)| !d.excluded.contains(l)).cloned().collect());
                            return Ok(());
                        }
                        for (l, x) in followed {
                            labels.push(l);
                            xf.push(x);
                        }
                    }
                    PatternKind::Direction => {
                        let (_, u1) = self.axis(&d.dir1)?;
                        let n1 = self.e(&d.count1)?.round().max(1.0) as usize;
                        let s1 = self.e(&d.spacing1)?;
                        let (mut n2, mut s2, mut u2) = (1usize, 0.0, V3::ZERO);
                        if d.use_dir2 {
                            u2 = self.axis(&d.dir2)?.1;
                            n2 = self.e(&d.count2)?.round().max(1.0) as usize;
                            s2 = self.e(&d.spacing2)?;
                        }
                        for i in 0..n1 {
                            for j in 0..n2 {
                                if i != 0 || j != 0 {
                                    xf.push(Xform::translation(u1 * (s1 * i as f64) + u2 * (s2 * j as f64)));
                                    labels.push([i as u32 + 1, j as u32 + 1]);
                                }
                            }
                        }
                    }
                    PatternKind::Axis => {
                        let (a, u) = self.axis(&d.axis)?;
                        let n = self.e(&d.axis_count)?.round().max(1.0) as usize;
                        let step = self.e(&d.axis_angle)?.to_radians();
                        for k in 1..n {
                            xf.push(Xform::rotation(a, safe_norm(u, V3::Y), step * k as f64));
                        }
                    }
                    PatternKind::Table => {
                        if d.table.is_empty() {
                            return Err("Die Mustertabelle ist leer.".into());
                        }
                        for r in &d.table {
                            xf.push(Xform::translation(V3::new(r[0], r[1], r[2])));
                        }
                    }
                    PatternKind::Fill | PatternKind::Curve => {
                        let fr = self.plane(&d.sketch_plane).map_err(|_| "Zuerst den Füllbereich / die Kurve auf einer Ebene skizzieren.".to_string())?;
                        let sk = self.prepare(&d.sketch)?;
                        let leader =
                            d.features.first().and_then(|s| self.res.tools.get(s)).map(|t| csg::bbox(&t.polys).center()).ok_or("Das gemusterte KE hat keine Geometrie.")?;
                        let l = fr.to_local(leader);
                        if d.kind == PatternKind::Fill {
                            let regions = sk.profile_regions()?;
                            let s = self.e(&d.fill_spacing)?;
                            if s <= 0.0 {
                                return Err("Der Füllabstand muss positiv sein.".into());
                            }
                            let margin = self.e(&d.fill_margin)?;
                            let rot = self.e(&d.fill_rotation)?.to_radians();
                            let mut lo = V2::splat(f64::INFINITY);
                            let mut hi = V2::splat(f64::NEG_INFINITY);
                            for r in &regions {
                                for p in &r.outer.pts {
                                    lo = lo.min(*p);
                                    hi = hi.max(*p);
                                }
                            }
                            let reach = (hi - l).length().max((lo - l).length()).max((V2::new(lo.x, hi.y) - l).length()).max((V2::new(hi.x, lo.y) - l).length());
                            let edge_dist = |g: V2| -> f64 {
                                let mut best = f64::INFINITY;
                                for r in &regions {
                                    for lp in std::iter::once(&r.outer).chain(r.holes.iter()) {
                                        let n = lp.pts.len();
                                        for k in 0..n {
                                            best = best.min(dist_point_segment2(g, lp.pts[k], lp.pts[(k + 1) % n]));
                                        }
                                    }
                                }
                                best
                            };
                            for off in d.fill_grid.points(s, rot, reach) {
                                let g = l + off;
                                let inside = regions.iter().any(|r| point_in_polygon2(g, &r.outer.pts) && !r.holes.iter().any(|h| point_in_polygon2(g, &h.pts)));
                                if inside && (margin <= 0.0 || edge_dist(g) >= margin) {
                                    xf.push(Xform::translation(fr.dir_to_world(off)));
                                    if xf.len() > 400 {
                                        break;
                                    }
                                }
                            }
                        } else {
                            let (mut pts, closed) = sk.trajectory()?;
                            if closed {
                                pts.push(pts[0]);
                            }
                            let mut acc = vec![0.0];
                            for k in 1..pts.len() {
                                let x = acc[k - 1] + (pts[k] - pts[k - 1]).length();
                                acc.push(x);
                            }
                            let total = *acc.last().unwrap();
                            if total <= 1e-9 {
                                return Err("Die Musterkurve ist zu kurz.".into());
                            }
                            let eval = |s: f64| -> (V2, V2) {
                                let k = acc.iter().position(|a| *a >= s).unwrap_or(acc.len() - 1).max(1);
                                let seg = acc[k] - acc[k - 1];
                                let t = if seg > 0.0 { (s - acc[k - 1]) / seg } else { 0.0 };
                                (pts[k - 1] + (pts[k] - pts[k - 1]) * t, safe_norm2(pts[k] - pts[k - 1], V2::X))
                            };
                            let params: Vec<f64> = if d.curve_by_spacing {
                                let sp = self.e(&d.curve_spacing)?;
                                if sp <= 0.0 {
                                    return Err("Der Kurvenabstand muss positiv sein.".into());
                                }
                                (1..).map(|k| k as f64 * sp).take_while(|s| *s <= total + 1e-9).take(400).collect()
                            } else {
                                let n = self.e(&d.curve_count)?.round().max(2.0) as usize;
                                if closed {
                                    (1..n).map(|k| total * k as f64 / n as f64).collect()
                                } else {
                                    (1..n).map(|k| total * k as f64 / (n - 1) as f64).collect()
                                }
                            };
                            let (p0, t0) = eval(0.0);
                            for s in params {
                                let (p, t) = eval(s);
                                let delta = fr.dir_to_world(p - p0);
                                if d.curve_follow {
                                    let ang = cross2(t0, t).atan2(t0.dot(t));
                                    let r = Xform::rotation(fr.to_world(p0), fr.z(), ang);
                                    xf.push(Xform { m: r.m, t: r.t + delta });
                                } else {
                                    xf.push(Xform::translation(delta));
                                }
                            }
                        }
                    }
                }
                if labels.len() != xf.len() {
                    labels = (0..xf.len()).map(|n| [n as u32 + 2, 1]).collect();
                }
                if d.excluded.contains(&[1, 1]) {
                    return Err("Das Ausgangs-KE eines Musters kann nicht ausgelassen werden.".into());
                }
                self.res.pattern_instances.insert(fid, labels.iter().map(|l| (*l, !d.excluded.contains(l))).collect());
                self.res.pattern_xforms.insert(fid, xf.iter().zip(&labels).filter(|(_, l)| !d.excluded.contains(l)).map(|(x, l)| (*l, *x)).collect());
                let xf: Vec<Xform> = xf.into_iter().zip(&labels).filter(|(_, l)| !d.excluded.contains(l)).map(|(x, _)| x).collect();
                if xf.len() > 400 {
                    return Err("Das Muster hat zu viele Elemente (max. 400).".into());
                }
                let mut cur = self.polys.clone();
                let mut copies = vec![];
                let mut instances: Vec<(u64, Xform, HashMap<u32, u32>, Vec<CPolygon>, Op)> = vec![];
                let mut op = Op::Add;
                let mut k = 0;
                for src in &d.features {
                    let tool = self.res.tools.get(src).cloned().ok_or("Nur Volumen-KEs (Profil, Drehen, Zug, Verbund, Bohrung) können gemustert werden.")?;
                    op = tool.op;
                    for x in &xf {
                        let copy = self.retag_moved(tool.polys.iter().map(|p| p.transformed(x)).collect(), fid, x);
                        // the copy's tags, for its exact body
                        let map: HashMap<u32, u32> = tool.polys.iter().zip(&copy).map(|(a, b)| (a.tag, b.tag)).collect();
                        instances.push((*src, *x, map, copy.clone(), tool.op));
                        copies.extend(copy);
                    }
                    let src_cos: Vec<Cosmetic> = self.res.cosmetics.iter().filter(|c| c.feature == *src).cloned().collect();
                    for c in src_cos {
                        for x in &xf {
                            self.res.cosmetics.push(Cosmetic { feature: fid, base: x.point(c.base), dir: x.vector(c.dir), ..c.clone() });
                        }
                    }
                    // copies carry the axes of holes and revolves (extruded arcs keep a single axis, as in Creo)
                    let carries = self.data.feature(*src).map(|f| matches!(f.kind, FeatureKind::Hole(_) | FeatureKind::Revolve(_))).unwrap_or(false);
                    let src_axes: Vec<AxisInfo> = if carries { self.axes.values().filter(|a| a.feature == *src).cloned().collect() } else { vec![] };
                    for a in src_axes {
                        for x in &xf {
                            k += 1;
                            self.add_axis(fid, k, x.point(a.point), x.vector(a.dir));
                        }
                    }
                }
                // on the exact bodies when the solid and every source have one; else each
                // instance on the polygons (small next to the growing solid: cut only where it
                // is, so instances that do not touch keep their polygons whole)
                match self.exact_pattern(&instances) {
                    Some(p) => {
                        self.res.exact_booleans.push(fid);
                        cur = p;
                    }
                    None => {
                        self.tags.solid = None;
                        for (_, _, _, copy, op) in &instances {
                            cur = if *op == Op::Cut { csg::subtract_local(&cur, copy) } else { csg::union_local(&cur, copy) };
                        }
                    }
                }
                self.res.tools.insert(fid, ToolBody { polys: copies, op });
                self.set_polys(cur);
            }
            FeatureKind::Import(d) => {
                if let Some(polys) = d.body.as_deref().and_then(|b| self.imported_solid(b, fid)) {
                    return self.apply_tool(polys, false, fid);
                }
                // one surface tag per imported face so faces stay selectable
                let mut polys = vec![];
                // faceted cylinders and rounds: their strips share one tag (one curved face)
                let groups = super::flex::import_surface_groups(&d.faces);
                let mut group_tag: HashMap<usize, u32> = HashMap::new();
                for (fi, face) in d.faces.iter().enumerate() {
                    let tag = match group_tag.get(&groups[fi]) {
                        Some(&t) => t,
                        None => {
                            let t = self.tags.next(fid);
                            group_tag.insert(groups[fi], t);
                            t
                        }
                    };
                    for t in &face.t {
                        let vx = |i: u32| {
                            face.v
                                .get(i as usize)
                                .map(|q| crate::kernel::csg::CVertex { p: V3::new(q[0] as f64, q[1] as f64, q[2] as f64), n: V3::new(q[3] as f64, q[4] as f64, q[5] as f64) })
                        };
                        let (Some(a), Some(b), Some(c)) = (vx(t[0]), vx(t[1]), vx(t[2])) else { continue };
                        if let Some(p) = CPolygon::new(vec![a, b, c], tag) {
                            polys.push(p);
                        }
                    }
                }
                if polys.is_empty() {
                    return Err("Die importierte Datei enthält keine Geometrie.".into());
                }
                self.apply_tool(polys, false, fid)?;
            }
            FeatureKind::DatumCsys(d) => {
                let o = V3::new(self.e(&d.x)?, self.e(&d.y)?, self.e(&d.z)?);
                let frame = csys_frame(o, self.e(&d.rx)?, self.e(&d.ry)?, self.e(&d.rz)?);
                self.res.csys.push(CsysInfo { id: fid, name: f.name.clone(), frame });
            }
            FeatureKind::Surface(d) => {
                let d = d.clone();
                self.apply_surface(&d, fid)?;
            }
            FeatureKind::Body(d) => {
                let d = d.clone();
                self.apply_body(&d, fid)?;
            }
            FeatureKind::Curve(d) => {
                if d.points.len() < 2 {
                    return Err("Mindestens zwei Bezugspunkte wählen.".into());
                }
                let pts: Vec<V3> =
                    d.points.iter().map(|id| self.res.points.iter().find(|p| p.id == *id).map(|p| p.p).ok_or("Ein Bezugspunkt der Kurve fehlt.")).collect::<Result<_, _>>()?;
                let line = if d.spline && pts.len() > 2 { catmull_rom3(&pts, 24) } else { pts };
                self.res.curves.push(CurveInfo { feature: fid, polylines: vec![line] });
            }
            FeatureKind::Rib(d) => {
                let frame = self.plane(&d.plane)?;
                let s = self.prepare(&d.sketch)?;
                if self.polys.is_empty() {
                    return Err("Eine Rippe benötigt ein vorhandenes Volumen.".into());
                }
                let th = self.e(&d.thickness)?;
                if th <= 0.0 {
                    return Err("Die Dicke muss positiv sein.".into());
                }
                if d.trajectory {
                    // Rippenleitkurve: the sketched path, seen from above, is given the rib's
                    // thickness and grows from the sketch plane down to the model
                    let regions = thin_regions(&s, th)?;
                    let t = self.topo();
                    let sg = if d.flip { 1.0 } else { -1.0 };
                    let dir = frame.z() * sg;
                    let mut depth: Option<f64> = None;
                    for r in &regions {
                        for p in r.outer.pts.iter().step_by((r.outer.pts.len() / 64).max(1)) {
                            if let Some(h) = t.ray_first_hit(frame.to_world(*p), dir, 1e-4) {
                                depth = Some(depth.map_or(h, |b: f64| b.max(h)));
                            }
                        }
                    }
                    let depth =
                        depth.ok_or("Die Rippenleitkurve liegt nicht über dem Modell: die Skizze auf eine Ebene oberhalb der Geometrie legen (oder die Seite umkehren).")?;
                    let (z0, z1) = if sg > 0.0 { (0.0, depth) } else { (-depth, 0.0) };
                    let tool = builders::extrude(&regions, &frame, z0, z1, 0.0, &mut self.tags, fid);
                    return self.apply_tool(tool, false, fid);
                }
                let (pts, closed) = s.trajectory()?;
                if closed {
                    return Err("Die Rippenskizze muss eine offene Kette sein.".into());
                }
                let t = self.topo();
                let region = rib_region(&t, &frame, &pts, d.flip)?;
                let (z0, z1) = match d.side {
                    1 => (0.0, th),
                    2 => (-th, 0.0),
                    _ => (-th / 2.0, th / 2.0),
                };
                let tool = builders::extrude(&[region], &frame, z0, z1, 0.0, &mut self.tags, fid);
                self.apply_tool(tool, false, fid)?;
            }
            FeatureKind::Helix(d) => {
                let frame = self.plane(&d.plane)?;
                let prof = self.prepare(&d.profile)?;
                let (ap, au) = prof.centerline_axis().ok_or("Im Profil eine Mittellinie als Spiralachse skizzieren.")?;
                let (pp, closed) = prof.trajectory()?;
                if closed {
                    return Err("Das Spiralzugprofil muss eine offene Kette sein.".into());
                }
                let mut samples: Vec<(f64, f64)> = pp.iter().map(|p| ((*p - ap).dot(au), cross2(au, *p - ap))).collect();
                if samples[0].0 > samples[samples.len() - 1].0 {
                    samples.reverse();
                }
                if samples.windows(2).any(|w| w[1].0 < w[0].0 - 1e-9) {
                    return Err("Das Profil muss entlang der Achse stetig fortschreiten.".into());
                }
                let side = samples.iter().map(|q| q.1).find(|r| r.abs() > 1e-9).map(f64::signum).ok_or("Das Profil darf nicht auf der Achse liegen.")?;
                if samples.iter().any(|q| q.1 * side < -1e-9) {
                    return Err("Das Profil muss auf einer Seite der Achse liegen.".into());
                }
                let (s0, len) = (samples[0].0, samples[samples.len() - 1].0 - samples[0].0);
                if len <= 1e-6 {
                    return Err("Das Profil muss eine Länge entlang der Achse haben.".into());
                }
                let pitch = self.e(&d.pitch)?;
                if pitch <= 0.0 {
                    return Err("Die Steigung muss positiv sein.".into());
                }
                let sec = self.prepare(&d.section)?;
                let regions = sec.profile_regions()?;
                let (mut amin, mut amax) = (f64::INFINITY, f64::NEG_INFINITY);
                for r in &regions {
                    for p in &r.outer.pts {
                        let a = (*p - ap).dot(au);
                        amin = amin.min(a);
                        amax = amax.max(a);
                    }
                }
                let mut pts = vec![(0.0, pitch)];
                for p in &d.pitch_points {
                    let (at, v) = (self.e(&p.at)?, self.e(&p.pitch)?);
                    if v <= 0.0 {
                        return Err("Variable Steigung: jede Steigung muss positiv sein.".into());
                    }
                    if at < 0.0 || at > len + 1e-9 {
                        return Err(format!("Variable Steigung: der Punkt bei {} liegt nicht auf dem Profil (0 … {}).", fmt_num(at, 3), fmt_num(len, 3)));
                    }
                    pts.push((at, v));
                }
                pts.sort_by(|a, b| a.0.total_cmp(&b.0));
                if pts.windows(2).any(|w| w[1].0 - w[0].0 < 1e-9) {
                    if pts.windows(2).any(|w| w[1].0 - w[0].0 < 1e-9 && (w[1].1 - w[0].1).abs() > 1e-12) {
                        return Err("Variable Steigung: zwei verschiedene Steigungen an derselben Stelle.".into());
                    }
                    pts.dedup_by(|b, a| b.0 - a.0 < 1e-9);
                }
                let min_pitch = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
                if !d.volume && amax - amin >= min_pitch {
                    return Err("Der Querschnitt ist höher als die Steigung — die Windungen würden sich überschneiden.".into());
                }
                let radius = |a: f64| -> f64 {
                    let k = samples.iter().position(|q| q.0 >= a).unwrap_or(samples.len() - 1).max(1);
                    let (q0, q1) = (samples[k - 1], samples[k]);
                    let t = if q1.0 - q0.0 > 1e-12 { ((a - q0.0) / (q1.0 - q0.0)).clamp(0.0, 1.0) } else { 1.0 };
                    (q0.1 + (q1.1 - q0.1) * t).abs()
                };
                let turns = helix_angle(&pts, len) / std::f64::consts::TAU;
                let steps = ((turns * 36.0).ceil() as usize).clamp(8, 3600);
                let (base, axis) = (frame.to_world(ap), frame.dir_to_world(au));
                let radial = frame.dir_to_world(perp_left(au));
                let hand = if d.left_handed { -1.0 } else { 1.0 };
                let r0 = radius(s0);
                let mut rings: Vec<Box<dyn Fn(V2) -> V3>> = Vec::with_capacity(steps + 1);
                for k in 0..=steps {
                    let da = len * k as f64 / steps as f64;
                    let rot = rotate_vec(radial, axis, hand * helix_angle(&pts, da));
                    let dr = side * (radius(s0 + da) - r0);
                    rings.push(Box::new(move |q: V2| {
                        let (a, r) = ((q - ap).dot(au), cross2(au, q - ap));
                        base + axis * (a + da) + rot * (r + dr)
                    }));
                }
                if d.volume {
                    let tool = self.volume_helix_tool(&sec, &regions, &frame)?;
                    // poses: at least 36 per turn and small enough that the tool's points move on
                    // chords within 1 % of the tool size of their arcs
                    let mut tb = crate::kernel::math::BBox::default();
                    tool.iter().for_each(|p| tb.add(*p));
                    let rho = tool.iter().map(|p| {
                        let v = *p - base;
                        (v - axis * v.dot(axis)).length()
                    }).fold(0.0, f64::max);
                    let size = tb.diagonal().max(1e-9);
                    let dphi = 2.0 * (1.0 - (1e-2 * size / rho.max(1e-9)).min(1.0)).acos();
                    let per_turn = ((std::f64::consts::TAU / dphi.max(1e-6)).ceil() as usize).max(36);
                    let vsteps = ((turns * per_turn as f64).ceil() as usize).clamp(2, 4000);
                    let mut poses = Vec::with_capacity(vsteps + 1);
                    for k in 0..=vsteps {
                        let da = len * k as f64 / vsteps as f64;
                        let phi = hand * helix_angle(&pts, da);
                        let dr = side * (radius(s0 + da) - r0);
                        let m = glam::DMat3::from_axis_angle(axis, phi);
                        let t = base - m * base + axis * da + m * radial * dr;
                        poses.push(Xform { m, t });
                    }
                    let swept = builders::convex_sweep(&tool, &poses, &mut self.tags, fid).ok_or("Der Werkzeugkörper ließ sich nicht entlang der Spirale führen.")?;
                    self.apply_tool(swept, d.remove, fid)?;
                    self.add_axis(fid, 1, base, axis);
                    return Ok(());
                }
                let tool = builders::loft(&regions, &rings, false, &mut self.tags, fid);
                self.apply_tool(tool, d.remove, fid)?;
                self.add_axis(fid, 1, base, axis);
            }
            FeatureKind::Thread(d) => {
                let fr = d.face.ok_or("Eine zylindrische Fläche für das Gewinde wählen.")?;
                let t = self.topo();
                let fi = t.match_surface_ref(&fr).ok_or("Die Gewindefläche wurde nicht gefunden.")?;
                let (start, dir, wall, full, internal) = thread_cylinder(&t, fi, d.flip).ok_or("Die gewählte Fläche ist nicht zylindrisch.")?;
                let (dia, pitch) = (self.e(&d.diameter)?, self.e(&d.pitch)?);
                if dia <= 0.0 || pitch <= 0.0 {
                    return Err("Durchmesser und Steigung müssen positiv sein.".into());
                }
                let len = self.e(&d.length)?;
                if len <= 0.0 {
                    return Err("Die Gewindelänge muss positiv sein.".into());
                }
                self.res.cosmetics.push(Cosmetic { feature: fid, base: start, dir, radius: dia / 2.0, length: len.min(full), label: thread_label(dia, pitch), pitch, wall, internal });
            }
            FeatureKind::Mirror(d) => {
                let frame = self.plane(&d.plane)?;
                let x = Xform::mirror(&frame);
                if d.features.is_empty() {
                    if self.polys.is_empty() {
                        return Err("Nichts zu spiegeln.".into());
                    }
                    let new = match self.exact_mirror_solid(&x) {
                        Some(p) => {
                            self.res.exact_booleans.push(fid);
                            p
                        }
                        None => {
                            self.tags.solid = None;
                            let copy: Vec<CPolygon> = self.polys.iter().map(|p| p.transformed(&x)).collect();
                            csg::union(&self.polys, &copy)
                        }
                    };
                    self.set_polys(new);
                } else {
                    let mut cur = self.polys.clone();
                    let mut instances: Vec<(u64, Xform, HashMap<u32, u32>, Vec<CPolygon>, Op)> = vec![];
                    for src in &d.features {
                        let tool = self.res.tools.get(src).cloned().ok_or("Das gespiegelte KE hat keine Geometrie.")?;
                        let copy = self.retag_moved(tool.polys.iter().map(|p| p.transformed(&x)).collect(), fid, &x);
                        let map: HashMap<u32, u32> = tool.polys.iter().zip(&copy).map(|(a, b)| (a.tag, b.tag)).collect();
                        instances.push((*src, x, map, copy, tool.op));
                        let src_cos: Vec<Cosmetic> = self.res.cosmetics.iter().filter(|c| c.feature == *src).cloned().collect();
                        for c in src_cos {
                            self.res.cosmetics.push(Cosmetic { feature: fid, base: x.point(c.base), dir: x.vector(c.dir), ..c });
                        }
                    }
                    match self.exact_pattern(&instances) {
                        Some(p) => {
                            self.res.exact_booleans.push(fid);
                            cur = p;
                        }
                        None => {
                            self.tags.solid = None;
                            for (_, _, _, copy, op) in &instances {
                                cur = if *op == Op::Cut { csg::subtract(&cur, copy) } else { csg::union(&cur, copy) };
                            }
                        }
                    }
                    self.set_polys(cur);
                }
            }
            FeatureKind::Flex(d) => self.flex(fid, d)?,
            FeatureKind::Sheet(d) => self.sheet(fid, d)?,
        }
        Ok(())
    }

    /// Flexible Modellierung: the faces are found again in this regeneration and edited.
    /// Blech: applies a sheet metal feature and replaces the solid with the folded sheet.
    fn sheet(&mut self, fid: u64, d: &crate::model::sheet::SheetDef) -> Result<(), String> {
        use crate::model::sheet::{self, SheetOp};
        let mut sketch = None;
        let mut frame = Frame::WORLD;
        if let SheetOp::Wall(w) = &d.op {
            match w.sketch_ref {
                Some(id) => match self.data.feature(id).map(|f| &f.kind) {
                    Some(FeatureKind::Sketch(sd)) => {
                        frame = self.plane(&sd.plane)?;
                        sketch = Some(self.prepare(&sd.sketch)?);
                    }
                    _ => return Err("Die Skizze der Wand fehlt.".into()),
                },
                None => frame = self.plane(&w.plane)?,
            }
            self.res.frames.insert(fid, frame);
        }
        let vars = self.vars.clone();
        let inp = sheet::Inputs { vars: &vars, frame, sketch: sketch.as_ref() };
        let body = sheet::apply(self.res.sheet.as_ref(), d, fid, &inp)?;
        let polys = sheet::mesh(&body, &mut self.tags)?;
        self.res.sheet = Some(body);
        self.set_polys(polys);
        Ok(())
    }

    fn flex(&mut self, fid: u64, d: &FlexDef) -> Result<(), String> {
        use super::flex::{self, Edit};
        if self.polys.is_empty() {
            return Err("Es gibt noch keinen Volumenkörper zum Bearbeiten.".into());
        }
        // only the current body is edited
        let t = if self.bodies.len() > 1 { Arc::new(self.owned_topo(&self.polys)) } else { self.topo() };
        let set = flex::find_faces(&t, &d.faces)?;
        let axis = |k: FlexDir| -> V3 {
            match k {
                FlexDir::Normal => {
                    let f = &t.faces[set[0]];
                    if f.planar {
                        f.normal
                    } else {
                        t.surface_ref(set[0]).normal
                    }
                }
                FlexDir::X => V3::X,
                FlexDir::Y => V3::Y,
                FlexDir::Z => V3::Z,
            }
        };
        let edit = match d.op {
            FlexOp::Move => {
                let dist = self.e(&d.distance)?;
                let rot = match d.rot_axis {
                    Some(a) => {
                        let ang = self.e(&d.angle)?;
                        (ang.abs() > 1e-12).then(|| (axis(a), ang.to_radians()))
                    }
                    None => None,
                };
                Edit::Move { shift: axis(d.dir) * dist, rot }
            }
            FlexOp::Offset => Edit::Offset(self.e(&d.distance)?),
            FlexOp::Modify => Edit::Modify(self.e(&d.distance)?),
            FlexOp::Replace => {
                let fr = self.plane(&d.target).map_err(|_| "Die Zielebene wählen (Bezugsebene oder ebene Fläche).".to_string())?;
                let n = fr.z();
                Edit::Replace { n, w: n.dot(fr.origin) }
            }
            FlexOp::Remove => Edit::Remove,
            FlexOp::Mirror => {
                let fr = self.plane(&d.target).map_err(|_| "Die Spiegelebene wählen.".to_string())?;
                Edit::Copy(vec![Xform::mirror(&fr)])
            }
            FlexOp::Pattern => {
                let n = self.e(&d.count)?.round();
                if !(1.0..=200.0).contains(&n) {
                    return Err("Die Anzahl muss zwischen 1 und 200 liegen.".into());
                }
                let step = self.e(&d.distance)?;
                if step.abs() < 1e-9 {
                    return Err("Der Abstand darf nicht 0 sein.".into());
                }
                let u = axis(d.dir);
                Edit::Copy((1..n as usize).map(|i| Xform::translation(u * (step * i as f64))).collect())
            }
        };
        let tag = self.tags.next(fid);
        let data = self.data;
        let soft: HashSet<u32> = self.tags.owner.iter().filter(|(_, id)| data.feature(**id).is_some_and(|f| matches!(f.kind, FeatureKind::Round(_)))).map(|(t, _)| *t).collect();
        let out = flex::apply(&self.polys, &t, &set, &edit, tag, &soft)?;
        self.set_polys(out);
        Ok(())
    }
}

/// Thin-wall regions: each profile curve thickened symmetrically.
/// The parts of `regions` on the `side` (sign of `cross2(au, p - ap)`) of the axis line.
fn clip_regions_to_side(regions: Vec<crate::sketch::sketch::ProfileRegion>, ap: V2, au: V2, side: f64, tol: f64) -> Vec<crate::sketch::sketch::ProfileRegion> {
    use crate::sketch::sketch::ProfileRegion;
    let f = |p: V2| cross2(au, p - ap) * side;
    let clip = |pts: &[V2]| -> Vec<V2> {
        let n = pts.len();
        let mut out = vec![];
        for i in 0..n {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let (fa, fb) = (f(a), f(b));
            if fa >= 0.0 {
                out.push(a);
            }
            if (fa > 0.0 && fb < 0.0) || (fa < 0.0 && fb > 0.0) {
                let t = fa / (fa - fb);
                // put the cut point exactly on the axis
                let q = a + (b - a) * t;
                out.push(ap + au * au.dot(q - ap));
            }
        }
        out.dedup_by(|a, b| (*a - *b).length() < tol);
        if out.len() > 1 && (out[0] - out[out.len() - 1]).length() < tol {
            out.pop();
        }
        out
    };
    let area = |p: &[V2]| 0.5 * (0..p.len()).map(|i| p[i].perp_dot(p[(i + 1) % p.len()])).sum::<f64>();
    let mut out = vec![];
    for r in regions {
        if r.outer.pts.iter().all(|p| f(*p) >= -tol) {
            out.push(r);
            continue;
        }
        let o = clip(&r.outer.pts);
        if o.len() < 3 || area(&o).abs() < tol * tol {
            continue;
        }
        let holes = r.holes.iter().map(|h| clip(&h.pts)).filter(|h| h.len() >= 3 && area(h).abs() > tol * tol).map(builders::simple_loop).collect();
        out.push(ProfileRegion { outer: builders::simple_loop(o), holes });
    }
    out
}

/// Dünn for a revolve: the sketch's chain(s) thickened by `t`, `left` of it on the left side
/// (0.5 centred), with mitred joins so a polyline gives one clean wall; a sketch that is not one
/// chain falls back to `thin_regions` (centred, piece by piece).
pub fn thin_chain_regions(s: &Sketch, t: f64, left: f64) -> Result<Vec<crate::sketch::sketch::ProfileRegion>, String> {
    use crate::sketch::sketch::ProfileRegion;
    let Ok((mut pts, closed)) = s.trajectory() else {
        if (left - 0.5).abs() > 1e-12 {
            return Err("„Dünn“ einseitig braucht eine zusammenhängende Kette.".into());
        }
        return thin_regions(s, t);
    };
    pts.dedup_by(|a, b| (*a - *b).length() < 1e-12);
    if closed && pts.len() > 2 && (pts[0] - pts[pts.len() - 1]).length() < 1e-12 {
        pts.pop();
    }
    let n = pts.len();
    if n < 2 {
        return Err("Die Skizze ist zu kurz für „Dünn“.".into());
    }
    let seg_n = |i: usize| safe_norm2(perp_left(pts[(i + 1) % n] - pts[i]), V2::Y);
    let nseg = if closed { n } else { n - 1 };
    // offset of every point by distance `dist` to the left, mitred
    let offset = |dist: f64| -> Vec<V2> {
        (0..n)
            .map(|i| {
                let (prev, next) = if closed {
                    (Some((i + n - 1) % n), Some(i))
                } else {
                    (if i > 0 { Some(i - 1) } else { None }, if i < nseg { Some(i) } else { None })
                };
                let nn = match (prev, next) {
                    (Some(a), Some(b)) => {
                        let (na, nb) = (seg_n(a), seg_n(b));
                        let m = safe_norm2(na + nb, na);
                        // mitre length, limited so a sharp turn does not spike
                        m / m.dot(na).max(0.25)
                    }
                    (Some(a), None) => seg_n(a),
                    (None, Some(b)) => seg_n(b),
                    (None, None) => V2::Y,
                };
                pts[i] + nn * dist
            })
            .collect()
    };
    let (l, r) = (offset(t * left), offset(-t * (1.0 - left)));
    if closed {
        let (mut a, mut b) = (l, r);
        if polygon_area2(&a).abs() < polygon_area2(&b).abs() {
            std::mem::swap(&mut a, &mut b);
        }
        if polygon_area2(&a) < 0.0 {
            a.reverse();
        }
        if polygon_area2(&b) > 0.0 {
            b.reverse();
        }
        return Ok(vec![ProfileRegion { outer: builders::simple_loop(a), holes: vec![builders::simple_loop(b)] }]);
    }
    let mut ring = r;
    ring.extend(l.into_iter().rev());
    ring.dedup_by(|a, b| (*a - *b).length() < 1e-12);
    if polygon_area2(&ring) < 0.0 {
        ring.reverse();
    }
    Ok(vec![ProfileRegion { outer: builders::simple_loop(ring), holes: vec![] }])
}

pub fn thin_regions(s: &Sketch, t: f64) -> Result<Vec<crate::sketch::sketch::ProfileRegion>, String> {
    use crate::sketch::sketch::{ProfileRegion, SkKind};
    let ents = s.profile_entities();
    if ents.is_empty() {
        return Err("Die Skizze ist leer.".into());
    }
    let mut out = vec![];
    for e in ents {
        let pts = s.sample(e, 64);
        if pts.len() < 2 {
            continue;
        }
        if e.kind == SkKind::Circle {
            let c = s.point(e.pts[0]);
            let outer: Vec<V2> = pts[..pts.len() - 1].iter().map(|p| c + safe_norm2(*p - c, V2::X) * (e.r + t / 2.0)).collect();
            let inner: Vec<V2> = pts[..pts.len() - 1].iter().rev().map(|p| c + safe_norm2(*p - c, V2::X) * (e.r - t / 2.0).max(0.001)).collect();
            out.push(ProfileRegion { outer: builders::simple_loop(outer), holes: vec![builders::simple_loop(inner)] });
            continue;
        }
        let n = pts.len();
        let (mut left, mut right) = (vec![], vec![]);
        for i in 0..n {
            let d = if i == 0 {
                pts[1] - pts[0]
            } else if i == n - 1 {
                pts[i] - pts[i - 1]
            } else {
                safe_norm2(pts[i + 1] - pts[i], V2::X) + safe_norm2(pts[i] - pts[i - 1], V2::X)
            };
            let nr = safe_norm2(perp_left(d), V2::Y);
            left.push(pts[i] + nr * t / 2.0);
            right.push(pts[i] - nr * t / 2.0);
        }
        left.reverse();
        let mut ring = right;
        ring.extend(left);
        if polygon_area2(&ring) < 0.0 {
            ring.reverse();
        }
        out.push(ProfileRegion { outer: builders::simple_loop(ring), holes: vec![] });
    }
    Ok(out)
}

/// Closed rib section: the sketched chain, then back along the points where the chain,
/// pushed towards the material side, meets the solid (slightly inside it so the rib fuses).
fn rib_region(t: &Topology, frame: &Frame, chain: &[V2], flip: bool) -> Result<crate::sketch::sketch::ProfileRegion, String> {
    let total: f64 = chain.windows(2).map(|w| (w[1] - w[0]).length()).sum();
    if total <= 1e-9 {
        return Err("Die Rippenskizze ist zu kurz.".into());
    }
    let step = total / 160.0;
    let mut pts = vec![chain[0]];
    for w in chain.windows(2) {
        let n = ((w[1] - w[0]).length() / step).ceil().max(1.0) as usize;
        for k in 1..=n {
            pts.push(w[0] + (w[1] - w[0]) * (k as f64 / n as f64));
        }
    }
    let m = pts.len();
    let normal = |i: usize| safe_norm2(perp_left(pts[(i + 1).min(m - 1)] - pts[i.saturating_sub(1)]), V2::Y);
    let overlap = step * 2.0;
    let cast = |sg: f64| -> Option<(Vec<V2>, f64)> {
        let mut out = Vec::with_capacity(m);
        let mut sum = 0.0;
        for i in 0..m {
            let n = normal(i) * sg;
            let h = t.ray_first_hit(frame.to_world(pts[i]), frame.dir_to_world(n), 1e-6)?;
            sum += h;
            out.push(pts[i] + n * (h + overlap));
        }
        Some((out, sum))
    };
    let (a, b) = (cast(1.0), cast(-1.0));
    // the material side is the one where the chain closes against the solid (the nearer one)
    let pick = match (a, b) {
        (Some(a), Some(b)) => {
            if (a.1 <= b.1) != flip {
                a
            } else {
                b
            }
        }
        (Some(a), None) => {
            if flip {
                return Err("Auf der anderen Seite der Skizze liegt kein Volumen.".into());
            } else {
                a
            }
        }
        (None, Some(b)) => {
            if flip {
                return Err("Auf der anderen Seite der Skizze liegt kein Volumen.".into());
            } else {
                b
            }
        }
        (None, None) => return Err("Die Rippe kann nicht an das Volumen angeschlossen werden — die Enden der Skizze müssen das Volumen berühren.".into()),
    };
    let mut ring = pts.clone();
    ring.extend(pick.0.into_iter().rev());
    if polygon_area2(&ring) < 0.0 {
        ring.reverse();
    }
    Ok(crate::sketch::sketch::ProfileRegion { outer: builders::simple_loop(ring), holes: vec![] })
}

/// Catmull-Rom spline through 3D points, `per_seg` samples per segment.
pub fn catmull_rom3(p: &[V3], per_seg: usize) -> Vec<V3> {
    let n = p.len();
    let g = |i: i64| p[i.clamp(0, n as i64 - 1) as usize];
    let mut out = vec![];
    for i in 0..n - 1 {
        let (p0, p1, p2, p3) = (g(i as i64 - 1), g(i as i64), g(i as i64 + 1), g(i as i64 + 2));
        for k in 0..per_seg {
            let t = k as f64 / per_seg as f64;
            let (t2, t3) = (t * t, t * t * t);
            out.push((p1 * 2.0 + (p2 - p0) * t + (p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3) * t2 + (p1 * 3.0 - p0 - p2 * 3.0 + p3) * t3) * 0.5);
        }
    }
    out.push(p[n - 1]);
    out
}

/// Zug-Verbund: section `a` at the start of `path` blending into section `b` at its end.
fn swept_blend(a: &[V2], b: &[V2], path: &[V3], start: &Frame, tag: u32) -> Result<Vec<CPolygon>, String> {
    use crate::model::surfaces as sf;
    const N: usize = 48;
    let rings = builders::sweep_rings(path, false, start);
    // both loops resampled from the point nearest their +x direction, wound the same way
    let prep = |l: &[V2]| -> Vec<V2> {
        let c = l.iter().fold(V2::ZERO, |s, p| s + *p) / l.len() as f64;
        let area: f64 = (0..l.len())
            .map(|i| {
                let (p, q) = (l[i], l[(i + 1) % l.len()]);
                p.x * q.y - q.x * p.y
            })
            .sum();
        let mut pts: Vec<V2> = if area < 0.0 { l.iter().rev().copied().collect() } else { l.to_vec() };
        let ang = |p: V2| {
            let v = p - c;
            v.y.atan2(v.x).abs()
        };
        let k = (0..pts.len()).min_by(|i, j| ang(pts[*i]).partial_cmp(&ang(pts[*j])).unwrap()).unwrap_or(0);
        pts.rotate_left(k);
        pts.push(pts[0]);
        let p3: Vec<V3> = pts.iter().map(|p| V3::new(p.x, p.y, 0.0)).collect();
        let mut r: Vec<V2> = sf::resample(&p3, N + 1).iter().map(|p| V2::new(p.x, p.y)).collect();
        r.pop();
        r
    };
    if a.len() < 3 || b.len() < 3 {
        return Err("Beide Querschnitte müssen geschlossen sein.".into());
    }
    let (sa, sb) = (prep(a), prep(b));
    let n = rings.len();
    let stations: Vec<Vec<V3>> = (0..n)
        .map(|k| {
            let t = k as f64 / (n - 1).max(1) as f64;
            (0..N).map(|i| rings[k](sa[i] * (1.0 - t) + sb[i] * t)).collect()
        })
        .collect();
    let mut out = vec![];
    for k in 0..n - 1 {
        for i in 0..N {
            let j = (i + 1) % N;
            let q = [stations[k][i], stations[k][j], stations[k + 1][j], stations[k + 1][i]];
            out.extend(sf::tris(&q, tag, V3::ZERO));
        }
    }
    // caps face back along the path at the start and forward at the end; the side quads keep
    // the sections' common winding, so one global flip makes the solid point outward
    let (d0, d1) = (path[1] - path[0], path[n - 1] - path[n - 2]);
    for (st, sec, facing) in [(&stations[0], &sa, -d0), (&stations[n - 1], &sb, d1)] {
        for t in crate::kernel::triangulate::triangulate(sec, &[]) {
            if let Some(mut p) = sf::poly(&[st[t[0]], st[t[1]], st[t[2]]], tag) {
                if p.plane.n.dot(facing) < 0.0 {
                    p.flip();
                }
                out.push(p);
            }
        }
    }
    let side_out = {
        let p = &out[0];
        let c = stations[0].iter().chain(stations[1].iter()).fold(V3::ZERO, |s, q| s + *q) / (2 * N) as f64;
        p.plane.n.dot(p.centroid() - c) >= 0.0
    };
    // flip the sides if they point inward
    let caps = 2 * (N - 2);
    let k = out.len() - caps.min(out.len());
    if !side_out {
        for p in out.iter_mut().take(k) {
            p.flip();
        }
    }
    Ok(out)
}

/// Eckfase: a tetrahedron cutting the corner shared by the given edges, `d` along each edge.
fn corner_tool(t: &Topology, edges: &[EdgeRef], d: f64, tag: u32) -> Result<Vec<CPolygon>, String> {
    use crate::model::surfaces as sf;
    if edges.len() < 2 {
        return Err("Zwei Kanten wählen, die sich in der Ecke treffen.".into());
    }
    let chains: Vec<usize> = edges.iter().map(|e| t.match_chain(e).ok_or("Eine Kantenreferenz wurde nicht gefunden.".to_string())).collect::<Result<_, _>>()?;
    let ends = |ci: usize| {
        let c = &t.chains[ci];
        [c.points[0], *c.points.last().unwrap()]
    };
    let tol = (t.bbox.diagonal() * 1e-5).max(1e-6);
    let corner = ends(chains[0])
        .into_iter()
        .find(|v| chains[1..].iter().all(|c| ends(*c).iter().any(|w| (*w - *v).length() < tol)))
        .ok_or("Die gewählten Kanten treffen sich nicht in einer Ecke.")?;
    // every edge at the corner (also ones not picked), and the point d along each
    let mut pts = vec![];
    for (ci, c) in t.chains.iter().enumerate() {
        if c.closed {
            continue;
        }
        let [s, e] = ends(ci);
        let walk: Vec<V3> = if (s - corner).length() < tol {
            c.points.clone()
        } else if (e - corner).length() < tol {
            c.points.iter().rev().copied().collect()
        } else {
            continue;
        };
        let mut left = d;
        let mut p = walk[0];
        for w in walk.windows(2) {
            let l = (w[1] - w[0]).length();
            if l >= left {
                p = w[0] + (w[1] - w[0]) * (left / l);
                left = 0.0;
                break;
            }
            left -= l;
            p = w[1];
        }
        if left > 1e-9 {
            return Err("Der Fasenabstand ist länger als eine Kante an der Ecke.".into());
        }
        pts.push(p);
    }
    if pts.len() < 3 {
        return Err("An der Ecke treffen keine drei Kanten zusammen.".into());
    }
    let m = (pts[0] + pts[1] + pts[2]) / 3.0;
    let apex = corner + (corner - m) * 0.25;
    let faces = [[apex, pts[0], pts[1]], [apex, pts[1], pts[2]], [apex, pts[2], pts[0]], [pts[0], pts[1], pts[2]]];
    let c = (apex + pts[0] + pts[1] + pts[2]) / 4.0;
    let tool: Vec<CPolygon> = faces
        .iter()
        .filter_map(|f| {
            let mut p = sf::poly(f, tag)?;
            if p.plane.n.dot(p.centroid() - c) < 0.0 {
                p.flip();
            }
            Some(p)
        })
        .collect();
    Ok(tool)
}


/// Generator key of the faces a round or chamfer makes along edge chain `c`: made from the
/// owners and keys of the edge's two faces, so it stays the same while those faces do.
pub fn edge_gen_key(t: &Topology, c: &EdgeChain, family: u64) -> Option<u64> {
    let side = |f: usize| Some((t.face_owner(f)?, t.face_key(f)?));
    let (mut a, mut b) = (side(c.face_a)?, side(c.face_b)?);
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    Some(crate::kernel::builders::key_hash(family, &[a.0, a.1, b.0, b.1]))
}
