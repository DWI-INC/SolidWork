//! 3D graphics window: rendering, navigation, picking, highlights, datum display, in-place
//! sketching and the Edit Dimensions overlay.

use super::pick::{axis_segment, plane_quad};
use super::render::FrameData;
use super::ui::datum_tag;
use super::*;
use crate::model::regen::RegenResult;
use eframe::egui::{self, Color32, Pos2, Sense, Stroke};

/// selection tint (drawn shaded, see the renderer's mode 4)
const SEL: [f32; 4] = [0.20, 0.82, 0.36, 0.88];
const SEL32: Color32 = Color32::from_rgb(20, 200, 70);
const PRE32: Color32 = Color32::from_rgb(40, 175, 255);
const DATUM_FRONT: [f32; 4] = [0.667, 0.506, 0.216, 0.95];
const DATUM_BACK: [f32; 4] = [0.45, 0.45, 0.47, 0.85];
const AXIS: [f32; 4] = [0.60, 0.40, 0.16, 0.95];
const CURVE: [f32; 4] = [0.10, 0.35, 0.95, 1.0];
const TAG: Color32 = Color32::from_rgb(170, 129, 55);

fn push_line(v: &mut Vec<f32>, a: V3, b: V3, c: [f32; 4]) {
    v.extend_from_slice(&[a.x as f32, a.y as f32, a.z as f32, c[0], c[1], c[2], c[3], b.x as f32, b.y as f32, b.z as f32, c[0], c[1], c[2], c[3]]);
}

fn push_tri(v: &mut Vec<f32>, p: [V3; 3], c: [f32; 4]) {
    for q in p {
        v.extend_from_slice(&[q.x as f32, q.y as f32, q.z as f32, c[0], c[1], c[2], c[3]]);
    }
}

fn face_tris(r: &RegenResult, faces: &[usize], out: &mut Vec<f32>) {
    let t = &r.topo;
    for &f in faces {
        let Some(face) = t.faces.get(f) else { continue };
        for &pi in &face.polys {
            let p = &t.polys[pi];
            let n = t.planes[pi].n;
            for k in 1..p.len() - 1 {
                for &j in &[0, k, k + 1] {
                    let v = t.positions[p[j]];
                    out.extend_from_slice(&[v.x as f32, v.y as f32, v.z as f32, n.x as f32, n.y as f32, n.z as f32]);
                }
            }
        }
    }
}

/// Dash-dot pattern along a segment (Creo axes).
fn dash_dot(v: &mut Vec<f32>, a: V3, b: V3, c: [f32; 4], n: usize) {
    for k in 0..n {
        let t0 = k as f64 / n as f64;
        let t1 = t0 + 0.62 / n as f64;
        let t2 = t0 + 0.78 / n as f64;
        let t3 = t0 + 0.86 / n as f64;
        push_line(v, a + (b - a) * t0, a + (b - a) * t1, c);
        push_line(v, a + (b - a) * t2, a + (b - a) * t3, c);
    }
}

impl App {
    pub(super) fn faces_of_feature(&self, fid: u64) -> Vec<usize> {
        let r = self.displayed();
        (0..r.topo.faces.len()).filter(|&f| r.tag_owner.get(&r.topo.face_tag(f)) == Some(&fid)).collect()
    }

    fn highlight_sets(&self) -> (Vec<usize>, Vec<usize>, Vec<u64>, Vec<u64>) {
        let r = self.displayed();
        let (mut faces, mut edges, mut planes, mut axes) = (vec![], vec![], vec![], vec![]);
        for p in &self.selection {
            match *p {
                Pick::Face(f) => faces.push(f),
                Pick::Edge(e) => edges.push(e),
                Pick::Plane(id) => planes.push(id),
                Pick::Axis(id) => axes.push(id),
                Pick::Feature(id) => faces.extend(self.faces_of_feature(id)),
                Pick::Point(_) => {}
            }
        }
        if self.selection.is_empty() {
            for id in &self.tree_selection {
                faces.extend(self.faces_of_feature(*id));
            }
        }
        faces.extend(self.sim_highlight());
        for p in self.place_ref_picks() {
            match p {
                Pick::Face(f) => faces.push(f),
                Pick::Edge(e) => edges.push(e),
                Pick::Plane(id) => planes.push(id),
                Pick::Axis(id) => axes.push(id),
                _ => {}
            }
        }
        if let Some(ed) = &self.editor {
            let t = &r.topo;
            let mut refs: Vec<Option<PlaneRef>> = vec![];
            match &ed.feature.kind {
                FeatureKind::Round(d) => edges.extend(d.sets.iter().flat_map(|s| s.edges.iter()).filter_map(|e| t.match_chain(e))),
                FeatureKind::Chamfer(d) => edges.extend(d.sets().flat_map(|s| s.edges.iter()).filter_map(|e| t.match_chain(e))),
                FeatureKind::Shell(d) => faces.extend(d.faces.iter().filter_map(|f| t.match_ref(&f))),
                FeatureKind::Draft(d) => {
                    faces.extend(d.faces.iter().filter_map(|f| t.match_ref(&f)));
                    refs.push(d.hinge);
                }
                FeatureKind::Hole(d) => refs.extend([d.plane, d.offset_x, d.offset_y]),
                FeatureKind::Mirror(d) => refs.push(d.plane),
                FeatureKind::DatumPlane(d) => refs.push(d.reference),
                FeatureKind::DatumAxis(d) => {
                    refs.push(d.p1);
                    refs.push(d.p2);
                }
                k => refs.push(k.sketch_plane()),
            }
            if self.sketch.is_none() {
                for p in refs {
                    match p {
                        Some(PlaneRef::Datum(id)) => planes.push(id),
                        Some(PlaneRef::Face(fr)) => {
                            if let Some(f) = t.match_ref(&fr) {
                                faces.push(f)
                            }
                        }
                        None => {}
                    }
                }
            }
        }
        (faces, edges, planes, axes)
    }

