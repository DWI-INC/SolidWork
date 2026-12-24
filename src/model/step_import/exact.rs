//! Exact solids from STEP files: the faces with their own surfaces and trimming curves, sewn
//! into B-rep bodies (`kernel::brep::heal`), so later features work on the true geometry
//! instead of the triangles.

use super::*;
use crate::kernel::brep::geom::{Curve as KCurve, Surface};
use crate::kernel::brep::heal::{sew, HealReport, LooseEdge, LooseFace};
use crate::kernel::brep::{lumps, query, tess, Body};

/// The largest gap closed between the faces of a file, in mm.
const MAX_GAP: f64 = 1e-2;

/// Collects the solids of a file while the reader goes through it.
#[derive(Default)]
pub(super) struct Solids {
    bodies: Vec<Body>,
    report: HealReport,
    /// faces read so far; a face's tag is its number in the file's order
    count: u32,
    /// solids read so far, each counted once
    solids: usize,
    /// why the file has no exact body, and the solid it is about
    fault: Option<(usize, String)>,
}

impl Solids {
    /// Reads one solid at each of its placements.
    pub(super) fn add(&mut self, r: &Reader, faces: &[(u64, bool)], places: &[Xform], diag: f64) {
        let first = self.count;
        self.solids += 1;
        self.count += (faces.len() * places.len()) as u32;
        if self.fault.is_some() {
            return;
        }
        if let Err(e) = self.solid(r, faces, places, diag, first) {
            self.fault = Some((self.solids, e));
        }
    }