    pub fn viewport_ui(&mut self, ui: &mut egui::Ui) {
        if self.tab == Tab::Print {
            return self.print_viewport(ui);
        }
        if self.tab == Tab::Cnc {
            return self.cnc_viewport(ui);
        }
        if self.tab == Tab::Pcb {
            return self.pcb_viewport(ui);
        }
        if self.tab == Tab::Draft2d {
            return self.d2_viewport(ui);
        }
        if self.tab == Tab::Mould {
            return self.mould_viewport(ui);
        }
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        super::ui::no_hand(ui.ctx(), resp.id);
        self.viewport_size = (rect.width().max(1.0), rect.height().max(1.0));
        let size = self.viewport_size;
        self.workspace_tips(ui, rect);
        self.rebuild_buffers();
        if self.fit_pending {
            let b = self.displayed().topo.bbox;
            self.camera.fit(&b, size.0 / size.1);
            self.fit_pending = false;
        }
        let b = self.displayed().topo.bbox;
        if !b.is_empty() {
            self.camera.depth = b.diagonal() * 10.0 + 1000.0;
        }

        // ---- navigation (as set in Einstellungen ▸ Maus / Trackpad) ----
        let (mods, pointer) = ui.input(|i| (i.modifiers, i.pointer.clone()));
        let hover_pos = resp.hover_pos();
        let local = |p: Pos2| (p.x - rect.min.x, p.y - rect.min.y);
        let nav = navinput::read(ui, &resp, navinput::View::Space { left: false }, true);
        nav.apply(&mut self.camera, rect);
        let simple = self.assembler_workspace();
        let markers = self.hole_markers();
        let target_hole = hover_pos.and_then(|p| {
            let here = p - rect.min.to_vec2();
            markers.iter().map(|(i, center)| (*i, center.distance(here))).filter(|(_, d)| *d <= 12.0)
                .min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
        });
        let delta = pointer.delta();
        let dragging = nav.dragging;
        // Component Placement: the move gizmo's arrows move along one axis, its centre in the
        // screen plane; elsewhere a drag moves the component being placed, ⇧ drag rotates it
        let gizmo = self.gizmo_layout();
        let grab_id = egui::Id::new("asm_gizmo_grab");
        let mut grabbed: Option<super::gizmo::Handle> = ui.ctx().data(|d| d.get_temp(grab_id)).flatten();
        if gizmo.is_none() {
            grabbed = None;
        }
        if resp.drag_started_by(egui::PointerButton::Primary) && !mods.alt {
            grabbed = gizmo.as_ref().zip(pointer.press_origin()).and_then(|(g, p)| g.hit(p - rect.min.to_vec2()));
        }
        if !pointer.primary_down() && !resp.drag_stopped() {
            grabbed = None;
        }
        let gizmo_hot = grabbed.or_else(|| gizmo.as_ref().zip(hover_pos).and_then(|(g, p)| g.hit(p - rect.min.to_vec2())));
        if self.placing() && resp.dragged_by(egui::PointerButton::Primary) && !mods.alt && (delta.x != 0.0 || delta.y != 0.0) {
            // egui reports a drag only after a few pixels: the first step starts at the press
            let now = hover_pos.or(pointer.latest_pos()).unwrap_or_default();
            let step = match pointer.press_origin() {
                Some(o) if resp.drag_started() => now - o,
                _ => delta,
            };
            match grabbed {
                Some(h) => self.gizmo_drag(h, now - rect.min.to_vec2(), step),
                None => self.place_drag(delta.x, delta.y, mods.shift),
            }
        }
        if resp.drag_stopped() {
            grabbed = None;
        }
        // Mechanismus ▸ Ziehen: a moving body follows the pointer along its free motion
        let _ = self.mech_viewport_drag(&resp, rect, mods.alt);
        ui.ctx().data_mut(|d| d.insert_temp(grab_id, grabbed));
        if gizmo_hot.is_some() {
            ui.ctx().set_cursor_icon(if grabbed.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        // Flexible Modellierung: the Verschieben / Versatz arrow drags the distance (flex.rs)
        let (flex_hot, _) = self.flex_handle_input(ui, &resp, rect);
        // Zusammenarbeit: pointer for the others, points of an annotation
        let noted = self.collab_input(&resp, rect);

        if noted {
            self.hover = None;
        } else if self.sketch.is_some() && self.resetup.is_some() {
            // Skizzen-Setup: a plane or planar face picked in the graphics window becomes the new sketch plane
            self.hover = hover_pos.and_then(|hp| self.pick_at(local(hp))).filter(|p| self.plane_ref(&[*p]).is_some());
            if resp.clicked() {
                if let Some(pr) = self.hover.and_then(|p| self.plane_ref(&[p])) {
                    if let Some(r) = &mut self.resetup {
                        r.0 = pr;
                    }
                }
            }
        } else if self.sketch.is_some() {
            let cam = self.camera;
            if let Some(s) = &mut self.sketch {
                s.interact(ui, &resp, rect, &cam);
            }
            self.hover = None;
        } else {
            // ---- preselection, selection, edit dimensions ----
            if let Some(hp) = hover_pos {
                if !dragging && !pointer.any_down() {
                    self.hover = self.pick_at(local(hp));
                }
            } else {
                self.hover = None;
            }
            if let Some(fid) = self.tree_hover {
                if self.hover.is_none() {
                    self.hover = Some(Pick::Feature(fid));
                }
            }
            self.tree_hover_ext = match self.hover {
                Some(p) if hover_pos.is_some() => self.owner(p),
                _ => None,
            };
            if resp.clicked() && (gizmo_hot.is_some() || flex_hot) {
                // a click on the gizmo is not a pick of the geometry behind it
            } else if resp.clicked() && !mods.alt && self.placement_guide().is_some() {
                if let Some(hp) = hover_pos { self.guided_click(local(hp), target_hole); }
                self.mini = None;
            } else if resp.clicked() && !mods.alt && ui.ctx().data(|d| d.get_temp::<egui::Rect>(egui::Id::new("dir_arrow"))).is_some_and(|r| hover_pos.is_some_and(|p| r.contains(p))) {
                self.flip_extrude_direction();
            } else if resp.clicked() && !mods.alt {
                let p0 = hover_pos.and_then(|hp| self.pick_at(local(hp)));
                let consumed = hover_pos.is_some_and(|hp| self.annot_click(ui.ctx(), hp, local(hp), p0, mods.shift || mods.command))
                    || hover_pos.map(|hp| self.dims_click(hp)).unwrap_or(false)
                    || self.sim_click(hover_pos.map(&local))
                    || hover_pos.is_some_and(|hp| self.circuit_click(local(hp)))
                    || (self.weld.edit.is_some() && self.weld_click(p0));
                if !consumed {
                    let p = hover_pos.and_then(|hp| self.pick_at(local(hp)));
                    if self.edit_dims.is_some() {
                        let owner = p.and_then(|p| self.owner(p));
                        if owner != self.edit_dims.as_ref().map(|e| e.feature) {
                            self.edit_dims = None;
                        }
                    }
                    self.handle_pick(p, mods.shift || mods.command);
                    self.mini = match (p, hover_pos) {
                        (Some(pk), Some(hp)) if self.editor.is_none() && !self.measure => Some(MiniBar { pos: hp, pick: pk }),
                        _ => None,
                    };
                }
            }
            if resp.double_clicked() && self.editor.is_none() && !self.placing() && !self.circuit_picking() {
                if let Some(o) = hover_pos.and_then(|hp| self.pick_at(local(hp))).and_then(|p| self.owner(p)) {
                    if self.in_asm() {
                        if self.component(o).is_some() {
                            if simple { self.reposition_in_assembler(o); } else { self.edit_placement(o); }
                        }
                    } else if self.data.feature(o).is_some() {
                        self.start_edit_dims(o);
                    }
                }
            }
            if resp.secondary_clicked() {
                let p = hover_pos.and_then(|hp| self.pick_at(local(hp)));
                let busy = self.busy();
                ui.ctx().data_mut(|d| {
                    d.insert_temp(egui::Id::new("ctx_pick"), p);
                    d.insert_temp(egui::Id::new("ctx_busy"), busy);
                });
                if let Some(p) = p {
                    if !self.selection.contains(&p) && self.editor.is_none() && !self.placing() {
                        self.selection = vec![p];
                    }
                }
                self.mini = None;
            }
            resp.context_menu(|ui| self.context_menu(ui));
        }

        // ---- build GL frame ----
        // a shallow copy (shared topology, no solid polygons): cloning the whole result every
        // frame cost milliseconds on large parts
        let r = self.displayed().view_clone();
        let (faces, edges, planes, axes) = self.highlight_sets();
        let hover_faces = match self.hover {
            Some(Pick::Face(f)) if !faces.contains(&f) => vec![f],
            Some(Pick::Feature(id)) => self.faces_of_feature(id),
            _ => vec![],
        };
        // the triangles are made (and uploaded) again only when the faces or the model change
        let [hl_tris, hover_tris] = [(0, &faces), (1, &hover_faces)].map(|(k, fs)| match &self.hl_cache[k] {
            Some((g, f, t)) if *g == r.generation && f == fs => t.clone(),
            _ => {
                let mut t = vec![];
                face_tris(&r, fs, &mut t);
                let t = Arc::new(t);
                self.hl_cache[k] = Some((r.generation, fs.clone(), t.clone()));
                t
            }
        });
        let mut glass = vec![];
        let mut lines = vec![];
        let back = self.camera.back();
        if !simple && self.show_planes || self.editor.as_ref().map(|e| e.pick.is_some()).unwrap_or(false) {
            for p in &r.planes {
                if self.data.feature(p.id).map(|f| f.hidden).unwrap_or(false) {
                    continue;
                }
                let q = plane_quad(p, &r);
                let sel = planes.contains(&p.id);
                let hov = self.hover == Some(Pick::Plane(p.id));
                let front = p.frame.z().dot(back) >= 0.0;
                let fill = if sel {
                    [0.10, 0.80, 0.30, 0.20]
                } else if hov {
                    [0.20, 0.65, 1.0, 0.18]
                } else if front {
                    [0.86, 0.72, 0.46, 0.07]
                } else {
                    [0.6, 0.6, 0.62, 0.05]
                };
                push_tri(&mut glass, [q[0], q[1], q[2]], fill);
                push_tri(&mut glass, [q[0], q[2], q[3]], fill);
                let c = if sel {
                    [0.05, 0.70, 0.25, 1.0]
                } else if hov {
                    [0.15, 0.60, 1.0, 1.0]
                } else if front {
                    DATUM_FRONT
                } else {
                    DATUM_BACK
                };
                for i in 0..4 {
                    push_line(&mut lines, q[i], q[(i + 1) % 4], c);
                }
            }
        }
        if self.show_axes && !simple {
            for a in &r.axes {
                let (p0, p1) = axis_segment(a, &r);
                let c = if axes.contains(&a.id) {
                    [0.05, 0.70, 0.25, 1.0]
                } else if self.hover == Some(Pick::Axis(a.id)) {
                    [0.15, 0.60, 1.0, 1.0]
                } else {
                    AXIS
                };
                dash_dot(&mut lines, p0, p1, c, 14);
            }
        }
        let s = (if b.is_empty() { 100.0 } else { b.diagonal() }) * 0.015;
        if self.show_points && !simple {
            for p in &r.points {
                for d in [V3::X, V3::Y, V3::Z] {
                    push_line(&mut lines, p.p - d * s, p.p + d * s, AXIS);
                }
            }
        }
        let csys_on = !simple && self.show_csys && !self.data.feature(CSYS_ID).map(|f| f.hidden || f.suppressed).unwrap_or(true);
        if csys_on {
            let l = s * 4.0;
            for d in [V3::X, V3::Y, V3::Z] {
                push_line(&mut lines, V3::ZERO, d * l, AXIS);
                let o = if d == V3::Y { V3::X } else { V3::Y };
                push_line(&mut lines, d * l, d * (l * 0.86) + o * (l * 0.05), AXIS);
                push_line(&mut lines, d * l, d * (l * 0.86) - o * (l * 0.05), AXIS);
            }
        }
        if self.show_csys && !simple {
            for c in &r.csys {
                if self.data.feature(c.id).map(|f| f.hidden).unwrap_or(false) {
                    continue;
                }
                let l = s * 3.0;
                let (o, f) = (c.frame.origin, c.frame);
                for (d, side) in [(f.x, f.y), (f.y, f.x), (f.z(), f.x)] {
                    push_line(&mut lines, o, o + d * l, AXIS);
                    push_line(&mut lines, o + d * l, o + d * (l * 0.86) + side * (l * 0.05), AXIS);
                    push_line(&mut lines, o + d * l, o + d * (l * 0.86) - side * (l * 0.05), AXIS);
                }
            }
        }
        // shaded views show the thread turns themselves; the line styles mark the threaded length
        let line_style = matches!(self.style, Style::Wireframe | Style::HiddenLine | Style::NoHidden);
        for c in r.cosmetics.iter().filter(|_| line_style) {
            let w = safe_norm(c.dir.cross(if c.dir.x.abs() < 0.9 { V3::X } else { V3::Y }), V3::X);
            let v2 = c.dir.cross(w);
            let ring = |off: f64| -> Vec<V3> {
                (0..=48)
                    .map(|k| {
                        let t = std::f64::consts::TAU * k as f64 / 48.0;
                        c.base + c.dir * off + (w * t.cos() + v2 * t.sin()) * c.radius
                    })
                    .collect()
            };
            let (r0, r1) = (ring(0.0), ring(c.length));
            let col = [0.92, 0.55, 0.15, 1.0];
            for k in 0..48 {
                push_line(&mut lines, r0[k], r0[k + 1], col);
                push_line(&mut lines, r1[k], r1[k + 1], col);
            }
        }
        if self.show_curves && !simple {
            for c in &r.curves {
                if self.data.feature(c.feature).map(|f| f.hidden).unwrap_or(false) {
                    continue;
                }
                for pl in &c.polylines {
                    for w in pl.windows(2) {
                        push_line(&mut lines, w[0], w[1], CURVE);
                    }
                }
            }
        }
        if let Some(ed) = &self.editor {
            if self.sketch.is_none() {
                if let Some(fr) = ed.feature.kind.sketch_plane().and_then(|p| r.frame_for(&p)) {
                    if let Some(sk) = self.sketch_for(Slot::Main) {
                        for e in &sk.entities {
                            let pts = sk.sample(e, 64);
                            for w in pts.windows(2) {
                                push_line(&mut lines, fr.to_world(w[0]), fr.to_world(w[1]), [0.95, 0.55, 0.05, 1.0]);
                            }
                        }
                    }
                }
                if ed.pick.is_none() && ed.preview && !ed.verify {
                    if let Some(tool) = self.preview.as_ref().and_then(|p| p.tools.get(&ed.feature.id)) {
                        // Separat shows the feature's geometry on its own, more strongly
                        let alpha = if ed.separate { 0.38 } else { 0.10 };
                        let col = if tool.op == crate::model::regen::Op::Cut { [0.95, 0.35, 0.2, alpha] } else { [1.0, 0.85, 0.1, alpha] };
                        for p in tool.polys.iter().take(20000) {
                            for k in 1..p.v.len() - 1 {
                                push_tri(&mut glass, [p.v[0].p, p.v[k].p, p.v[k + 1].p], col);
                            }
                        }
                    }
                }
            }
        }
        if let Some(op) = self.editing_from_asm() {
            glass.extend_from_slice(&op.ghost);
        }
        // Live-Simulation: the result picture replaces the model
        let sim = self.sim_frame(&mut lines).or_else(|| self.collab_frame(&mut glass));
        self.apps_lines(&mut lines);
        self.weld_lines(&mut lines);
        self.weld_glass(&mut glass);
        let a = &self.data.appearance;
        let tint = if self.asm_view().is_some() || !self.data.feature_colors.is_empty() { [1.0, 1.0, 1.0] } else { a.color };
        let section = self.section_plane().map(|(n, w)| [n.x as f32, n.y as f32, n.z as f32, w as f32]);
        let frame = FrameData {
            mvp: self.camera.proj(size.0 / size.1) * self.camera.view(),
            view: self.camera.view(),
            model: sim.as_ref().map(|s| s.0.clone()).unwrap_or_else(|| self.buffers.clone()),
            color: if sim.is_some() { [1.0, 1.0, 1.0] } else { tint },
            // Transparenzsteuerung: Volumenkörper n % transparent (never fully invisible)
            opacity: if let Some(s) = &sim {
                s.1
            } else if self.transparent {
                (1.0 - self.creo.gfx.transp_pct[0] as f32 / 100.0).max(0.08)
            } else if self.asm_view().is_some() {
                1.0
            } else {
                a.opacity
            },
            style: if sim.is_some() && matches!(self.style, Style::Wireframe | Style::HiddenLine | Style::NoHidden) { Style::ShadedEdges } else { self.style },
            section,
            hl_tris,
            hl_color: SEL,
            hover_tris,
            overlay: self.analysis_overlay(),
            lines,
            glass,
            depth_bias: 0.0004,
        };
        let painter = ui.painter_at(rect);
        super::ui::graphics_background_bg(&painter, rect, self.creo.bg);
        if let Some(rend) = &self.renderer {
            let rend = rend.clone();
            let frame = Arc::new(frame);
            let cb = eframe::egui_glow::CallbackFn::new(move |_info, p| {
                rend.lock().unwrap().paint(p.gl(), &frame);
            });
            painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
        }

        // Screen-size targets keep even small mounting holes easy to hit.
        for (i, marker) in markers {
            let pos = marker + rect.min.to_vec2();
            let hot = target_hole == Some(i);
            let radius = if hot { 10.0 } else { 8.0 };
            painter.circle_stroke(pos, radius + 1.0, Stroke::new(3.0_f32, Color32::from_rgb(18, 64, 75)));
            painter.circle_stroke(pos, radius, Stroke::new(2.0_f32, if hot { Color32::WHITE } else { Color32::from_rgb(97, 240, 220) }));
            painter.circle_filled(pos, 1.75, Color32::WHITE);
        }
        if target_hole.is_some() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
        self.paint_gizmo(&painter, rect.min.to_vec2(), gizmo_hot);
        self.paint_flex_handle(&painter, rect.min.to_vec2(), flex_hot);
        // ---- overlays ----
        let proj = self.camera.projector(size);
        let to_screen = |p: V3| proj.project(p).map(|s| Pos2::new(rect.min.x + s.0, rect.min.y + s.1));
        let chain_line = |ci: usize, col: Color32, w: f32| {
            if let Some(c) = r.topo.chains.get(ci) {
                let mut pts: Vec<Pos2> = c.points.iter().filter_map(|p| to_screen(*p)).collect();
                if c.closed {
                    if let Some(f) = pts.first().copied() {
                        pts.push(f);
                    }
                }
                painter.add(egui::Shape::line(pts, Stroke::new(w, col)));
            }
        };
        for &e in &edges {
            chain_line(e, SEL32, 3.0);
        }
        if let Some(Pick::Edge(e)) = self.hover {
            if !edges.contains(&e) {
                chain_line(e, PRE32, 3.0);
            }
        }
        self.draw_model_grid(&painter, &to_screen);
        self.draw_ar_targets(&painter, &to_screen);
        self.draw_analysis_legend(&painter, rect);
        self.draw_direction_arrow(&painter, &to_screen);
        self.draw_loop_offer(&painter, &to_screen);
        self.draw_annots(&painter, &to_screen);
        self.draw_weld_symbols(&painter, &to_screen);
        self.draw_circuit(&painter, &to_screen);
        self.mech_overlay(&painter, rect);
        self.collab_paint(&painter, rect, &to_screen);
        // exact curves where interfering components cross (solved positions: not when exploded)
        if let Some(a) = self.asm.as_ref().filter(|a| a.interference.is_some() && !a.exploded) {
            for c in &a.interference_curves {
                let pts: Vec<Pos2> = c.pts.iter().filter_map(|p| to_screen(*p)).collect();
                painter.add(egui::Shape::line(pts, Stroke::new(3.0_f32, Color32::from_rgb(230, 30, 30))));
            }
        }
        if self.show_tags && !simple {
            if self.show_planes {
                for p in &r.planes {
                    if self.data.feature(p.id).map(|f| f.hidden).unwrap_or(false) {
                        continue;
                    }
                    let q = plane_quad(p, &r);
                    // tag at the corner nearest the top-left of the screen
                    let corner = q.iter().filter_map(|c| to_screen(*c)).min_by(|a, b| (a.x + a.y).partial_cmp(&(b.x + b.y)).unwrap());
                    if let Some(sp) = corner {
                        datum_tag(&painter, sp + egui::vec2(4.0, 3.0), &p.name, TAG);
                    }
                }
            }
            if self.show_axes {
                for ax in &r.axes {
                    let (_, p1) = axis_segment(ax, &r);
                    if let Some(sp) = to_screen(p1) {
                        datum_tag(&painter, sp + egui::vec2(3.0, -16.0), &ax.name, TAG);
                    }
                }
            }
            if self.show_points {
                for p in &r.points {
                    if let Some(sp) = to_screen(p.p) {
                        datum_tag(&painter, sp + egui::vec2(6.0, -18.0), &p.name, TAG);
                    }
                }
            }
            if csys_on {
                let l = s * 4.0;
                for (d, n) in [(V3::X, "X"), (V3::Y, "Y"), (V3::Z, "Z")] {
                    if let Some(sp) = to_screen(d * (l * 1.12)) {
                        painter.text(sp, egui::Align2::CENTER_CENTER, n, egui::FontId::proportional(11.0), TAG);
                    }
                }
                let name = self.data.feature(CSYS_ID).map(|f| f.name.clone()).unwrap_or("BASIS".into());
                if let Some(sp) = to_screen(V3::ZERO) {
                    datum_tag(&painter, sp + egui::vec2(6.0, 6.0), &name, TAG);
                }
            }
            if self.show_csys {
                let l = s * 3.0;
                for c in &r.csys {
                    if self.data.feature(c.id).map(|f| f.hidden).unwrap_or(false) {
                        continue;
                    }
                    let f = c.frame;
                    for (d, n) in [(f.x, "X"), (f.y, "Y"), (f.z(), "Z")] {
                        if let Some(sp) = to_screen(f.origin + d * (l * 1.12)) {
                            painter.text(sp, egui::Align2::CENTER_CENTER, n, egui::FontId::proportional(11.0), TAG);
                        }
                    }
                    if let Some(sp) = to_screen(f.origin) {
                        datum_tag(&painter, sp + egui::vec2(6.0, 6.0), &c.name, TAG);
                    }
                }
            }
        }
        if self.show_spin && self.sketch.is_none() {
            if let Some(c) = to_screen(self.camera.spin_center) {
                for (d, col) in [(V3::X, Color32::from_rgb(220, 40, 40)), (V3::Y, Color32::from_rgb(30, 160, 50)), (V3::Z, Color32::from_rgb(40, 80, 230))] {
                    let v = egui::vec2(d.dot(self.camera.right()) as f32, -d.dot(self.camera.up()) as f32) * 16.0;
                    painter.line_segment([c, c + v], Stroke::new(2.0_f32, col));
                }
            }
        }
        if let Some(s) = &self.sketch {
            s.draw(&painter);
        }
        if let Some(s) = &mut self.sketch {
            s.overlays(ui.ctx());
        }
        let verifying = self.editor.as_ref().is_some_and(|e| e.verify);
        if self.edit_dims.is_some() && self.creo.gfx.annotations && !verifying {
            self.dims_overlay(ui.ctx(), &painter, rect);
        }
        if self.creo.gfx.annotations && self.sketch.is_none() {
            self.hole_notes_overlay(&painter, rect);
        }
        if self.hover.is_some() && self.sketch.is_none() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let cam = self.camera;
        self.sim_overlay(ui.ctx(), &painter, rect, &|p: V3| cam.project(p, size).map(|s| Pos2::new(rect.min.x + s.0, rect.min.y + s.1)));
    }

    /// Right click while Profil or Drehen is being defined: its most used options.
    fn feature_menu(&mut self, ui: &mut egui::Ui) {
        use super::icons::Icon;
        use super::keymap::Act;
        use super::ribbon::menu_row;
        let Some(ed) = &self.editor else { return };
        let mut change: Option<fn(&mut FeatureKind)> = None;
        let mut sketch = false;
        let mut axis = false;
        let e = |ui: &mut egui::Ui, icon, label: &str, sel: bool, act: Option<Act>| {
            let key = act.map_or(String::new(), |a| navinput::hint(ui.ctx(), a));
            let c = menu_row(ui, Some(icon), label, &key, true, sel).clicked();
            if c {
                ui.close_menu();
            }
            c
        };
        match &ed.feature.kind {
            FeatureKind::Revolve(d) => {
                sketch = e(ui, Icon::Sketch, if d.sketch.is_empty() { "Kontur skizzieren" } else { "Kontur bearbeiten" }, false, Some(Act::InSketch));
                axis = e(ui, Icon::Axis, "Andere Drehachse wählen", false, Some(Act::InAxis));
                ui.separator();
                let full = d.to_ref.is_none() && d.to_point.is_none();
                let angles: [(f64, &str, Act, fn(&mut FeatureKind)); 3] = [
                    (360.0, "Volle Drehung (360°)", Act::InTurn360, |k| turn_to(k, 360.0)),
                    (180.0, "Halbe Drehung (180°)", Act::InTurn180, |k| turn_to(k, 180.0)),
                    (90.0, "Vierteldrehung (90°)", Act::InTurn90, |k| turn_to(k, 90.0)),
                ];
                for (a, label, act, f) in angles {
                    if e(ui, Icon::MoRevolve, label, full && d.angle == Dim::v(a), Some(act)) {
                        change = Some(f);
                    }
                }
                if e(ui, Icon::DepthSymmetric, "Symmetrisch", d.symmetric, Some(Act::InSymmetric)) {
                    change = Some(|k| if let FeatureKind::Revolve(d) = k { d.symmetric = !d.symmetric });
                }
                if e(ui, Icon::Flip, "Drehrichtung umkehren", d.flip, Some(Act::InFlip)) {
                    change = Some(|k| if let FeatureKind::Revolve(d) = k { d.flip = !d.flip });
                }
                ui.separator();
                if e(ui, Icon::RemoveMaterial, "Material entfernen", d.remove, Some(Act::InRemove)) {
                    change = Some(|k| if let FeatureKind::Revolve(d) = k { d.remove = !d.remove });
                }
                if !d.surface && e(ui, Icon::Thicken, "Dünn", d.thin, Some(Act::InThin)) {
                    change = Some(|k| if let FeatureKind::Revolve(d) = k { d.thin = !d.thin });
                }
                ui.separator();
            }
            FeatureKind::Extrude(d) => {
                sketch = e(ui, Icon::Sketch, if d.sketch.is_empty() { "Querschnitt skizzieren" } else { "Querschnitt bearbeiten" }, false, Some(Act::InSketch));
                if e(ui, Icon::Flip, "Richtung umkehren", d.flip, Some(Act::InFlip)) {
                    change = Some(|k| if let FeatureKind::Extrude(d) = k { d.flip = !d.flip });
                }
                if e(ui, Icon::RemoveMaterial, "Material entfernen", d.remove, Some(Act::InRemove)) {
                    change = Some(|k| if let FeatureKind::Extrude(d) = k { d.remove = !d.remove });
                }
                if e(ui, Icon::Thicken, "Dünn", d.thin, Some(Act::InThin)) {
                    change = Some(|k| if let FeatureKind::Extrude(d) = k { d.thin = !d.thin });
                }
                ui.separator();
            }
            _ => {}
        }
        if let Some(f) = change {
            self.update_editor(|x| f(&mut x.kind));
        }
        if axis {
            self.set_pick_target(Some(PickTarget::RevolveAxis));
        }
        if sketch {
            let plane = self.editor.as_ref().is_some_and(|e| e.feature.kind.sketch_plane().is_some());
            if plane {
                self.begin_sketch(Slot::Main);
            } else {
                self.open_sketch_dialog();
            }
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui) {
        menu_spacing(ui);
        use super::icons::Icon;
        use super::keymap::Act;
        use super::ribbon::{menu_entry, menu_key, menu_spacing};
        let p: Option<Pick> = ui.ctx().data(|d| d.get_temp(egui::Id::new("ctx_pick"))).flatten();
        // a key shown in the menu started its feature while the menu was open
        if self.busy() && !ui.ctx().data(|d| d.get_temp(egui::Id::new("ctx_busy"))).unwrap_or(false) {
            ui.close_menu();
            return;
        }
        if self.in_asm() {
            if self.placing() {
                if menu_entry(ui, Icon::Ok, if self.placement_guide().is_some() { "Einbauen" } else { "OK" }, self.can_finish_guided(), false).clicked() {
                    self.place_finish();
                    ui.close_menu();
                }
                if menu_entry(ui, Icon::Cancel, "Abbrechen", true, false).clicked() {
                    self.place_cancel();
                    ui.close_menu();
                }
            } else if let Some(o) = p.and_then(|p| self.owner(p)).filter(|o| self.component(*o).is_some()) {
                self.comp_menu(ui, o);
            } else {
                if menu_entry(ui, Icon::Assemble, "Zusammenbauen...", true, false).clicked() {
                    ui.close_menu();
                    self.assemble_from_file();
                }
                if menu_entry(ui, Icon::CreateComp, "Erzeugen...", true, false).clicked() {
                    ui.close_menu();
                    self.windows.create_comp = Some(self.asm.as_ref().map(|a| a.data.next_part_name()).unwrap_or_default());
                }
            }
            ui.separator();
            if menu_entry(ui, Icon::SavedViews, "Standardausrichtung", true, false).clicked() {
                self.camera.rot = camera::StdView::Standard.rotation();
                self.fit_pending = true;
                ui.close_menu();
            }
            if menu_entry(ui, Icon::Refit, "Einpassen", true, false).clicked() {
                self.fit_pending = true;
                ui.close_menu();
            }
            return;
        }
        let owner = p.and_then(|p| self.owner(p)).filter(|o| self.data.feature(*o).is_some());
        if self.editor.is_none() {
            let planar = self.plane_ref(&p.into_iter().collect::<Vec<_>>()).is_some();
            if planar {
                if menu_key(ui, Icon::Sketch, "Skizze", Act::Sketch, true) {
                    self.start_feature(FeatureKind::new_sketch());
                    ui.close_menu();
                }
                if menu_key(ui, Icon::Extrude, "Profil", Act::Extrude, true) {
                    self.start_feature(FeatureKind::new_extrude());
                    ui.close_menu();
                }
                if menu_key(ui, Icon::Revolve, "Drehen", Act::Revolve, true) {
                    self.start_feature(FeatureKind::new_revolve());
                    ui.close_menu();
                }
                if menu_key(ui, Icon::Hole, "Bohrung", Act::Hole, true) {
                    self.start_feature(FeatureKind::new_hole());
                    ui.close_menu();
                }
                if menu_key(ui, Icon::Plane, "Versatzebene", Act::Plane, true) {
                    self.start_feature(FeatureKind::new_plane());
                    ui.close_menu();
                }
                ui.separator();
            }
            if matches!(p, Some(Pick::Edge(_))) {
                if menu_key(ui, Icon::Round, "Rundung", Act::Round, true) {
                    self.start_feature(FeatureKind::new_round());
                    ui.close_menu();
                }
                if menu_key(ui, Icon::Chamfer, "Fase", Act::Chamfer, true) {
                    self.start_feature(FeatureKind::new_chamfer());
                    ui.close_menu();
                }
                ui.separator();
            }
            if let Some(o) = owner {
                if menu_entry(ui, Icon::EditDims, "Bemaßungen editieren", true, false).clicked() {
                    self.start_edit_dims(o);
                    ui.close_menu();
                }
                if menu_entry(ui, Icon::EditDef, "Definition editieren", true, false).clicked() {
                    self.edit_feature(o);
                    ui.close_menu();
                }
                if menu_entry(ui, Icon::Suppress, "Unterdrücken", true, false).clicked() {
                    self.ask_suppress(&[o]);
                    ui.close_menu();
                }
                if menu_entry(ui, Icon::Hide, "Ausblenden", true, false).clicked() {
                    self.toggle_hidden(&[o]);
                    ui.close_menu();
                }
                if menu_entry(ui, Icon::Delete, "Löschen", true, false).clicked() {
                    self.ask_delete_features(&[o]);
                    ui.close_menu();
                }
                ui.separator();
            }
            if p.is_none() {
                for (icon, label, act, kind) in [
                    (Icon::Sketch, "Skizze", Act::Sketch, FeatureKind::new_sketch as fn() -> FeatureKind),
                    (Icon::Extrude, "Profil", Act::Extrude, FeatureKind::new_extrude),
                    (Icon::MoRevolve, "Drehen", Act::Revolve, FeatureKind::new_revolve),
                    (Icon::Hole, "Bohrung", Act::Hole, FeatureKind::new_hole),
                    (Icon::Plane, "Ebene", Act::Plane, FeatureKind::new_plane),
                ] {
                    if menu_key(ui, icon, label, act, true) {
                        self.start_feature(kind());
                        ui.close_menu();
                    }
                }
                ui.separator();
            }
        } else {
            if menu_entry(ui, Icon::Ok, "OK", true, false).clicked() {
                self.finish_feature();
                ui.close_menu();
                return;
            }
            if menu_entry(ui, Icon::Cancel, "Abbrechen", true, false).clicked() {
                self.cancel_feature();
                ui.close_menu();
                return;
            }
            ui.separator();
            self.feature_menu(ui);
        }
        if menu_entry(ui, Icon::SavedViews, "Standardausrichtung", true, false).clicked() {
            self.camera.rot = camera::StdView::Standard.rotation();
            self.fit_pending = true;
            ui.close_menu();
        }
        if menu_entry(ui, Icon::Refit, "Einpassen", true, false).clicked() {
            self.fit_pending = true;
            ui.close_menu();
        }
    }
}

/// Drehen by a fixed angle, without an end reference.
pub(super) fn turn_to(k: &mut FeatureKind, angle: f64) {
    if let FeatureKind::Revolve(d) = k {
        d.angle = Dim::v(angle);
        d.angle2 = None;
        d.to_ref = None;
        d.to_point = None;
    }
}