    fn solid(&mut self, r: &Reader, faces: &[(u64, bool)], places: &[Xform], diag: f64, first: u32) -> Result<(), String> {
        let read = faces
            .iter()
            .enumerate()
            .map(|(k, &(id, same))| {
                let mut f = r.loose_face(id).map_err(|e| format!("Fläche #{id}: {e}"))?;
                if !same {
                    turn(&mut f);
                }
                f.tag = k as u32;
                Ok(f)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let (body, rep) = sew_solid(&read, diag)?;
        for (i, x) in places.iter().enumerate() {
            let placed = if x.is_mirror() { query::mirrored(&body, x.m, x.t) } else { query::transformed(&body, x.m, x.t) };
            let mut placed = placed.ok_or("ein skalierter Einbau")?;
            placed.faces.iter_mut().for_each(|f| f.tag += first + (i * faces.len()) as u32);
            self.report.gap = self.report.gap.max(rep.gap);
            self.report.volume += rep.volume;
            self.report.dropped += rep.dropped;
            self.report.cut += rep.cut;
            self.report.turned += rep.turned;
            self.report.refitted += rep.refitted;
            self.report.off_surface = self.report.off_surface.max(rep.off_surface);
            self.bodies.push(placed);
        }
        Ok(())
    }

    /// All solids in one body. They may touch or lie in one another, as long as the kernel
    /// still finds the same solids in it (`brep::lumps`).
    fn together(&self) -> Result<(Body, usize), String> {
        let mut body = Body::default();
        let mut own = vec![];
        for b in &self.bodies {
            let base = body.faces.len();
            own.extend(lumps::lumps(b)?.into_iter().map(|l| l.faces.into_iter().map(|f| f + base).collect::<Vec<_>>()));
            body.append(b);
        }
        let found = lumps::lumps(&body)?;
        if !found.iter().map(|l| &l.faces).eq(&own) {
            return Err("die Hohlräume der Körper lassen sich nicht zuordnen".into());
        }
        Ok((body, own.len()))
    }

    /// The body of the whole file and what to say about it. Faces the mesh reader had to skip
    /// are filled in from the body.
    pub(super) fn finish(self, faces: &mut Vec<FaceMesh>, skipped: &mut usize) -> (Option<Body>, String) {
        if let Some((n, e)) = self.fault {
            let which = if self.solids > 1 { format!("Körper {n} von {}: ", self.solids) } else { String::new() };
            return (None, format!("nur als Netz: {which}{e}"));
        }
        let (body, solids) = match self.together() {
            Ok(b) => b,
            Err(e) => return (None, format!("nur als Netz: {e}")),
        };
        if body.faces.is_empty() {
            return (None, "nur als Netz: keine Fläche gelesen".into());
        }
        let mut own: Vec<FaceMesh> = (0..self.count).map(|_| FaceMesh { verts: vec![], tris: vec![], kind: "B-rep", proj_err: 0.0 }).collect();
        for p in tess::tessellate(&body, &Default::default()) {
            let m = &mut own[p.tag as usize];
            let base = m.verts.len() as u32;
            m.verts.extend(p.v.iter().map(|v| (v.p, v.n)));
            m.tris.extend((1..p.v.len() as u32 - 1).map(|k| [base, base + k, base + k + 1]));
        }
        let exact = self.report.volume;
        let near = |v: f64| (v - exact).abs() <= 0.02 * exact;
        // the triangles must enclose what the surfaces do
        if !near(mesh_volume(&own)) {
            let worst = (0..body.faces.len()).map(|f| (f, face_misfit(&body, f))).max_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |w| w.0);
            let f = &body.faces[worst];
            let p = f.surface.eval(f.hint.x, f.hint.y);
            return (None, format!("nur als Netz: die {} bei {} lässt sich nicht sauber vernetzen", f.surface.name(), at(p)));
        }
        // Closed, and every face the way round the file has it: nothing contradicts the body.
        // Where faces had to be turned the reader's own triangles must agree; they are no
        // measure otherwise (they miss faces, and take some rings the wrong way round).
        let mesh = mesh_volume(faces);
        if self.report.turned > 0 && !near(mesh) {
            return (None, format!("nur als Netz: das Volumen der Flächen ({exact:.3} mm³) weicht vom Netz ({mesh:.3} mm³) ab"));
        }
        if *skipped == 0 {
            own.iter_mut().zip(faces.iter()).for_each(|(o, f)| (o.kind, o.proj_err) = (f.kind, f.proj_err));
        }
        *faces = own;
        *skipped = 0;
        let mut note = if solids == 1 { "exakter Volumenkörper".to_string() } else { format!("{solids} exakte Volumenkörper") };
        let r = &self.report;
        if r.gap > 1e-4 {
            note.push_str(&format!(", Lücken bis {:.4} mm geschlossen", r.gap));
        }
        if r.dropped > 0 {
            note.push_str(&format!(", {} Splitterkante(n) entfernt", r.dropped));
        }
        if r.turned > 0 {
            note.push_str(&format!(", {} Fläche(n) umgedreht", r.turned));
        }
        (Some(body), note)
    }
}

/// How far a face's triangles are from its true area.
fn face_misfit(b: &Body, f: usize) -> f64 {
    let area = |p: &crate::kernel::csg::CPolygon| (1..p.v.len() - 1).map(|k| (p.v[k].p - p.v[0].p).cross(p.v[k + 1].p - p.v[0].p).length()).sum::<f64>() * 0.5;
    let mesh: f64 = tess::face_polygons(b, f, &Default::default()).iter().map(area).sum();
    (mesh - query::face_area(b, f)).abs()
}

fn mesh_volume(faces: &[FaceMesh]) -> f64 {
    faces.iter().flat_map(|f| f.tris.iter().map(|t| t.map(|i| f.verts[i as usize].0))).map(|[a, b, c]| a.dot(b.cross(c))).sum::<f64>() / 6.0
}

/// Sews with the smallest tolerance that closes the shell.
fn sew_solid(faces: &[LooseFace], diag: f64) -> Result<(Body, HealReport), String> {
    let mut last = String::new();
    for tol in [1e-5, 1e-3, MAX_GAP] {
        if !last.is_empty() && tol > 1e-3 * diag {
            break;
        }
        match sew(faces, tol) {
            Ok(b) => return Ok(b),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// The face seen from its other side.
fn turn(f: &mut LooseFace) {
    f.sense = !f.sense;
    for l in &mut f.loops {
        turn_loop(l);
    }
}

fn turn_loop(l: &mut [LooseEdge]) {
    l.reverse();
    l.iter_mut().for_each(|e| std::mem::swap(&mut e.t0, &mut e.t1));
}

fn at(p: V3) -> String {
    format!("({:.3}, {:.3}, {:.3})", p.x, p.y, p.z)
}

impl Reader<'_> {
    /// The faces of a shell and whether each keeps its orientation in the solid.
    pub(super) fn shell_faces(&self, id: u64) -> Vec<(u64, bool)> {
        let Some(e) = self.get(id) else { return vec![] };
        // the shell of a void is another one seen from inside
        if let Some(a) = e.part("ORIENTED_CLOSED_SHELL") {
            let same = a.get(3).map(P::boolean).unwrap_or(true);
            return a.get(2).and_then(P::rf).filter(|&s| s != id).map(|s| self.shell_faces(s)).unwrap_or_default().into_iter().map(|(f, o)| (f, o == same)).collect();
        }
        let list = e.part("CLOSED_SHELL").or_else(|| e.part("OPEN_SHELL")).and_then(|a| a.get(1));
        list.map(|l| l.list().iter().filter_map(P::rf).map(|f| (f, true)).collect()).unwrap_or_default()
    }

    /// A face with its exact surface and boundary curves (tag 0).
    fn loose_face(&self, id: u64) -> Result<LooseFace, String> {
        let e = self.get(id).ok_or("fehlt in der Datei")?;
        let a = e.part("ADVANCED_FACE").or_else(|| e.part("FACE_SURFACE")).ok_or("unbekannte Art")?;
        let same = a.get(3).map(P::boolean).unwrap_or(true);
        let surf = a.get(2).and_then(P::rf).and_then(|s| self.surface(s)).ok_or("Flächenart nicht unterstützt")?;
        let mut loops = vec![];
        for b in a.get(1).map(P::list).unwrap_or(&[]) {
            let be = b.rf().and_then(|b| self.get(b)).ok_or("Begrenzung fehlt")?;
            let args = be.part("FACE_OUTER_BOUND").or_else(|| be.part("FACE_BOUND")).ok_or("Begrenzung unbekannter Art")?;
            let mut l = self.loose_loop(args.get(1).and_then(P::rf).ok_or("Begrenzung ohne Kanten")?)?;
            if !args.get(2).map(P::boolean).unwrap_or(true) {
                turn_loop(&mut l);
            }
            // a loop of a single point marks a pole
            if !l.is_empty() {
                loops.push(l);
            }
        }
        let pts: Vec<V3> = loops.iter().flatten().flat_map(|e: &LooseEdge| (0..8).map(|k| e.curve.eval(e.t0 + (e.t1 - e.t0) * k as f64 / 8.0))).collect();
        let surface = exact_surface(&surf, &pts).ok_or_else(|| format!("Fläche{} nicht exakt darstellbar", pts.first().map(|p| format!(" bei {}", at(*p))).unwrap_or_default()))?;
        let surface = match surface {
            Surface::Nurbs(n) => Surface::Nurbs(n.conditioned()),
            s => s,
        };
        // a swept or turned surface may run its parameters the other way than the file's
        let mut agree = 0.0;
        let other = match &surf {
            Surf::Revol { .. } | Surf::Extru { .. } => true,
            Surf::Spline(n) => n.has_pole_in_u(),
            _ => false,
        };
        for p in pts.iter().filter(|_| other) {
            let (u, v) = surf.project(*p, None);
            let q = surface.project(*p).uv;
            agree += surf.normal(u, v).dot(surface.normal(q.x, q.y));
        }
        Ok(LooseFace { surface, sense: same == (agree >= 0.0), loops, tag: 0 })
    }

    fn loose_loop(&self, id: u64) -> Result<Vec<LooseEdge>, String> {
        let e = self.get(id).ok_or("Begrenzung fehlt")?;
        if e.has("VERTEX_LOOP") {
            return Ok(vec![]);
        }
        if let Some(a) = e.part("POLY_LOOP") {
            let p: Vec<V3> = a.get(1).map(P::list).unwrap_or(&[]).iter().map(|p| p.rf().and_then(|r| self.point(r))).collect::<Option<_>>().ok_or("Punkt fehlt")?;
            let n = p.len();
            return Ok((0..n).filter(|&i| p[i] != p[(i + 1) % n]).map(|i| line(p[i], p[(i + 1) % n])).collect());
        }
        let a = e.part("EDGE_LOOP").ok_or("Begrenzung unbekannter Art")?;
        let mut out = vec![];
        for oe in a.get(1).map(P::list).unwrap_or(&[]) {
            let o = oe.rf().and_then(|o| self.get(o)).and_then(|o| o.part("ORIENTED_EDGE")).ok_or("Kante fehlt")?;
            let id = o.get(3).and_then(P::rf).ok_or("Kante fehlt")?;
            let mut e = self.loose_edge(id).map_err(|e| format!("Kante #{id}{e}"))?;
            if !o.get(4).map(P::boolean).unwrap_or(true) {
                std::mem::swap(&mut e.t0, &mut e.t1);
            }
            out.push(e);
        }
        Ok(out)
    }

    /// An edge's curve from its start vertex to its end vertex.
    fn loose_edge(&self, id: u64) -> Result<LooseEdge, String> {
        let a = self.get(id).and_then(|e| e.part("EDGE_CURVE")).ok_or(" fehlt")?;
        let vertex = |k: usize| {
            let v = a.get(k)?.rf()?;
            Some((v, self.point(self.get(v)?.part("VERTEX_POINT")?.get(1)?.rf()?)?))
        };
        let ((v1, p1), (v2, p2)) = vertex(1).zip(vertex(2)).ok_or(" ohne Ecken")?;
        let sense = a.get(4).map(P::boolean).unwrap_or(true);
        let curve = a.get(3).and_then(P::rf).and_then(|c| self.curve(c)).ok_or_else(|| format!(" bei {}: Kurvenart nicht unterstützt", at(p1)))?;
        let closed = v1 == v2;
        let e = match curve {
            Curve::Line { .. } if closed => return Err(format!(" bei {}: geschlossene Gerade", at(p1))),
            Curve::Line { p, d } => {
                let d = d.normalize_or_zero();
                LooseEdge { curve: KCurve::Line { p, d }, t0: (p1 - p).dot(d), t1: (p2 - p).dot(d) }
            }
            Curve::Circle { ax, a, b } => {
                let angle = |p: V3| ((p - ax.o).dot(ax.y) / b).atan2((p - ax.o).dot(ax.x) / a);
                let t0 = angle(p1);
                let turn = if closed { TAU } else { (if sense { angle(p2) - t0 } else { t0 - angle(p2) }).rem_euclid(TAU) };
                // end points that swapped places by rounding: hardly any arc, not a whole turn
                let turn = if !closed && TAU - turn < 1e-6 { turn - TAU } else { turn };
                let curve = if (a - b).abs() <= 1e-12 * a { KCurve::Circle { c: ax.o, x: ax.x, y: ax.y, r: a } } else { KCurve::Ellipse { c: ax.o, x: ax.x, y: ax.y, a, b } };
                LooseEdge { curve, t0, t1: if sense { t0 + turn } else { t0 - turn } }
            }
            Curve::Spline(n) => {
                let n = n.reparametrized(0.0, 1.0);
                let (d0, d1) = n.domain();
                let ring = n.eval(d0).distance(n.eval(d1)) <= MAX_GAP;
                let curve = KCurve::Nurbs(n);
                let find = |p: V3, first: bool| {
                    // a closed curve starts and ends in one place: which end is meant follows
                    // from the direction
                    if ring && curve.eval(d0).distance(p) <= 1e-6 {
                        return if first == sense { d0 } else { d1 };
                    }
                    curve.closest(p, d0, d1).0
                };
                let (t0, t1) = (find(p1, true), find(p2, false));
                if (t1 > t0) != sense {
                    return Err(format!(" bei {} läuft über den Anfang ihrer Kurve", at(p1)));
                }
                LooseEdge { curve, t0, t1 }
            }
            Curve::Poly(mut pts) => {
                pts.dedup_by(|a, b| a.distance(*b) <= 1e-9);
                if !sense {
                    pts.reverse();
                }
                if pts.len() < 2 {
                    return Err(format!(" bei {} hat keine Länge", at(p1)));
                }
                let t1 = (pts.len() - 1) as f64;
                LooseEdge { curve: KCurve::Poly { pts }, t0: 0.0, t1 }
            }
        };
        let off = e.curve.eval(e.t0).distance(p1).max(e.curve.eval(e.t1).distance(p2));
        if off > MAX_GAP {
            return Err(format!(" bei {}: die Ecken liegen {off:.3} mm neben der Kurve", at(p1)));
        }
        Ok(e)
    }
}

fn line(a: V3, b: V3) -> LooseEdge {
    LooseEdge { curve: KCurve::Line { p: a, d: (b - a).normalize() }, t0: 0.0, t1: a.distance(b) }
}

/// The kernel's surface for a file's, as far as the points of its boundary need it.
fn exact_surface(s: &Surf, pts: &[V3]) -> Option<Surface> {
    let round = |a: &Ax| (a.o, a.x, a.y, a.z);
    Some(match s {
        Surf::Plane(a) => Surface::Plane { o: a.o, x: a.x, y: a.y },
        Surf::Cyl(a, r) if *r > 0.0 => {
            let (o, x, y, z) = round(a);
            Surface::Cylinder { o, x, y, z, r: *r }
        }
        Surf::Cone(a, r, half) => {
            let (o, x, y, z) = round(a);
            let k = half.tan();
            // the other nappe of the cone has its radius negative
            if pts.iter().any(|p| r + k * (*p - o).dot(z) < -MAX_GAP) {
                return None;
            }
            Surface::Cone { o, x, y, z, r0: *r, k }
        }
        Surf::Sphere(a, r) if *r > 0.0 => {
            let (o, x, y, z) = round(a);
            Surface::Sphere { o, x, y, z, r: *r }
        }
        Surf::Torus(a, major, minor) if *minor > 0.0 && major > minor => {
            let (o, x, y, z) = round(a);
            Surface::Torus { o, x, y, z, major: *major, minor: *minor }
        }
        Surf::Spline(n) => Surface::Nurbs(n.clone()),
        Surf::Extru { c, d } => swept(c, *d, pts)?,
        Surf::Revol { c, o, d } => turned(c, *o, *d, pts)?,
        _ => return None,
    })
}

/// A curve swept straight along d.
fn swept(c: &Curve, d: V3, pts: &[V3]) -> Option<Surface> {
    let z = d.normalize_or_zero();
    match c {
        Curve::Line { p, d } => {
            let n = d.cross(z).normalize_or_zero();
            let x = d.normalize_or_zero();
            (n != V3::ZERO).then(|| Surface::Plane { o: *p, x, y: n.cross(x) })
        }
        Curve::Circle { ax, a, b } if (a - b).abs() <= 1e-12 * a && ax.z.cross(z).length() < 1e-9 => Some(Surface::Cylinder { o: ax.o, x: ax.x, y: ax.y, z: ax.z, r: *a }),
        Curve::Circle { ax, a, b } => {
            let whole = KCurve::Ellipse { c: ax.o, x: ax.x, y: ax.y, a: *a, b: *b };
            swept(&Curve::Spline(whole.to_nurbs(0.0, TAU)?), d, pts)
        }
        Curve::Spline(n) => {
            // as long as the face needs it
            let span = |it: &mut dyn Iterator<Item = f64>| it.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| (l.min(x), h.max(x)));
            let (c0, c1) = span(&mut n.controls().iter().map(|c| c.0.dot(z)));
            let (p0, p1) = span(&mut pts.iter().map(|p| p.dot(z)));
            if !(p1 >= p0) {
                return None;
            }
            let (lo, hi) = (p0 - c1, p1 - c0);
            let pad = 0.01 * (hi - lo) + 1e-3;
            let base = n.transformed(&Xform::translation(z * (lo - pad)));
            Some(Surface::Nurbs(NurbsSurface::extrusion(&base, z * (hi - lo + 2.0 * pad))))
        }
        Curve::Poly(_) => None,
    }
}

/// A curve turned about the axis (o, d).
fn turned(c: &Curve, o: V3, z: V3, pts: &[V3]) -> Option<Surface> {
    let foot = |p: V3| o + z * (p - o).dot(z);
    let frame = |p: V3| {
        let x = (p - foot(p)).normalize_or_zero();
        (x != V3::ZERO).then(|| (x, z.cross(x)))
    };
    match c {
        Curve::Line { p, d } => {
            let d = d.normalize_or_zero();
            // the profile must lie in a plane through the axis
            let q = if (*p - foot(*p)).length() > 1e-6 { *p } else { *p + d };
            let (x, y) = frame(q)?;
            if d.dot(y).abs() > 1e-9 || (*p - o).dot(y).abs() > 1e-9 {
                return None;
            }
            let dz = d.dot(z);
            if dz.abs() < 1e-12 {
                return Some(Surface::Plane { o: foot(q), x, y });
            }
            let (r0, k) = ((q - o).dot(x), d.dot(x) / dz);
            if k.abs() < 1e-12 {
                return Some(Surface::Cylinder { o: foot(q), x, y, z, r: r0 });
            }
            Some(Surface::Cone { o: foot(q), x, y, z, r0, k })
        }
        Curve::Circle { ax, a, b } if (a - b).abs() <= 1e-12 * a && ax.z.dot(z).abs() < 1e-9 && (ax.o - o).dot(ax.z).abs() < 1e-9 => {
            let major = ax.o.distance(foot(ax.o));
            if major < 1e-9 {
                let x = ax.z.cross(z);
                return Some(Surface::Sphere { o: ax.o, x, y: z.cross(x), z, r: *a });
            }
            let (x, y) = frame(ax.o)?;
            (major > *a).then(|| Surface::Torus { o: foot(ax.o), x, y, z, major, minor: *a })
        }
        Curve::Spline(n) => {
            // only the stretch round the axis the face covers: all but the widest gap
            let (x, y) = frame(n.eval(0.5 * (n.domain().0 + n.domain().1)))?;
            let mut a: Vec<f64> = pts.iter().filter(|p| p.distance(foot(**p)) > 1e-6).map(|p| (*p - o).dot(y).atan2((*p - o).dot(x)).rem_euclid(TAU)).collect();
            a.sort_by(f64::total_cmp);
            let (gap, start) = (0..a.len()).map(|i| (if i + 1 < a.len() { a[i + 1] - a[i] } else { a[0] + TAU - a[i] }, a[(i + 1) % a.len()])).max_by(|p, q| p.0.total_cmp(&q.0))?;
            if gap < 0.5 * PI {
                return None;
            }
            let pad = 0.02;
            let profile = n.transformed(&Xform::rotation(o, z, start - pad));
            Some(Surface::Nurbs(NurbsSurface::revolution(&profile, o, z, TAU - gap + 2.0 * pad)?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cylinder of radius 10 and height 20 as one face with a seam and two discs.
    const CYLINDER: &str = "DATA;
#1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#10=CARTESIAN_POINT('',(0.,0.,0.));
#11=CARTESIAN_POINT('',(0.,0.,20.));
#12=DIRECTION('',(0.,0.,1.));
#13=DIRECTION('',(1.,0.,0.));
#14=DIRECTION('',(0.,0.,-1.));
#20=AXIS2_PLACEMENT_3D('',#10,#12,#13);
#21=AXIS2_PLACEMENT_3D('',#11,#12,#13);
#22=AXIS2_PLACEMENT_3D('',#10,#14,#13);
#30=CARTESIAN_POINT('',(10.,0.,0.));
#31=CARTESIAN_POINT('',(10.,0.,20.));
#32=VERTEX_POINT('',#30);
#33=VERTEX_POINT('',#31);
#40=CIRCLE('',#20,10.);
#41=CIRCLE('',#21,10.);
#42=VECTOR('',#12,1.);
#43=LINE('',#30,#42);
#50=EDGE_CURVE('',#32,#32,#40,.T.);
#51=EDGE_CURVE('',#33,#33,#41,.T.);
#52=EDGE_CURVE('',#32,#33,#43,.T.);
#60=ORIENTED_EDGE('',*,*,#50,.T.);
#61=ORIENTED_EDGE('',*,*,#52,.T.);
#62=ORIENTED_EDGE('',*,*,#51,.F.);
#63=ORIENTED_EDGE('',*,*,#52,.F.);
#64=EDGE_LOOP('',(#60,#61,#62,#63));
#65=FACE_OUTER_BOUND('',#64,.T.);
#66=CYLINDRICAL_SURFACE('',#20,10.);
#67=ADVANCED_FACE('',(#65),#66,.T.);
#70=ORIENTED_EDGE('',*,*,#51,.T.);
#71=EDGE_LOOP('',(#70));
#72=FACE_OUTER_BOUND('',#71,.T.);
#73=PLANE('',#21);
#74=ADVANCED_FACE('',(#72),#73,.T.);
#80=ORIENTED_EDGE('',*,*,#50,.F.);
#81=EDGE_LOOP('',(#80));
#82=FACE_OUTER_BOUND('',#81,.T.);
#83=PLANE('',#22);
#84=ADVANCED_FACE('',(#82),#83,.T.);
#90=CLOSED_SHELL('',(#67,#74,#84));
#91=MANIFOLD_SOLID_BREP('CYL',#90);
ENDSEC;";
    const VOLUME: f64 = PI * 2000.0;

    fn solid(text: &str) -> (Body, ImportResult) {
        let mut r = import_exact(text).unwrap();
        let b = r.body.take().unwrap_or_else(|| panic!("{}", r.note));
        b.validate().unwrap();
        (b, r)
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() <= 1e-6 * b.abs(), "{a} vs {b}");
    }

    #[test]
    fn a_seamed_cylinder_becomes_a_solid() {
        let (b, r) = solid(CYLINDER);
        near(query::volume(&b), VOLUME);
        assert_eq!((b.faces.len(), r.faces.len(), r.skipped), (4, 3, 0));
        assert!(import(CYLINDER).unwrap().body.is_none());
    }

    #[test]
    fn swept_and_turned_surfaces_become_analytic() {
        // the same wall as the circle swept along z and as the seam turned about the axis
        for wall in ["#66=SURFACE_OF_LINEAR_EXTRUSION('',#40,#42);", "#15=AXIS1_PLACEMENT('',#10,#12);\n#66=SURFACE_OF_REVOLUTION('',#43,#15);"] {
            let (b, _) = solid(&CYLINDER.replace("#66=CYLINDRICAL_SURFACE('',#20,10.);", wall));
            near(query::volume(&b), VOLUME);
            assert_eq!(b.faces.iter().filter(|f| matches!(f.surface, Surface::Cylinder { .. })).count(), 2);
        }
    }

    #[test]
    fn voids_are_cut_out() {
        // a ball of radius 5 inside, its face bounded by a single point
        let text = CYLINDER.replace(
            "#91=MANIFOLD_SOLID_BREP('CYL',#90);",
            "#100=CARTESIAN_POINT('',(0.,0.,10.));
#101=AXIS2_PLACEMENT_3D('',#100,#12,#13);
#102=SPHERICAL_SURFACE('',#101,5.);
#103=CARTESIAN_POINT('',(0.,0.,15.));
#104=VERTEX_POINT('',#103);
#105=VERTEX_LOOP('',#104);
#106=FACE_BOUND('',#105,.T.);
#107=ADVANCED_FACE('',(#106),#102,.T.);
#108=CLOSED_SHELL('',(#107));
#109=ORIENTED_CLOSED_SHELL('',*,#108,.F.);
#91=BREP_WITH_VOIDS('CYL',#90,(#109));",
        );
        let (b, r) = solid(&text);
        near(query::volume(&b), VOLUME - 4.0 / 3.0 * PI * 125.0);
        // the reader has no triangles for such a face: they come from the solid
        assert_eq!((r.skipped, r.faces.len()), (0, 4));
        assert!(!r.faces[3].tris.is_empty());
    }

    #[test]
    fn small_gaps_close_and_large_ones_are_named() {
        // the upper disc a little too high
        let gap = |z: &str| {
            let t = CYLINDER.replace("#73=PLANE('',#21);", "#73=PLANE('',#121);").replace("#70=ORIENTED_EDGE('',*,*,#51,.T.);", "#70=ORIENTED_EDGE('',*,*,#151,.T.);");
            t.replace("ENDSEC;", &format!("#111=CARTESIAN_POINT('',(0.,0.,{z}));\n#121=AXIS2_PLACEMENT_3D('',#111,#12,#13);\n#131=CARTESIAN_POINT('',(10.,0.,{z}));\n#133=VERTEX_POINT('',#131);\n#141=CIRCLE('',#121,10.);\n#151=EDGE_CURVE('',#133,#133,#141,.T.);\nENDSEC;"))
        };
        let (b, r) = solid(&gap("20.004"));
        assert!((query::volume(&b) - PI * 100.0 * 20.004).abs() < 1.0);
        assert!(r.note.contains("Lücken bis 0.004"), "{}", r.note);
        let r = import_exact(&gap("20.5")).unwrap();
        assert!(r.body.is_none() && r.note.contains("offene Kante") && r.note.contains("20."), "{}", r.note);
        let r = import_exact(&CYLINDER.replace("(#67,#74,#84)", "(#67,#74)")).unwrap();
        assert!(r.body.is_none() && r.note.contains("offene Kante"), "{}", r.note);
    }
}
