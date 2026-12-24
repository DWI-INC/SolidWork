//! Scripted demo scenes and automatic screenshots (FREO_DEMO=<scene> FREO_SHOT=<file.png>).
//! Used for documentation images and visual regression checks.

use super::sketcher::{SkSel, Tool};
use super::*;
use crate::sketch::sketch::{SkCType, SkConstraint, SkKind};
use eframe::egui;
use std::sync::atomic::{AtomicU32, Ordering};

static FRAME: AtomicU32 = AtomicU32::new(0);

fn feat(id: u64, name: &str, kind: FeatureKind) -> Feature {
    Feature { id, name: name.into(), suppressed: false, hidden: false, kind }
}

pub fn bracket() -> ModelData {
    let mut m = ModelData::new_part("BRACKET");
    m.parameters.push(Parameter { name: "W".into(), expr: "120".into(), note: "Plattenbreite".into(), kind: Default::default(), unit: String::new() });
    m.parameters.push(Parameter { name: "T".into(), expr: "20".into(), note: "Plattendicke".into(), kind: Default::default(), unit: String::new() });
    let mut sk = Sketch::rect(120.0, 80.0, 0.0, 0.0);
    let l = sk.entities[0].id;
    let (a, b) = (sk.entities[0].pts[0], sk.entities[0].pts[1]);
    let mut d = SkConstraint::new(SkCType::Distance, vec![a, b], vec![l]);
    d.value = 120.0;
    d.expr = Some("W".into());
    d.label = V2::new(0.0, -12.0);
    sk.add_constraint(d);
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(TOP_ID));
    e.sketch = sk;
    e.depth = Dim("T".into());
    m.features.push(feat(10, "Profil 1", FeatureKind::Extrude(e)));
    let FeatureKind::Extrude(mut boss) = FeatureKind::new_extrude() else { unreachable!() };
    boss.plane = Some(PlaneRef::Face(FaceRef { point: V3::new(0.0, 20.0, 0.0), normal: V3::Y, owner: None, key: None }));
    boss.sketch = Sketch::circle(18.0, 0.0, 0.0);
    boss.depth = Dim::v(30.0);
    m.features.push(feat(11, "Profil 2", FeatureKind::Extrude(boss)));
    let FeatureKind::Hole(mut h) = FeatureKind::new_hole() else { unreachable!() };
    h.plane = Some(PlaneRef::Face(FaceRef { point: V3::new(-40.0, 20.0, 20.0), normal: V3::Y, owner: None, key: None }));
    h.x = Dim::v(-45.0);
    h.y = Dim::v(25.0);
    h.ty = HoleType::Counterbore;
    h.through_all = true;
    h.diameter = Dim::v(9.0);
    h.cb_diameter = Dim::v(15.0);
    m.features.push(feat(12, "Bohrung 1", FeatureKind::Hole(h)));
    let FeatureKind::Pattern(mut p) = FeatureKind::new_pattern() else { unreachable!() };
    p.features = vec![12];
    p.count1 = Dim::v(2.0);
    p.spacing1 = Dim::v(90.0);
    p.use_dir2 = true;
    p.count2 = Dim::v(2.0);
    p.spacing2 = Dim::v(50.0);
    m.features.push(feat(13, "Muster 1", FeatureKind::Pattern(p)));
    let FeatureKind::Hole(mut h2) = FeatureKind::new_hole() else { unreachable!() };
    h2.plane = Some(PlaneRef::Face(FaceRef { point: V3::new(0.0, 50.0, 0.0), normal: V3::Y, owner: None, key: None }));
    h2.diameter = Dim::v(16.0);
    h2.through_all = true;
    m.features.push(feat(14, "Bohrung 2", FeatureKind::Hole(h2)));
    m.next_id = 20;
    m
}

/// The bracket with a 10 × 6 pattern of small counterbored holes (about 116 000 polygons):
/// a heavy part for profiling (FREO_DEMO=heavy, heavyasm).
pub fn heavy_part() -> ModelData {
    let mut m = bracket();
    for f in &mut m.features {
        match &mut f.kind {
            FeatureKind::Pattern(p) => {
                p.count1 = Dim::v(10.0);
                p.spacing1 = Dim::v(10.0);
                p.count2 = Dim::v(6.0);
                p.spacing2 = Dim::v(-10.0);
            }
            FeatureKind::Hole(h) if f.id == 12 => {
                h.diameter = Dim::v(4.0);
                h.cb_diameter = Dim::v(7.0);
            }
            _ => {}
        }
    }
    m
}

/// The sample assembly with the heavy part added beside it (fixed).
pub fn heavy_assembly() -> crate::model::assembly::AssemblyData {
    use crate::model::assembly::*;
    let mut data = sample_assembly();
    let mut heavy = heavy_part();
    heavy.name = "HEAVY".into();
    data.add_part(heavy, None);
    let mut c = Component::new(110, "HEAVY", Placement::translation(V3::new(0.0, 0.0, 150.0)));
    c.constraints.push(AsmConstraint::new(AsmCType::Fix));
    data.components.push(c);
    data.next_id = 111;
    data
}

fn extrude_on(plane: u64, sk: Sketch, depth: f64, remove: bool, symmetric: bool, flip: bool) -> FeatureKind {
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(plane));
    e.sketch = sk;
    e.depth = Dim::v(depth);
    e.remove = remove;
    e.flip = flip;
    if symmetric {
        e.depth_type = DepthType::Symmetric;
    }
    FeatureKind::Extrude(e)
}

fn tint(m: &mut ModelData, c: [f32; 3]) {
    m.appearance.color = c;
}

/// Sample assembly: base plate, pillow block, shaft and two bolts, fully constrained.
pub fn sample_assembly() -> crate::model::assembly::AssemblyData {
    use crate::model::assembly::*;
    let mut base = ModelData::new_part("BASE_PLATE");
    base.features.push(feat(10, "Profil 1", extrude_on(TOP_ID, Sketch::rect(200.0, 100.0, 0.0, 0.0), 15.0, false, false, false)));
    let mut holes = Sketch::default();
    for x in [-75.0, 75.0] {
        let c = holes.add_point(V2::new(x, 0.0));
        holes.add_circle(c, 5.25);
    }
    base.features.push(feat(11, "Profil 2", extrude_on(TOP_ID, holes, 100.0, true, true, false)));
    base.next_id = 20;
    tint(&mut base, [0.62, 0.66, 0.72]);
    let mut block = ModelData::new_part("PILLOW_BLOCK");
    block.features.push(feat(10, "Profil 1", extrude_on(TOP_ID, Sketch::rect(80.0, 50.0, 0.0, 0.0), 60.0, false, false, false)));
    block.features.push(feat(11, "Profil 2", extrude_on(FRONT_ID, Sketch::circle(15.25, 0.0, 35.0), 100.0, true, true, false)));
    block.next_id = 20;
    tint(&mut block, [0.92, 0.70, 0.36]);
    let mut shaft = ModelData::new_part("SHAFT");
    shaft.features.push(feat(10, "Profil 1", extrude_on(TOP_ID, Sketch::circle(15.0, 0.0, 0.0), 160.0, false, false, false)));
    shaft.next_id = 20;
    tint(&mut shaft, [0.55, 0.69, 0.88]);
    let mut bolt = ModelData::new_part("BOLT_M10");
    bolt.features.push(feat(10, "Profil 1", extrude_on(TOP_ID, Sketch::circle(9.0, 0.0, 0.0), 8.0, false, false, false)));
    bolt.features.push(feat(11, "Profil 2", extrude_on(TOP_ID, Sketch::circle(5.0, 0.0, 0.0), 25.0, false, false, true)));
    bolt.next_id = 20;
    tint(&mut bolt, [0.48, 0.74, 0.55]);
    let rb = regen::run(&base);
    let rk = regen::run(&block);
    let rs = regen::run(&shaft);
    let rt = regen::run(&bolt);
    let face = |r: &RegenResult, n: V3, y: f64| {
        let t = &r.topo;
        t.face_ref((0..t.faces.len()).find(|&f| t.faces[f].planar && t.faces[f].normal.dot(n) > 0.999 && (t.faces[f].center.y - y).abs() < 1e-6).unwrap())
    };
    let cyl = |r: &RegenResult, sx: f64| {
        let t = &r.topo;
        t.surface_ref((0..t.faces.len()).find(|&f| !t.faces[f].planar && t.faces[f].center.x * sx >= -1e-6).unwrap())
    };
    let surf = |comp: u64, face: FaceRef, planar: bool| Some(AsmRef::Surface { comp, face, planar });
    let con = |ty, a, b, offset| AsmConstraint { ty, a, b, offset, sign: 0.0, enabled: true };
    let mut asm = AssemblyData::new("ASM0001");
    for p in [base.clone(), block.clone(), shaft.clone(), bolt.clone()] {
        asm.add_part(p, None);
    }
    let mut c = Component::new(100, "BASE_PLATE", Placement::default());
    c.constraints.push(AsmConstraint::new(AsmCType::Default));
    asm.components.push(c);
    let mut c = Component::new(101, "PILLOW_BLOCK", Placement::translation(V3::new(0.0, 40.0, 0.0)));
    c.constraints = vec![
        con(AsmCType::Coincident, surf(101, face(&rk, -V3::Y, 0.0), true), surf(100, face(&rb, V3::Y, 15.0), true), 0.0),
        con(AsmCType::Coincident, Some(AsmRef::Plane { comp: 101, id: FRONT_ID }), Some(AsmRef::AsmPlane(FRONT_ID)), 0.0),
        con(AsmCType::Coincident, Some(AsmRef::Plane { comp: 101, id: RIGHT_ID }), Some(AsmRef::AsmPlane(RIGHT_ID)), 0.0),
    ];
    asm.components.push(c);
    let mut c = Component::new(102, "SHAFT", Placement { rot: glam::DQuat::from_rotation_x(1.2), pos: V3::new(0.0, 60.0, -60.0) });
    c.constraints = vec![
        con(AsmCType::Coincident, surf(102, cyl(&rs, 1.0), false), surf(101, cyl(&rk, 1.0), false), 0.0),
        con(AsmCType::Distance, Some(AsmRef::Plane { comp: 102, id: TOP_ID }), Some(AsmRef::AsmPlane(FRONT_ID)), -80.0),
    ];
    asm.components.push(c);
    for (id, sx) in [(103u64, -1.0), (104, 1.0)] {
        let mut c = Component::new(id, "BOLT_M10", Placement::translation(V3::new(75.0 * sx, 30.0, 0.0)));
        c.constraints = vec![
            con(AsmCType::Coincident, surf(id, cyl(&rt, 1.0), false), surf(100, cyl(&rb, sx), false), 0.0),
            con(AsmCType::Coincident, surf(id, face(&rt, -V3::Y, 0.0), true), surf(100, face(&rb, V3::Y, 15.0), true), 0.0),
        ];
        asm.components.push(c);
    }
    asm.next_id = 105;
    asm
}

impl App {
    fn add_vertical_rounds(&mut self, id: u64) {
        let r = regen::run(&self.data);
        let FeatureKind::Round(mut rd) = FeatureKind::new_round() else { return };
        rd.sets[0].radius = Dim::v(10.0);
        for (i, c) in r.topo.chains.iter().enumerate() {
            if c.is_straight() && (c.points[0].y - c.points.last().unwrap().y).abs() > 1.0 && c.points.iter().all(|q| q.x.abs() > 59.0) {
                rd.sets[0].edges.push(r.topo.edge_ref(i));
            }
        }
        self.data.features.push(feat(id, "Rundung 1", FeatureKind::Round(rd)));
    }

    pub fn demo_setup(&mut self, scene: &str) {
        // FREO_DEMO=tab:<name> shows a ribbon tab on the bracket, tab0:<name> on an empty part
        let tab_of = |t: &str| match t {
            "model" => Some(Tab::Model),
            "analysis" => Some(Tab::Analysis),
            "livesim" => Some(Tab::LiveSim),
            "print" => Some(Tab::Print),
            "annot" => Some(Tab::Annot3d),
            "tools" => Some(Tab::Tools),
            "view" => Some(Tab::View),
            "collab" => Some(Tab::Collab),
            "flex" => Some(Tab::Flex),
            "apps" => Some(Tab::Apps),
            "htl" => Some(Tab::Htl),
            _ => None,
        };
        // FREO_DEMO=collab:<scene> shows a session with three more programs (collab/demo.rs)
        if let Some(which) = scene.strip_prefix("collab:") {
            return self.collab_demo(which);
        }
        // FREO_DEMO=weld[:<view>] shows the welded demo frame in the Schweißen application
        if scene == "weld" || scene.starts_with("weld:") {
            self.weld_demo(scene.strip_prefix("weld:").unwrap_or(""));
            return;
        }
        // FREO_DEMO=blech:<scene> shows the sheet metal demo part (see `blech_demo`)
        if let Some(which) = scene.strip_prefix("blech:") {
            self.blech_demo(which);
            return;
        }
        // FREO_DEMO=flex:<view> shows the Flexible Modellierung demo part (src/app/flex.rs)
        if let Some(which) = scene.strip_prefix("flex:") {
            return self.demo_flex(which);
        }
        // FREO_DEMO=app:<tool> opens a tool of the Anwendungen tab on the bracket
        if let Some(which) = scene.strip_prefix("app:") {
            self.data = bracket();
            self.regenerate(false);
            self.fit_pending = true;
            self.tab = Tab::Apps;
            self.demo_app_tool(which);
            return;
        }
        // FREO_DEMO=mech:<view> opens the Mechanismus application on a four-bar linkage
        if let Some(which) = scene.strip_prefix("mech:") {
            self.mech_demo(which);
            return;
        }
        // FREO_DEMO=cnc:<view> computes the bracket on a mill and shows the CNC simulation
        if let Some(which) = scene.strip_prefix("cnc:") {
            // FREO_DEMO_KEEP: machine the part that was opened instead of the bracket
            if std::env::var_os("FREO_DEMO_KEEP").is_none() {
                self.data = bracket();
                self.add_vertical_rounds(15);
            }
            self.regenerate(false);
            self.cnc_open();
            self.fit_pending = true;
            if let Some(m) = crate::cam::machines::all_machines().into_iter().find(|m| m.name() == "Haas Mini Mill") {
                self.cnc.setup.machine = m;
            }
            if which.contains("wood") {
                self.cnc.setup.material = crate::cam::materials::MATERIALS.iter().position(|m| m.name.starts_with("Nussbaum")).unwrap_or(0);
            }
            if which.contains("prepare") {
                return;
            }
            self.cnc_sync_part();
            self.cnc_compute_blocking();
            if which.contains("half") {
                self.cnc.t = self.cnc.total() * 0.45;
            }
            self.cnc.deviation = which.contains("dev");
            self.cnc.report_open = which.contains("report");
            return;
        }
        // FREO_DEMO=d2:<view> opens the 2D-Konstruktion on the sample mounting plate
        // (views: plan, select, layers, plot, circle, trim, paper, new; pages insert, annotate,
        // view, manage, output; browser[=query]; cmd=<id> runs a ribbon command)
        if let Some(which) = scene.strip_prefix("d2:") {
            if which == "new" {
                self.new_dialog = Some(super::assembly::NewDialog::new(super::assembly::NewKind::Draft2d));
                return;
            }
            self.leave_home();
            self.d2.set_session(crate::draft::demo_session());
            self.d2_open();
            self.d2.paper = !which.contains("dark");
            if which.contains("select") {
                // the bore Ø40
                let hs: Vec<crate::draft::doc::Handle> = self.d2.s.doc().map(|d| d.model.iter().filter(|e| matches!(&e.kind, crate::draft::doc::EntityKind::Circle(c) if (c.radius - 20.0).abs() < 1e-9)).map(|e| e.handle).collect()).unwrap_or_default();
                self.d2.s.set_selection(hs);
            }
            if which.contains("layers") {
                self.d2.layers_open = true;
            }
            if which.contains("plot") {
                self.d2.plot = Some(super::draft2d::PlotDlg { paper: 0, ..Default::default() });
            }
            if which.contains("circle") {
                self.d2.type_line("KREIS");
                self.d2.type_line("140;110");
            }
            if which.contains("line") {
                self.d2.s.settings.orthomode = true;
                self.d2.type_line("LINIE");
                self.d2.type_line("130;100");
            }
            if which.contains("trim") {
                self.d2.type_line("STUTZEN");
            }
            if which.contains("param") {
                self.d2.page = super::draft2d::D2Page::Param;
                self.d2.params_open = true;
                // the outline of the plate, constrained automatically
                let hs: Vec<String> = self.d2.s.doc().map(|d| d.model.iter().filter(|e| e.common.layer == "KONTUR").map(|e| e.handle.hex()).collect()).unwrap_or_default();
                let _ = self.d2.s.execute("autoconstrain", &serde_json::json!({ "handles": hs }));
            }
            if which.contains("symbols") {
                self.d2.symbols_open = true;
            }
            // the other ribbon pages, the command browser and a command's settings dialog
            use super::draft2d::D2Page;
            for (k, page) in [("insert", D2Page::Insert), ("annotate", D2Page::Annotate), ("view", D2Page::View), ("manage", D2Page::Manage), ("output", D2Page::Output)] {
                if which.contains(k) {
                    self.d2.page = page;
                }
            }
            if let Some(q) = which.split(',').find_map(|p| p.strip_prefix("browser=")) {
                self.d2.browser = Some(q.to_string());
            } else if which.contains("browser") {
                self.d2.browser = Some(String::new());
            }
            if let Some(id) = which.split(',').find_map(|p| p.strip_prefix("cmd=")) {
                self.d2_invoke(id);
            }
            if which.contains("3d") {
                // solids beside the plate: a block with a bore and a rounded edge, a cone, a torus
                use serde_json::json;
                let s = &mut self.d2.s;
                let hx = |r: Result<serde_json::Value, _>| r.ok().and_then(|v: serde_json::Value| v["handle"].as_str().or_else(|| v["handles"][0].as_str()).map(String::from)).unwrap_or_default();
                let b = hx(s.execute("box", &json!({"corner": [240, 0, 0], "other": [320, 60, 0], "height": 40})));
                let c = hx(s.execute("cylinder", &json!({"center": [280, 30, 0], "radius": 15, "height": 40})));
                let _ = s.execute("subtract", &json!({"from": [b], "remove": [c]}));
                let _ = s.execute("filletedge", &json!({"handle": b, "radius": 8, "edges": [[320, 0, 20]]}));
                let _ = s.execute("cone", &json!({"center": [360, 30, 0], "radius": 25, "height": 60}));
                let _ = s.execute("torus", &json!({"center": [280, 120, 10], "radius": 30, "tube": 10}));
                self.d2.page = super::draft2d::D2Page::Model3d;
                self.d2_view3d("seiso");
                if which.contains("hidden") {
                    self.d2_set_style(crate::app::render::Style::HiddenLine);
                }
                if which.contains("pick") {
                    self.d2.s.set_selection(crate::draft::doc::Handle::parse_hex(&b).into_iter().collect());
                }
            }
            if which.contains("sheet") {
                self.d2.page = super::draft2d::D2Page::Blatt;
                let spec = crate::draft::sheet::SheetSpec::new("Blatt 1");
                if crate::draft::sheet::new_sheet(&mut self.d2.s, &spec).is_ok() {
                    self.d2.show_space("Blatt 1");
                }
            }
            return;
        }
        // FREO_DEMO=mould:<view> opens Formenbau on the demo housing: draft (draft colours),
        // parting (line and surface), feed (sprue, runner, gate, cooling), split (opened halves),
        // half (half open), closed, dialogs (Schwindung and Anguss dialogs)
        if let Some(which) = scene.strip_prefix("mould:") {
            if std::env::var_os("FREO_DEMO_KEEP").is_none() {
                self.data = super::formenbau::demo_part();
            }
            self.regenerate(false);
            self.mould_open();
            self.mould.setup.shrink = crate::apps::mould::Shrink::iso(0.6);
            self.mould.show_draft = which.contains("draft");
            self.mould.show_parting = true;
            self.mould.show_surface = which.contains("parting");
            if which.contains("feed") || which.contains("split") || which.contains("half") || which.contains("closed") {
                self.mould.setup = self.mould.setup.clone().with_feed();
            }
            if which.contains("dialogs") {
                self.mould.shrink_dlg = true;
                self.mould.feed_dlg = true;
            }
            self.mould_sync();
            if which.contains("split") || which.contains("half") || which.contains("closed") {
                self.mould_split_blocking();
                self.mould.open_t = if which.contains("half") { 0.45 } else if which.contains("closed") { 0.0 } else { 1.0 };
            }
            return;
        }
        // FREO_DEMO=pcb:<view> opens the Leiterplatte application on the sample LED blinker
        if let Some(which) = scene.strip_prefix("pcb:") {
            self.data = bracket();
            self.regenerate(false);
            let routed = which.contains("routed") || which.contains("drc") || which.contains("3d");
            let mut pr = super::pcb::demo_project(routed);
            if which.contains("erc") {
                pr.schematic.symbols.retain(|x| !x.lib.ends_with("PWR_FLAG"));
            }
            if which.contains("drc") {
                // a track squeezed past a pad of another net
                let u1 = &pr.board.footprints[pr.board.find_fp("U1").unwrap()];
                let (lo, hi) = u1.pad_hull(0).bbox();
                let y = lo.y - 0.1 - 0.125;
                pr.board.tracks.push(crate::pcb::board::Track { a: crate::pcb::geom::p(lo.x - 3.0, y), b: crate::pcb::geom::p(hi.x + 1.5, y), width: 0.25, layer: crate::pcb::board::F_CU, net: "CV".into() });
            }
            if which.contains("hier") {
                crate::pcb::demo::add_extension(&mut pr.schematic);
            }
            self.pcb_open();
            self.pcb.set_project(pr);
            if which.contains("insheet") {
                self.pcb.path = vec![0];
            }
            if which.contains("symed") {
                self.pcb.lib_sel = Some("Timer:NE555P".into());
                self.pcb_open_symbol_editor();
            }
            if which.contains("fped") {
                let mut ed = super::pcb_editors::FpEditor::new();
                ed.gen = 2;
                ed.name = "QFN-32_5x5mm_P0.5mm".into();
                ed.gens[2] = crate::pcb::footprints::Gen::Quad { per_side: 8, pitch: 0.5, span: 4.9, pw: 0.8, ph: 0.25, ep: 3.1 };
                self.pcb.fp_ed = Some(ed);
            }
            if which.starts_with("sch") || which.starts_with("lib") || which.starts_with("erc") {
                self.pcb.view = super::pcb::PcbView::Schematic;
            } else {
                self.pcb.view = super::pcb::PcbView::Board;
            }
            if which.contains("lib") {
                self.pcb.lib_filter = "USB".into();
                self.pcb.lib_sel = Some("Connector:USB_C_Receptacle_PowerOnly_6P".into());
            }
            if which.contains("erc") {
                self.pcb_run_erc();
            }
            if which.contains("drc") {
                self.pcb_run_drc();
            }
            if which.contains("sel") {
                self.pcb.sel = Some(super::pcb::PSel::Fp(self.pcb.project.board.find_fp("J1").unwrap()));
            }
            if which.contains("route") && !routed {
                // a track being laid from R3 towards D1
                let b = &self.pcb.project.board;
                let r3 = &b.footprints[b.find_fp("R3").unwrap()];
                let k = r3.fp.pads.iter().position(|q| q.num == "1").unwrap();
                let start = r3.pad_pos(k);
                let net = r3.nets[k].clone();
                self.pcb.tool = super::pcb::PTool::Route;
                self.pcb.hl_net = Some(net.clone());
                self.pcb.route = Some(super::pcb::Route { net, layer: crate::pcb::board::F_CU, pts: vec![start], width: 0.25, pair: None });
                self.pcb.mouse = start + crate::pcb::geom::p(3.0, -5.0);
            }
            if which.contains("showcase") {
                self.pcb.project.board = crate::pcb::demo::showcase();
                self.pcb.project.name = "BAUTEILE".into();
            }
            if which.contains("3d") {
                self.pcb_make_3d();
                if which.contains("close") {
                    // closer, from the front-left
                    self.camera.rot = glam::DQuat::from_axis_angle(glam::DVec3::Y, 25f64.to_radians()) * glam::DQuat::from_axis_angle(glam::DVec3::X, -(38f64.to_radians()));
                }
            }
            return;
        }
        // FREO_DEMO=roundcorner:<all|unequal|pocket>[,zoom]: a 60 x 40 x 30 block whose edges
        // are rounded so that three rounds meet in each corner (vertex blend)
        if let Some(which) = scene.strip_prefix("roundcorner:") {
            let mut m = ModelData::new_part("ECKE");
            let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
            e.plane = Some(PlaneRef::Datum(FRONT_ID));
            e.sketch = Sketch::rect(60.0, 40.0, 0.0, 0.0);
            e.depth = Dim::v(30.0);
            m.features.push(feat(10, "Profil 1", FeatureKind::Extrude(e)));
            if which.contains("pocket") {
                let FeatureKind::Extrude(mut c) = FeatureKind::new_extrude() else { unreachable!() };
                c.plane = Some(PlaneRef::Datum(FRONT_ID));
                c.sketch = Sketch::rect(30.0, 20.0, 0.0, 0.0);
                c.depth = Dim::v(15.0);
                c.remove = true;
                m.features.push(feat(11, "Tasche 1", FeatureKind::Extrude(c)));
            }
            self.data = m;
            let r = regen::run(&self.data);
            let FeatureKind::Round(mut rd) = FeatureKind::new_round() else { return };
            rd.sets[0].radius = Dim::v(6.0);
            let mut small = RoundSet::new(3.0);
            small.radius = Dim::v(3.0);
            for (i, c) in r.topo.chains.iter().enumerate() {
                let vertical = (c.points[0].z - c.points.last().unwrap().z).abs() > 1.0;
                if which.contains("pocket") {
                    if !c.convex {
                        rd.sets[0].edges.push(r.topo.edge_ref(i));
                    }
                } else if which.contains("unequal") && !vertical {
                    small.edges.push(r.topo.edge_ref(i));
                } else {
                    rd.sets[0].edges.push(r.topo.edge_ref(i));
                }
            }
            if !small.edges.is_empty() {
                rd.sets.push(small);
            }
            self.data.features.push(feat(20, "Rundung 1", FeatureKind::Round(rd)));
            self.regenerate(false);
            self.fit_pending = true;
            if which.contains("pocket") {
                // the pocket opens on the back (z = 0): look at it from behind
                self.camera.rot = glam::DQuat::from_axis_angle(glam::DVec3::Y, std::f64::consts::PI) * super::camera::StdView::Standard.rotation();
            }
            if which.contains("zoom") {
                self.fit_pending = false;
                let corner = if which.contains("pocket") { V3::new(-15.0, 10.0, 15.0) } else { V3::new(30.0, 20.0, 30.0) };
                self.camera.target = if which.contains("pocket") { corner + V3::new(4.0, -4.0, -4.0) } else { corner - V3::new(4.0, 4.0, 4.0) };
                self.camera.spin_center = self.camera.target;
                self.camera.scale = 26.0;
            }
            return;
        }
        // FREO_DEMO=cams[:<view>] shows the Maschinenkameras (see `cams_demo`)
        if scene == "cams" || scene.starts_with("cams:") {
            self.data = bracket();
            self.regenerate(false);
            self.fit_pending = true;
            return self.cams_demo(scene.strip_prefix("cams:").unwrap_or(""));
        }
        // FREO_DEMO=print:<view> slices the bracket and shows the 3D-Druck preview
        if let Some(which) = scene.strip_prefix("print:") {
            self.data = bracket();
            self.add_vertical_rounds(15);
            if which.contains("big") {
                // a large print: Ø190 × 150 mm cylinder with gyroid infill (millions of moves)
                let mut m = ModelData::new_part("GROSS");
                let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
                e.plane = Some(PlaneRef::Datum(TOP_ID));
                e.sketch = Sketch::circle(95.0, 0.0, 0.0);
                e.depth = Dim::v(150.0);
                m.features.push(Feature { id: 10, name: "Profil 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(e) });
                self.data = m;
            }
            self.regenerate(false);
            self.print_open();
            if which.contains("big") {
                self.print.settings.process.infill_pattern = crate::slicer::config::InfillPattern::Gyroid;
                self.print.settings.process.infill_density = 0.25;
            }
            self.fit_pending = true;
            self.print.settings.process.support = which.contains("support");
            self.print.zoff_open = which.contains("zoff");
            self.print.net_open = which.contains("net");
            if let Ok(q) = std::env::var("FREO_PRINT_SEARCH") {
                self.print.search = q;
            }
            if let Some(t) = which.split_once("tab").and_then(|(_, s)| s.chars().next()).and_then(|c| c.to_digit(10)) {
                self.print.panel_tab = t as usize;
            }
            if which.contains("web") {
                self.print_open_web();
            }
            // print:filament shows the spool at the printer; print:filamentanim<seconds> shows
            // the spool swap (PLA Basic → PETG Basic) standing at that time
            if which.contains("filament") {
                use crate::app::filament_swap as fs;
                self.print.in_printer = true;
                let fils = crate::slicer::printers::filament_presets();
                if let Some(mut f) = fils.iter().find(|f| f.name == "Bambu Lab PLA Basic").cloned() {
                    if let Some(v) = fs::line_variants("PLA Basic").into_iter().find(|v| v.color.contains("Orange")).or_else(|| fs::line_variants("PLA Basic").into_iter().next()) {
                        f.color = v.hex[0];
                        f.spool = v.id.clone();
                    }
                    self.print.settings.filament = f;
                }
                if let Some(t) = which.split_once("filamentanim").and_then(|(_, s)| s.parse::<f32>().ok()) {
                    if let Some(mut f) = fils.iter().find(|f| f.name == "Bambu Lab PETG Basic").cloned() {
                        if let Some(v) = fs::line_variants("PETG Basic").into_iter().find(|v| v.color.contains("Blue")) {
                            f.color = v.hex[0];
                            f.spool = v.id.clone();
                        }
                        let old = self.print.settings.filament.clone();
                        self.print_swap_filament(old, f);
                        if let Some(a) = self.print.fil_anim.as_mut() {
                            a.hold = Some(t);
                        }
                    }
                }
                self.fit_pending = true;
                return;
            }
            // print:nozzle opens the nozzle picker for PLA-CF; print:nozzleanim<seconds> shows
            // the swap animation standing at that time
            if which.contains("nozzle") {
                let cf = crate::slicer::printers::filament_presets().into_iter().find(|f| f.material == crate::slicer::config::Material::PlaCf);
                if let Some(f) = cf {
                    self.print.settings.filament = f;
                }
                if let Some(t) = which.split_once("nozzleanim").and_then(|(_, s)| s.parse::<f32>().ok()) {
                    self.print_nozzle_start(crate::slicer::config::NozzleKind::Brass, crate::slicer::config::NozzleKind::RubyTip, Some(t));
                } else {
                    self.print_nozzle_check();
                }
                return;
            }
            if which.contains("prepare") {
                return;
            }
            if which.contains("events") {
                use crate::slicer::config::{EventKind, LayerEvent};
                self.print.settings.events = vec![
                    LayerEvent { layer: 12, kind: EventKind::Pause, note: "Magnete einlegen".into(), ..Default::default() },
                    LayerEvent { layer: 30, kind: EventKind::FilamentChange, color: [40, 90, 220], ..Default::default() },
                ];
                self.print.panel_tab = 8;
                self.print.ev_layers = "12, 30".into();
            }
            self.print_slice_blocking();
            self.print.mode = if which.contains("feature") { super::print3d::ColorMode::Feature } else if which.contains("speed") { super::print3d::ColorMode::Speed } else { super::print3d::ColorMode::Realistic };
            if let Some(l) = which.split_once("layer").and_then(|(_, s)| s.split(|c: char| !c.is_ascii_digit()).next()).and_then(|s| s.parse::<usize>().ok()) {
                self.print.layer_hi = l;
            }
            return;
        }
        if let Some(which) = scene.strip_prefix("sim:") {
            self.data = bracket();
            self.add_vertical_rounds(15);
            self.regenerate(false);
            self.demo_sim(which);
            self.fit_pending = true;
            return;
        }
        if let Some((pre, t)) = scene.split_once(':') {
            if let Some(tab) = tab_of(t) {
                if pre == "tab" {
                    self.data = bracket();
                    self.add_vertical_rounds(15);
                    self.regenerate(false);
                } else {
                    self.new_part_named("PRT0001");
                }
                self.tab = tab;
                if tab == Tab::Print {
                    self.print.open = true;
                }
                self.fit_pending = true;
                return;
            }
        }
        match scene {
            "home" => {
                self.go_home();
            }
            "settings" => self.open_settings(None),
            // FREO_DEMO=settings:<keys|clash|mouse|pad|keyboard|cams>: a page of the Einstellungen
            s if s.starts_with("settings:") => {
                use super::keymap::{pressed, Act};
                use super::settings::SetPage;
                let page = match &s[9..] {
                    "mouse" => SetPage::Mouse,
                    "pad" => SetPage::Pad,
                    "keyboard" => SetPage::Keyboard,
                    "cams" => SetPage::Cams,
                    _ => SetPage::Keys,
                };
                self.open_settings(Some(page));
                if s.ends_with("clash") {
                    let key = |key| pressed(&[egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
                    self.input.prefs.keys.assign(Act::Save, 1, key(egui::Key::F2));
                    self.input.capture = Some((Act::Round, 1));
                    if let Some(ch) = key(egui::Key::X) {
                        self.input.captured(ch);
                    }
                }
            }
            // FREO_DEMO=delround:<file>:<feature name>: open the file, select the feature in the tree
            // and on the face under the cursor, then delete it (the crash report of deleting a round)
            s if s.starts_with("delround:") => {
                let rest = &s[9..];
                if let Some((file, name)) = rest.rsplit_once(':') {
                    self.load(std::path::PathBuf::from(file));
                    if let Some(id) = self.data.features.iter().find(|f| f.name == name).map(|f| f.id) {
                        let faces = self.faces_of_feature(id);
                        // what the window holds while the user works: hover, selection, mini toolbar
                        self.hover = faces.last().map(|&f| Pick::Face(f));
                        self.selection = faces.iter().map(|&f| Pick::Face(f)).collect();
                        self.tree_selection = vec![id];
                        if std::env::var_os("FREO_DEMO_ASK").is_some() {
                            self.ask_delete_features(&[id]);
                        } else {
                            self.delete_features(&[id]);
                        }
                        eprintln!("DELROUND deleted {} -> {} features, errors {:?}", name, self.data.features.len(), self.result.errors);
                    }
                }
            }
            // FREO_DEMO=home:<servers|display|colors|session|nav> shows a Startseite dialog
            s if s.starts_with("home:") => {
                self.go_home();
                match &s[5..] {
                    "servers" => {
                        self.creo.hm.servers = vec![
                            super::home::Server { name: "Arbeitsverzeichnis".into(), addr: self.work_dir.display().to_string() },
                            super::home::Server { name: "Schulserver".into(), addr: "smb://htl-server/cad".into() },
                        ];
                        self.creo.hm.server_dlg = Some(super::home::ServerDlg { sel: Some(0), ..Default::default() });
                    }
                    "display" => self.open_display_dialog(),
                    "fenster" => {
                        for (n, k) in [("BRACKET", super::home::SessionKind::Part), ("GETRIEBE", super::home::SessionKind::Assembly)] {
                            let p = self.work_dir.join(format!("{}.swprt", n.to_lowercase()));
                            self.creo.hm.session.push(super::home::SessionItem { name: n.into(), kind: k, path: p });
                        }
                    }
                    t if t.starts_with("trail=") => {
                        self.start_trail(std::path::PathBuf::from(&t[6..]));
                        self.windows.messages = true;
                    }
                    "colors" => self.open_colors_dialog(),
                    "question" => self.ask_save("DEMO", |_, _| {}),
                    "question_drop" => self.ask_drop_work("Skizze", "Die Änderungen an dieser Skizze gehen verloren.", |_| {}),
                    "session" => {
                        let p = self.work_dir.join("demo.swprt");
                        self.creo.hm.session.push(super::home::SessionItem { name: "DEMO".into(), kind: super::home::SessionKind::Part, path: p });
                        self.open_session_dialog(true);
                    }
                    _ => {
                        self.creo.hm.net_open = true;
                        self.creo.hm.tree_open = true;
                        if let Ok(h) = std::env::var("HOME") {
                            self.creo.hm.tree_expanded.insert(std::path::PathBuf::from(h));
                        }
                    }
                }
            }
            "findmodels" => {
                self.go_home();
                let d = std::env::temp_dir().join("freo_demo_find");
                for f in ["SD-Karte/HTL/bad-organizer-1.prt", "SD-Karte/HTL/raspberry-pi-holder.prt.3", "Downloads/tray0001.asm", "Downloads/halter.stp", "solidwork-work/flansch.swprt"]
                {
                    let p = d.join(f);
                    let _ = std::fs::create_dir_all(p.parent().unwrap());
                    let _ = std::fs::write(&p, "#UGC:2 PART\n");
                }
                self.open_in(None);
                if let Some(o) = &mut self.creo.open {
                    let files =
                        ["SD-Karte/HTL/bad-organizer-1.prt", "SD-Karte/HTL/raspberry-pi-holder.prt.3", "Downloads/tray0001.asm", "Downloads/halter.stp", "solidwork-work/flansch.swprt"]
                            .iter()
                            .map(|f| d.join(f))
                            .collect();
                    o.found = Some(("Creo-, STEP- und SolidWork-Dateien auf diesem Mac".into(), files));
                    o.selected = Some(d.join("SD-Karte/HTL/bad-organizer-1.prt"));
                    o.name = "bad-organizer-1.prt".into();
                }
            }
            "workdir" | "saveas" => {
                let d = std::env::temp_dir().join("freo_demo_work");
                for sub in ["Projekt A", "Projekt B", "Übungen", "Projekt A/Halterung"] {
                    let _ = std::fs::create_dir_all(d.join(sub));
                }
                let _ = std::fs::write(d.join("Projekt A/flansch.swprt"), "{}");
                self.work_dir = d.join("Projekt A");
                if scene == "workdir" {
                    self.go_home();
                    self.pick_work_dir();
                    if let Some(b) = &mut self.creo.browser {
                        b.selected = Some(d.join("Projekt A/Halterung"));
                    }
                } else {
                    self.data = bracket();
                    self.regenerate(false);
                    self.save(true);
                }
            }
            "fsmenu" | "newfolder" => {
                self.go_home();
                let d = std::env::temp_dir().join("freo_demo_work");
                for sub in ["Projekt A", "Projekt B", "Übungen"] {
                    let _ = std::fs::create_dir_all(d.join(sub));
                }
                self.work_dir = d.clone();
                self.browser_dir = d.clone();
                self.open_in(None);
                if scene == "newfolder" {
                    self.creo.fs_action = Some(super::creo::FsAction::NewFolder(d.join("Projekt A")));
                }
                if scene == "fsmenu" {
                    self.creo.fs.clip = Some((d.join("Übungen"), false));
                    self.creo.fs.trashed = Some((d.join("Alter Entwurf"), d.join(".trash")));
                }
            }
            "homefile" => {
                self.go_home();
                self.file_menu = true;
            }
            "export" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.regenerate(false);
                self.export_dialog(None);
            }
            "filemenu" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.regenerate(false);
                self.file_menu = true;
            }
            "opendlg" => {
                self.go_home();
                self.open_in(None);
            }
            "newpart" => {
                self.go_home();
                self.confirm_new();
            }
            "bracket" | "section" | "tree" | "reflect" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.regenerate(false);
                if scene == "reflect" {
                    self.style = super::render::Style::Reflect;
                }
                if scene == "section" {
                    self.section = Some(SectionView { plane: FRONT_ID, offset: 0.0, flip: false });
                    self.tab = Tab::View;
                }
                if scene == "tree" {
                    self.tree_click(13, false);
                }
            }
            "round" => {
                self.data = bracket();
                self.regenerate(false);
                self.start_feature(FeatureKind::new_round());
                let r = self.displayed().clone();
                for (i, c) in r.topo.chains.iter().enumerate() {
                    if c.is_straight() && (c.points[0].y - c.points.last().unwrap().y).abs() > 1.0 && c.points.iter().all(|q| q.x.abs() > 59.0) {
                        self.route_pick(Pick::Edge(i), PickTarget::Edges);
                    }
                }
                self.set_pick_target(None);
                self.update_editor(|f| {
                    if let FeatureKind::Round(d) = &mut f.kind {
                        d.sets[0].radius = Dim::v(10.0)
                    }
                });
                // FREO_DEMO_POPUP=g3: the curvature-continuous corner shape
                if std::env::var("FREO_DEMO_POPUP").as_deref() == Ok("g3") {
                    self.update_editor(|f| {
                        if let FeatureKind::Round(d) = &mut f.kind {
                            d.sets[0].shape = crate::kernel::corner::CornerShape::G3One;
                            d.sets[0].radius = Dim::v(14.0);
                        }
                    });
                }
            }
            "sketch" => {
                self.data = bracket();
                self.regenerate(false);
                self.selection = vec![Pick::Plane(FRONT_ID)];
                self.start_feature(FeatureKind::new_revolve());
                if let Some(s) = &mut self.sketch {
                    let sk = &mut s.sketch;
                    let pts = [(10.0, 0.0), (60.0, 0.0), (60.0, 12.0), (25.0, 12.0), (25.0, 45.0), (10.0, 45.0)];
                    let ids: Vec<i64> = pts.iter().map(|&(x, y)| sk.add_point(V2::new(x, y))).collect();
                    let mut lines = vec![];
                    for i in 0..ids.len() {
                        lines.push(sk.add_line(ids[i], ids[(i + 1) % ids.len()]));
                    }
                    for (i, l) in lines.iter().enumerate() {
                        sk.add_constraint(SkConstraint::new(if i % 2 == 0 { SkCType::Horizontal } else { SkCType::Vertical }, vec![], vec![*l]));
                    }
                    let (a, b) = (sk.add_point(V2::new(0.0, -10.0)), sk.add_point(V2::new(0.0, 60.0)));
                    sk.add_entity(SkKind::Line, vec![a, b], 0.0, true, true);
                    for (l, lab) in [(lines[0], V2::new(0.0, -10.0)), (lines[1], V2::new(10.0, 0.0)), (lines[4], V2::new(-10.0, 0.0))] {
                        let e = sk.entity(l).unwrap().clone();
                        let mut d = SkConstraint::new(SkCType::Distance, e.pts.clone(), vec![l]);
                        d.value = sk.measure(&d);
                        d.label = lab;
                        sk.add_constraint(d);
                    }
                    s.tool = Tool::Dimension;
                    s.selection = vec![SkSel::Ent(lines[2])];
                    // FREO_DEMO_POPUP=g3: two corners of the section rounded curvature-continuously
                    if std::env::var("FREO_DEMO_POPUP").as_deref() == Ok("g3") {
                        s.selection.clear();
                        for (q, shape) in [(V2::new(60.0, 12.0), crate::kernel::corner::CornerShape::G3One), (V2::new(25.0, 45.0), crate::kernel::corner::CornerShape::G3Three)] {
                            s.set_tool(Tool::FilletSmooth(shape));
                            s.click_at(q);
                        }
                        s.set_tool(Tool::Select);
                    }
                    // FREO_DEMO_POPUP=palette:<tab> opens the Skizzierer-Palette on that tab
                    if let Some(t) = std::env::var("FREO_DEMO_POPUP").ok().and_then(|v| v.strip_prefix("palette:").and_then(|t| t.parse::<usize>().ok())) {
                        s.palette_open = true;
                        s.pick_palette(t.min(crate::sketch::palette::tabs().len() - 1), 1);
                    }
                }
            }
            "flange" => {
                self.data = ModelData::new_part("FLANGE");
                let mut s = Sketch::default();
                let pts = [(10.0, 0.0), (60.0, 0.0), (60.0, 12.0), (25.0, 12.0), (25.0, 45.0), (10.0, 45.0)];
                let ids: Vec<i64> = pts.iter().map(|&(x, y)| s.add_point(V2::new(x, y))).collect();
                for i in 0..ids.len() {
                    s.add_line(ids[i], ids[(i + 1) % ids.len()]);
                }
                let (a, b) = (s.add_point(V2::new(0.0, -10.0)), s.add_point(V2::new(0.0, 60.0)));
                s.add_entity(SkKind::Line, vec![a, b], 0.0, false, true);
                let FeatureKind::Revolve(mut rv) = FeatureKind::new_revolve() else { unreachable!() };
                rv.plane = Some(PlaneRef::Datum(FRONT_ID));
                rv.sketch = s;
                self.data.features.push(feat(10, "Drehen 1", FeatureKind::Revolve(rv)));
                let FeatureKind::Hole(mut h) = FeatureKind::new_hole() else { unreachable!() };
                h.plane = Some(PlaneRef::Face(FaceRef { point: V3::new(45.0, 12.0, 0.0), normal: V3::Y, owner: None, key: None }));
                h.x = Dim::v(45.0);
                h.diameter = Dim::v(8.0);
                h.through_all = true;
                self.data.features.push(feat(11, "Bohrung 1", FeatureKind::Hole(h)));
                let FeatureKind::Pattern(mut p) = FeatureKind::new_pattern() else { unreachable!() };
                p.features = vec![11];
                p.kind = PatternKind::Axis;
                p.axis = AxisRef::Axis(10_001);
                p.axis_count = Dim::v(8.0);
                p.axis_angle = Dim::v(45.0);
                self.data.features.push(feat(12, "Muster 1", FeatureKind::Pattern(p)));
                let FeatureKind::Chamfer(mut ch) = FeatureKind::new_chamfer() else { unreachable!() };
                let r = regen::run(&self.data);
                for (i, c) in r.topo.chains.iter().enumerate() {
                    if c.closed && c.points.iter().all(|q| (q.y - 45.0).abs() < 1e-6) && c.points[0].x.hypot(c.points[0].z) > 20.0 {
                        ch.edges.push(r.topo.edge_ref(i));
                    }
                }
                ch.d1 = Dim::v(3.0);
                self.data.features.push(feat(13, "Fase 1", FeatureKind::Chamfer(ch)));
                self.data.next_id = 20;
                self.regenerate(false);
                self.windows.mass = true;
            }
            // Drehen: Mittellinie and an open contour on one side; "revolve_opts" has the sketch done
            "revolve_sketch" | "revolve_opts" => {
                self.new_part_named("WELLE");
                self.selection = vec![Pick::Plane(FRONT_ID)];
                self.start_feature(FeatureKind::new_revolve());
                if let Some(s) = &mut self.sketch {
                    for p in [(0.0, -30.0), (0.0, 30.0), (12.0, -20.0), (24.0, 0.0), (15.0, 20.0)] {
                        s.click_at(V2::new(p.0, p.1));
                    }
                    s.end_chain();
                }
                if scene == "revolve_opts" {
                    if let Some(s) = self.sketch.take() {
                        self.finish_sketch(s.sketch, s.slot);
                    }
                }
            }
            "extrude" => {
                self.data = bracket();
                self.regenerate(false);
                let top = (0..self.result.topo.faces.len()).find(|&f| {
                    let fc = &self.result.topo.faces[f];
                    fc.planar && fc.normal.y > 0.99 && (fc.center.y - 20.0).abs() < 1e-6
                });
                if let Some(f) = top {
                    self.selection = vec![Pick::Face(f)];
                }
                self.start_feature(FeatureKind::new_extrude());
                if let Some(s) = self.sketch.take() {
                    let mut sk = s.sketch.clone();
                    let c = sk.add_point(V2::new(45.0, -25.0));
                    sk.add_circle(c, 8.0);
                    self.finish_sketch(sk, s.slot);
                }
                self.update_editor(|f| {
                    if let FeatureKind::Extrude(d) = &mut f.kind {
                        d.depth = Dim::v(12.0);
                    }
                });
                self.dash_panel = Some("Optionen");
                self.dash_panel_anchor = egui::pos2(8.0, 166.0);
            }
            // Profil on an empty part: dashboard waiting for a sketch plane, its Placement panel,
            // the Sketch dialog (Definieren...), and the sketcher on OBEN
            "profil" | "profilpanel" | "profildlg" | "profildlgplane" | "profilsketch" | "sketchtools" => {
                self.new_part_named("PRT0001");
                self.start_feature(FeatureKind::new_extrude());
                match scene {
                    "profilpanel" => {
                        self.dash_panel = Some("Platzierung");
                        self.dash_panel_anchor = egui::pos2(355.0, 166.0);
                    }
                    "profildlg" => self.open_sketch_dialog(),
                    "profildlgplane" => {
                        self.open_sketch_dialog();
                        self.route_pick(Pick::Plane(TOP_ID), PickTarget::SketchPlane);
                    }
                    "profilsketch" => self.route_pick(Pick::Plane(TOP_ID), PickTarget::SketchPlane),
                    "sketchtools" => {
                        self.route_pick(Pick::Plane(TOP_ID), PickTarget::SketchPlane);
                        if let Some(s) = &mut self.sketch {
                            s.set_tool(Tool::Rect);
                            s.click_at(V2::new(-60.0, -40.0));
                            s.click_at(V2::new(60.0, 40.0));
                            s.set_tool(Tool::FilletEllipTrim);
                            s.click_at(V2::new(60.0, 40.0));
                            s.set_tool(Tool::Conic);
                            for p in [V2::new(-50.0, -30.0), V2::new(-10.0, -30.0), V2::new(-30.0, -15.0)] {
                                s.click_at(p);
                            }
                            s.set_tool(Tool::Csys);
                            s.click_at(V2::new(35.0, -25.0));
                            let (ia, ib) = (s.sketch.add_point(V2::new(-45.0, 5.0)), s.sketch.add_point(V2::new(-45.0, 20.0)));
                            let id = s.sketch.add_entity(SkKind::Text, vec![ia, ib], 0.0, false, false);
                            if let Some(e) = s.sketch.entities.iter_mut().find(|e| e.id == id) {
                                e.text = Some(crate::sketch::sketch::SkText { text: "HTL".into(), font: 0, aspect: 1.0, slant: 0.0, family: String::new() });
                            }
                            s.set_tool(Tool::Select);
                            s.refs_open = true;
                        }
                    }
                    _ => {}
                }
            }
            "file" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.regenerate(false);
                self.recent = vec!["/Users/demo/Documents/bracket.swprt".into(), "/Users/demo/Documents/flange.swprt".into(), "/Users/demo/Documents/housing_v2.swprt".into()];
                self.file_menu = true;
            }
            "editdims" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.regenerate(false);
                self.start_edit_dims(10);
            }
            "dialog" => {
                self.data = bracket();
                self.regenerate(false);
                self.selection = vec![Pick::Plane(TOP_ID)];
                self.start_feature(FeatureKind::new_plane());
                self.update_editor(|f| {
                    if let FeatureKind::DatumPlane(d) = &mut f.kind {
                        d.offset = Dim::v(60.0);
                    }
                });
            }
            "browser" => {
                self.data = bracket();
                self.regenerate(false);
                self.nav_tab = NavTab::Browser;
                if let Ok(d) = std::env::current_dir() {
                    self.browser_dir = d.join("docs");
                }
            }
            "mini" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.regenerate(false);
                let top = (0..self.result.topo.faces.len()).find(|&f| {
                    let fc = &self.result.topo.faces[f];
                    fc.planar && fc.normal.y > 0.99 && (fc.center.y - 20.0).abs() < 1e-6
                });
                if let Some(f) = top {
                    self.handle_pick(Some(Pick::Face(f)), false);
                    self.mini = Some(MiniBar { pos: egui::pos2(900.0, 520.0), pick: Pick::Face(f) });
                }
            }
            // FREO_DEMO=mini_edge: mini toolbar for a top edge of the bracket (FREO_DEMO_POPUP=mini_related / mini_more / suppress)
            "mini_edge" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.regenerate(false);
                let t = &self.result.topo;
                let e = (0..t.chains.len())
                    .filter(|&i| {
                        let c = &t.chains[i];
                        c.is_straight() && c.points.iter().all(|q| (q.y - 20.0).abs() < 1e-6)
                    })
                    .max_by(|a, b| t.chains[*a].points[0].z.partial_cmp(&t.chains[*b].points[0].z).unwrap());
                if let Some(e) = e {
                    self.handle_pick(Some(Pick::Edge(e)), false);
                    self.mini = Some(MiniBar { pos: egui::pos2(760.0, 560.0), pick: Pick::Edge(e) });
                    match std::env::var("FREO_DEMO_POPUP").as_deref() {
                        Ok("mini_related") => self.creo.mini_ui = super::minibar::MiniUi { related: true, pick: Some(Pick::Edge(e)), ..Default::default() },
                        Ok("mini_more") => self.creo.mini_ui = super::minibar::MiniUi { more: true, pick: Some(Pick::Edge(e)), ..Default::default() },
                        Ok("suppress") => {
                            if let Some(o) = self.owner(Pick::Edge(e)) {
                                self.ask_suppress(&[o]);
                            }
                        }
                        _ => {}
                    }
                }
            }
            // FREO_DEMO=loop_offer: one rim edge of a pocket picked, then Fase: the question about the whole opening
            "loop_offer" => {
                let mut m = ModelData::new_part("WANNE");
                let mut k = FeatureKind::new_extrude();
                if let FeatureKind::Extrude(d) = &mut k {
                    d.plane = Some(PlaneRef::Datum(TOP_ID));
                    d.sketch = crate::sketch::sketch::Sketch::rect(120.0, 60.0, 0.0, 0.0);
                    d.depth = Dim::v(20.0);
                }
                m.features.push(feat(10, "Profil 1", k));
                let mut k = FeatureKind::new_extrude();
                if let FeatureKind::Extrude(d) = &mut k {
                    d.plane = Some(PlaneRef::Datum(TOP_ID));
                    d.sketch = crate::sketch::sketch::Sketch::rect(80.0, 36.0, 0.0, 0.0);
                    d.depth = Dim::v(20.0);
                    d.remove = true;
                }
                m.features.push(feat(11, "Profil 2", k));
                m.next_id = 12;
                self.data = m;
                self.regenerate(false);
                let t = self.result.topo.clone();
                if let Some(e) = (0..t.chains.len()).find(|&i| t.chains[i].points.iter().all(|p| (p.y - 20.0).abs() < 1e-6) && (t.chains[i].length() - 80.0).abs() < 1e-6) {
                    self.handle_pick(Some(Pick::Edge(e)), false);
                }
                self.start_feature(FeatureKind::new_chamfer());
            }
            "roundsets" => {
                self.data = bracket();
                self.regenerate(false);
                self.start_feature(FeatureKind::new_round());
                let r = self.displayed().clone();
                let vertical: Vec<(usize, f64)> = r
                    .topo
                    .chains
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.is_straight() && (c.points[0].y - c.points.last().unwrap().y).abs() > 1.0 && c.points.iter().all(|q| q.x.abs() > 59.0))
                    .map(|(i, c)| (i, c.points[0].x))
                    .collect();
                for (i, x) in &vertical {
                    if *x > 0.0 {
                        self.route_pick(Pick::Edge(*i), PickTarget::Edges);
                    }
                }
                self.update_editor(|f| {
                    if let FeatureKind::Round(d) = &mut f.kind {
                        d.sets[0].radius = Dim::v(12.0);
                        d.sets.push(RoundSet::new(5.0));
                    }
                });
                self.round_set = 1;
                for (i, x) in &vertical {
                    if *x < 0.0 {
                        self.route_pick(Pick::Edge(*i), PickTarget::Edges);
                    }
                }
                self.update_editor(|f| {
                    if let FeatureKind::Round(d) = &mut f.kind {
                        d.sets[1].variable = true;
                        d.sets[1].radius_end = Dim::v(14.0);
                    }
                });
                self.set_pick_target(None);
                self.loop_offer = None;
                self.dash_panel = Some("Sätze");
                self.dash_panel_anchor = egui::pos2(8.0, 166.0);
            }
            // Creo-style dashboards: FREO_DEMO=creo_chamfer | creo_round | creo_hole
            // (FREO_DEMO_POPUP names the panel to open, e.g. "Übergänge")
            "creo_chamfer" | "creo_round" | "creo_hole" => {
                self.data = bracket();
                self.regenerate(false);
                let t = self.result.topo.clone();
                let panel: &'static str = match std::env::var("FREO_DEMO_POPUP").as_deref() {
                    Ok("Übergänge") => "Übergänge",
                    Ok("Stücke") => "Stücke",
                    Ok("Optionen") => "Optionen",
                    Ok("Form") => "Form",
                    Ok("Notiz") => "Notiz",
                    _ => if scene == "creo_hole" { "Platzierung" } else { "Sätze" },
                };
                if scene == "creo_hole" {
                    self.start_feature(FeatureKind::new_hole());
                    self.update_editor(|f| {
                        if let FeatureKind::Hole(d) = &mut f.kind {
                            d.diameter = Dim::v(12.0);
                            d.depth = Dim::v(30.13);
                            d.drill_tip = false;
                        }
                    });
                } else {
                    let top = (0..t.chains.len()).filter(|&i| t.chains[i].is_straight() && t.chains[i].convex && t.chains[i].points.iter().all(|p| (p.y - 20.0).abs() < 1e-6)).max_by(|&a, &b| t.chains[a].points[0].z.partial_cmp(&t.chains[b].points[0].z).unwrap());
                    self.start_feature(if scene == "creo_round" { FeatureKind::new_round() } else { FeatureKind::new_chamfer() });
                    if let Some(e) = top {
                        self.route_pick(Pick::Edge(e), PickTarget::Edges);
                    }
                    self.update_editor(|f| match &mut f.kind {
                        FeatureKind::Round(d) => d.sets[0].radius = Dim::v(1.45),
                        FeatureKind::Chamfer(d) => d.d1 = Dim::v(1.45),
                        _ => {}
                    });
                    self.set_pick_target(None);
                    self.loop_offer = None;
                }
                self.dash_panel = Some(panel);
                self.dash_panel_anchor = egui::pos2(8.0, 166.0);
            }
            "stdhole" => {
                self.data = bracket();
                self.regenerate(false);
                let top = (0..self.result.topo.faces.len()).find(|&f| {
                    let fc = &self.result.topo.faces[f];
                    fc.planar && fc.normal.y > 0.99 && (fc.center.y - 20.0).abs() < 1e-6
                });
                if let Some(f) = top {
                    self.selection = vec![Pick::Face(f)];
                }
                self.start_feature(FeatureKind::new_hole());
                self.update_editor(|f| {
                    if let FeatureKind::Hole(d) = &mut f.kind {
                        d.ty = HoleType::Standard;
                        d.size = "M10".into();
                        d.tapped = true;
                        d.through_all = true;
                        d.x = Dim::v(0.0);
                        d.y = Dim::v(30.0);
                    }
                });
                self.dash_panel = Some("Form");
                self.dash_panel_anchor = egui::pos2(8.0, 166.0);
            }
            "fillpattern" => {
                let mut m = ModelData::new_part("PERFORATED");
                m.features.push(feat(10, "Profil 1", extrude_on(TOP_ID, Sketch::rect(160.0, 110.0, 0.0, 0.0), 6.0, false, false, false)));
                m.features.push(feat(11, "Profil 2", extrude_on(TOP_ID, Sketch::circle(4.0, 0.0, 0.0), 40.0, true, true, false)));
                m.next_id = 20;
                self.data = m;
                self.regenerate(false);
                self.tree_selection = vec![11];
                self.start_feature(FeatureKind::new_pattern());
                self.update_editor(|f| {
                    if let FeatureKind::Pattern(d) = &mut f.kind {
                        d.kind = PatternKind::Fill;
                        d.sketch_plane = Some(PlaneRef::Datum(TOP_ID));
                        d.fill_grid = FillGrid::Triangle;
                        d.fill_spacing = Dim::v(14.0);
                        d.fill_margin = Dim::v(6.0);
                        let mut sk = Sketch::default();
                        let pts = [(-70.0, -45.0), (70.0, -45.0), (70.0, 10.0), (20.0, 45.0), (-70.0, 45.0)];
                        let ids: Vec<i64> = pts.iter().map(|&(x, y)| sk.add_point(V2::new(x, y))).collect();
                        for i in 0..ids.len() {
                            sk.add_line(ids[i], ids[(i + 1) % ids.len()]);
                        }
                        d.sketch = sk;
                    }
                });
                self.set_pick_target(None);
            }
            "tonext" => {
                self.data = bracket();
                self.regenerate(false);
                let FeatureKind::DatumPlane(mut dp) = FeatureKind::new_plane() else { unreachable!() };
                dp.reference = Some(PlaneRef::Datum(TOP_ID));
                dp.offset = Dim::v(70.0);
                self.data.features.push(feat(16, "DTM1", FeatureKind::DatumPlane(dp)));
                self.data.next_id = 20;
                self.regenerate(false);
                self.selection = vec![Pick::Plane(16)];
                self.start_feature(FeatureKind::new_extrude());
                if let Some(s) = self.sketch.take() {
                    let mut sk = s.sketch.clone();
                    for x in [-45.0, 45.0] {
                        let c = sk.add_point(V2::new(x, -25.0));
                        sk.add_circle(c, 6.0);
                    }
                    self.finish_sketch(sk, s.slot);
                }
                self.update_editor(|f| {
                    if let FeatureKind::Extrude(d) = &mut f.kind {
                        d.depth_type = DepthType::ToNext;
                        d.flip = true;
                    }
                });
            }
            "drawing" | "drawsection" | "drawpdf" | "drawdialog" | "drawannotate" | "drawgdt" | "drawgdtdim" | "drawgdtframe" => {
                self.data = bracket();
                self.add_vertical_rounds(15);
                self.data.next_id = 20;
                self.regenerate(false);
                let nd = super::drawui::NewDrawing {
                    name: "BRACKET".into(),
                    size: crate::model::drawing::SheetSize::A3,
                    orient: crate::model::drawing::Orientation::Landscape,
                    template: true,
                    projection: crate::model::drawing::Projection::Third,
                    format: None,
                };
                self.new_drawing(&nd);
                if let Some(d) = &mut self.drw {
                    d.data.drawn_by = "D. WINKLER".into();
                    d.data.material = "STAHL".into();
                }
                let views: Vec<u32> = self.drw.as_ref().map(|d| d.data.sheets[0].views.iter().map(|v| v.id).collect()).unwrap_or_default();
                if scene == "drawsection" {
                    // section the right view through RIGHT and add a detail of a corner of the front view
                    if let Some(d) = &mut self.drw {
                        let letter = d.data.next_letter();
                        if let Some(v) = d.data.sheets[0].views.iter_mut().find(|v| v.side == Some(crate::model::drawing::ProjSide::Right)) {
                            v.section = Some(RIGHT_ID);
                            v.letter = letter;
                        }
                    }
                }
                self.show_model_dims(&views);
                if scene == "drawsection" {
                    if let Some(d) = &mut self.drw {
                        let front = d.data.sheets[0].views[0].clone();
                        let id = d.data.take_id();
                        let letter = d.data.next_letter();
                        let mut v = crate::model::drawing::DrawView::new(id, crate::model::drawing::ViewKind::Detail, front.rot, V2::new(345.0, 205.0));
                        v.parent = Some(front.id);
                        v.detail = Some(crate::model::drawing::Detail { center: V2::new(-45.0, 14.0), radius: 13.0 });
                        v.scale = Some(d.data.sheets[0].scale * 2.0);
                        v.letter = letter;
                        d.data.sheets[0].views.push(v);
                    }
                }
                if let Some(d) = &mut self.drw {
                    let id = d.data.take_id();
                    d.data.sheets[0].notes.push(crate::model::drawing::Note {
                        id,
                        pos: V2::new(24.0, 60.0),
                        text: "HINWEISE:\n1. ALLE SCHARFEN KANTEN BRECHEN 0.5 x 45°\n2. NICHT TOLERIERTE MASSE ±0.1".into(),
                        leader: None,
                    });
                    d.sel.clear();
                }
                if scene == "drawdialog" {
                    let right = self.drw.as_ref().and_then(|d| d.data.sheets[0].views.get(2).map(|v| v.id));
                    if let Some(id) = right {
                        if let Some(d) = &mut self.drw {
                            d.sel = vec![super::drawing::DSel::View(id)];
                        }
                        self.open_view_dialog_pub(id);
                        if let Some(vd) = self.drw.as_mut().and_then(|d| d.view_dialog.as_mut()) {
                            vd.cat = 2;
                        }
                    }
                }
                if scene.starts_with("drawgdt") {
                    self.demo_gdt();
                }
                if scene == "drawgdtdim" {
                    let i = self.drw.as_ref().and_then(|d| d.data.sheets[0].shown.iter().position(|s| s.key.starts_with("14:") && s.key.ends_with(":f:diameter")));
                    if let (Some(d), Some(i)) = (&mut self.drw, i) {
                        d.sel = vec![super::drawing::DSel::Shown(i)];
                    }
                }
                if scene == "drawgdtframe" {
                    let id = self.drw.as_ref().and_then(|d| d.data.sheets[0].gtols.iter().find(|g| matches!(g.target, crate::model::drawing::Attach::Dim(_))).map(|g| g.id));
                    if let (Some(d), Some(id)) = (&mut self.drw, id) {
                        d.sel = vec![super::drawing::DSel::Gtol(id)];
                    }
                }
                if scene == "drawannotate" {
                    // created dimensions in the top view: hole centre to hole centre, and a diameter
                    let top = self.drw.as_ref().map(|d| d.data.sheets[0].views[1].clone());
                    if let Some(top) = top {
                        if let Some(g) = self.view_geom(top.id) {
                            let (pa, pb) = (g.world(top.pos, V3::new(0.0, 50.0, 0.0)), g.world(top.pos, V3::new(45.0, 20.0, 25.0)));
                            if let (Some(a), Some(b)) = (self.snap_at(pa, 1.0), self.snap_at(pb, 1.0)) {
                                self.place_dimension(a, Some(b), V2::new((pa.x + pb.x) * 0.5, pb.y - 14.0));
                            }
                            let on = g.world(top.pos, V3::new(-45.0 + 7.5, 20.0, -25.0));
                            if let Some(c) = self.snap_at(on, 1.0) {
                                self.place_dimension(c, None, on + V2::new(-30.0, 18.0));
                            }
                        }
                    }
                    let id = self.drw.as_ref().and_then(|d| d.data.sheets[0].dims.last().map(|x| x.id));
                    if let (Some(d), Some(id)) = (&mut self.drw, id) {
                        d.sel = vec![super::drawing::DSel::Dim(id)];
                    }
                    self.tab = Tab::Annotate;
                }
            }
            "asmdrawing" => {
                let data = sample_assembly();
                self.data = data.skeleton.clone();
                self.asm = Some(super::assembly::AsmSession::new(data));
                self.asm_regenerate(false);
                let nd = super::drawui::NewDrawing {
                    name: "ASM0001".into(),
                    size: crate::model::drawing::SheetSize::A3,
                    orient: crate::model::drawing::Orientation::Landscape,
                    template: true,
                    projection: crate::model::drawing::Projection::Third,
                    format: None,
                };
                self.new_drawing(&nd);
                let iso = self.drw.as_ref().and_then(|d| d.data.sheets[0].views.iter().find(|v| v.orient == Some(crate::model::drawing::Orient::Default)).map(|v| v.id));
                if let (Some(d), Some(iso)) = (&mut self.drw, iso) {
                    if let Some(v) = d.data.sheets[0].view_mut(iso) {
                        v.exploded = true;
                    }
                }
                self.insert_bom();
                if let Some(iso) = iso {
                    self.create_balloons(iso);
                }
                if let Some(d) = &mut self.drw {
                    d.data.drawn_by = "D. WINKLER".into();
                    d.sel.clear();
                }
            }
            "idea" => {
                self.new_idea("IDEE0001");
            }
            "format" => self.new_format("FIRMA", false),
            "notebook" => {
                use crate::model::features::Parameter;
                let mut data = super::idea::IdeaFile::new_notebook("NOTIZ0001");
                data.texts.push(super::idea::notebook::NoteText { min: [80.0, 80.0], width: 560.0, size: 42.0, color: [35, 100, 180], text: "Halter für die Lampe\nWand 3 mm, zwei Bohrungen".into() });
                data.book.as_mut().unwrap().parameters = vec![Parameter::new("WAND", "3"), Parameter::new("HOEHE", "WAND*12")];
                data.add_page();
                data.turn_to(0);
                self.start_page(data);
            }
            "stress_auto" | "stress_print" => {
                self.data = bracket();
                self.regenerate(false);
                self.apps.stress.print = (scene == "stress_print") as usize;
                self.auto_start();
                while self.stress_busy() {
                    self.stress_tick();
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
            "apps_tab" => {
                self.data = bracket();
                self.regenerate(false);
                self.tab = Tab::Apps;
            }
            "stress" | "stress_slim" => {
                self.data = bracket();
                self.regenerate(false);
                self.stress_open();
                self.stress_suggest();
                self.stress_start();
                let wait = |a: &mut App| while a.stress_busy() {
                    a.stress_tick();
                    std::thread::sleep(std::time::Duration::from_millis(20));
                };
                wait(self);
                if scene == "stress_slim" {
                    self.slim_start();
                    wait(self);
                }
            }
            "newdialog" => {
                self.data = bracket();
                self.regenerate(false);
                self.new_dialog = Some(super::assembly::NewDialog::new(super::assembly::NewKind::Slicer));
            }
            _ if scene.starts_with("libpart:") => {
                let i: usize = scene[8..].parse().unwrap_or(0);
                let item = crate::model::library::catalog().get(i).copied().unwrap_or(crate::model::library::Item::Screw);
                match item.build() {
                    Ok(lp) => {
                        self.data = lp.data;
                        self.regenerate(false);
                        self.camera.rot = if std::env::var_os("FREO_TOPVIEW").is_some() { super::camera::StdView::Top.rotation() } else { super::camera::StdView::Standard.rotation() };
                        self.fit_pending = true;
                    }
                    Err(e) => self.say(e, MsgKind::Error),
                }
            }
            "product" | "product:library" | "product:circuit" | "product:inside" | "product:wire" | "product:strength" => {
                let data = crate::model::library::demo_product();
                self.data = data.skeleton.clone();
                self.asm = Some(super::assembly::AsmSession::new(data));
                self.asm_regenerate(false);
                self.asm.as_mut().unwrap().assembler.active = true;
                self.tab = Tab::Tools;
                self.camera.rot = super::camera::StdView::Standard.rotation();
                self.fit_pending = true;
                match scene {
                    "product:library" => {
                        self.open_library();
                        if let Some(l) = self.asm.as_mut().and_then(|a| a.assembler.library.as_mut()) {
                            l.cat = std::env::var("FREO_LIB_CAT").ok().and_then(|c| crate::model::library::Category::ALL.into_iter().find(|x| x.label() == c)).unwrap_or(l.cat);
                        }
                    }
                    "product:circuit" | "product:wire" | "product:inside" => {
                        self.open_circuit();
                        let button = self.asm.as_ref().unwrap().data.components[5].id;
                        let c = self.asm.as_mut().unwrap().assembler.circuit.as_mut().unwrap();
                        c.stim.pressed.insert((button, String::new()));
                        c.picking = scene == "product:wire";
                        c.hidden = scene != "product:circuit";
                        // look inside: the lid is hidden in this view
                        let a = self.asm.as_mut().unwrap();
                        let lid = a.data.components[3].id;
                        if let Some(c) = a.data.component_mut(lid) {
                            c.hidden = true;
                        }
                        self.asm_regenerate(false);
                        self.circuit_update();
                    }
                    "product:strength" => {
                        let base = self.asm.as_ref().unwrap().data.components[0].id;
                        match self.run_strength(base, 20.0, 20.0) {
                            Ok(()) => self.sim_solve_blocking(),
                            Err(e) => self.say(e, MsgKind::Error),
                        }
                    }
                    _ => {}
                }
            }
            "heavy" => {
                self.data = heavy_part();
                self.regenerate(false);
            }
            "heavyasm" | "heavydrag" => {
                let data = heavy_assembly();
                self.data = data.skeleton.clone();
                self.asm = Some(super::assembly::AsmSession::new(data));
                self.asm_regenerate(false);
                if scene == "heavydrag" {
                    self.assemble_part("BOLT_M10");
                }
            }
            "assemble" => {
                let mut data = sample_assembly();
                data.components.retain(|c| c.id != 104);
                self.data = data.skeleton.clone();
                self.asm = Some(super::assembly::AsmSession::new(data));
                self.asm_regenerate(false);
                self.assemble_part("BOLT_M10");
                // pick the new bolt's shank: the Assembly collector then waits for the matching hole
                let id = self.place_editor().map(|e| e.comp.id).unwrap_or(0);
                let r = self.displayed().clone();
                let t = &r.topo;
                if let Some(f) = (0..t.faces.len()).find(|&f| !t.faces[f].planar && r.tag_owner.get(&t.face_tag(f)) == Some(&id) && t.faces[f].center.y < t.bbox.center().y + 1e9) {
                    self.handle_pick(Some(Pick::Face(f)), false);
                }
                if let Some(e) = self.asm.as_mut().and_then(|a| a.place.as_mut()) {
                    e.side = Some(super::assembly::Side::Asm);
                }
            }
            "assembly" | "placement" | "explode" | "bom" | "asmtree" | "openpart" => {
                let data = sample_assembly();
                self.data = data.skeleton.clone();
                self.asm = Some(super::assembly::AsmSession::new(data));
                self.asm_regenerate(false);
                self.show_planes = scene == "placement";
                match scene {
                    "placement" => {
                        self.edit_placement(102);
                        if let Some(e) = self.asm.as_mut().and_then(|a| a.place.as_mut()) {
                            e.active = 1;
                        }
                        self.dash_panel = Some("Platzierung");
                        self.dash_panel_anchor = egui::pos2(8.0, 158.0);
                    }
                    "explode" => {
                        if let Some(a) = &mut self.asm {
                            a.exploded = true;
                            a.explode = 0.9;
                        }
                        self.asm_regenerate(false);
                        self.tab = Tab::View;
                    }
                    "bom" => {
                        if let Some(a) = &mut self.asm {
                            a.show_bom = true;
                        }
                        self.windows.mass = true;
                    }
                    "asmtree" => {
                        self.expanded.insert(102);
                        self.tree_click(102, false);
                    }
                    "openpart" => self.asm_open_part(101),
                    _ => {}
                }
            }
            _ => {}
        }
        self.fit_pending = true;
        self.dirty = false;
    }

    pub fn demo_tick(&mut self, ctx: &egui::Context) {
        let n = FRAME.fetch_add(1, Ordering::Relaxed);
        if let Ok(mode) = std::env::var("FREO_PROFILE") {
            self.profile_tick(ctx, n, &mode);
        }
        // the right-click menu of the Datei öffnen list, drawn where a click on "Projekt A" would open it
        if std::env::var("FREO_DEMO").as_deref() == Ok("fsmenu") && n > 2 {
            let d = self.work_dir.clone();
            let mut act = None;
            egui::Area::new(egui::Id::new("demo_fsmenu")).fixed_pos(egui::pos2(560.0, 300.0)).order(egui::Order::Foreground).show(ctx, |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_min_width(200.0);
                    super::creo::fs_menu(ui, &d, Some(&d.join("Projekt A")), &self.creo.fs, &mut act);
                });
            });
        }
        self.collab_demo_tick();
        if n == 1 {
            if let Ok(scene) = std::env::var("FREO_DEMO") {
                self.demo_setup(&scene);
            }
        }
        if n == 4 && std::env::var_os("FREO_DEMO_ANNOTS").is_some() {
            self.demo_annotations(ctx);
        }
        if n == 4 {
            use super::modelcmds::FileTask;
            match std::env::var("FREO_DEMO_POPUP").as_deref() {
                Ok("regen_mgr") => self.creo.regen_manager = true,
                Ok("udf") => {
                    self.tree_selection = self.data.features.iter().filter(|f| f.name.starts_with("Bohrung")).map(|f| f.id).collect();
                    self.open_file_task(FileTask::Udf);
                }
                Ok("shrinkwrap") => self.open_file_task(FileTask::Shrinkwrap),
                Ok("auto_round") => self.auto_round(),
                // Flexible Modellierung: the topmost face's island moved 10 mm, dashboard open
                Ok("flexmove") => {
                    let t = self.result.topo.clone();
                    if let Some(f) = (0..t.faces.len()).filter(|&f| t.faces[f].planar && t.faces[f].normal.y > 0.99).max_by(|&a, &b| t.faces[a].offset.partial_cmp(&t.faces[b].offset).unwrap()) {
                        self.selection = vec![Pick::Face(f)];
                        self.flex_shape(false, false);
                        self.flex_start(crate::model::features::FlexOp::Move);
                        self.update_editor(|x| {
                            if let FeatureKind::Flex(d) = &mut x.kind {
                                d.dir = crate::model::features::FlexDir::X;
                                d.distance = crate::model::features::Dim::v(10.0);
                            }
                        });
                    }
                }
                Ok("surfaces") => self.demo_surfaces(),
                Ok("phase2b") => self.demo_phase2b(),
                Ok("paste") => {
                    self.tree_selection = self.data.features.iter().filter(|f| f.name == "Bohrung 2").map(|f| f.id).collect();
                    self.copy_features();
                    self.paste_features();
                }
                _ => {}
            }
        }
        let Ok(shot) = std::env::var("FREO_SHOT") else { return };
        // FREO_SHOT_FRAME: take the picture later (background work such as library previews)
        let at = std::env::var("FREO_SHOT_FRAME").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
        if n == at {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        if n < at.max(200) {
            ctx.request_repaint();
        }
        let img = ctx.input(|i| i.raw.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
        if let Some(img) = img {
            let [w, h] = img.size;
            let rgb = img.pixels.iter().map(|c| [c.r(), c.g(), c.b()]).collect();
            let png = crate::softrender::encode_png(&crate::softrender::Image { w, h, rgb });
            let _ = std::fs::write(&shot, png);
            if std::env::var("FREO_EXIT").is_ok() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

thread_local! {
    static PROFILE: std::cell::RefCell<(Option<std::time::Instant>, Vec<f64>)> = const { std::cell::RefCell::new((None, Vec::new())) };
}

impl App {
    /// FREO_PROFILE=orbit|zoom|hover|drag|switch: animates that interaction for 360 frames in the real
    /// window and prints the frame intervals (what the screen shows, GPU included) to stderr.
    fn profile_tick(&mut self, ctx: &egui::Context, n: u32, mode: &str) {
        const START: u32 = 40;
        const FRAMES: usize = 360;
        if n < START {
            ctx.request_repaint();
            return;
        }
        let k = (n - START) as f32;
        let swing = if (n / 60).is_multiple_of(2) { 1.0 } else { -1.0 };
        let size = self.viewport_size;
        match mode {
            "orbit" => self.camera.orbit(6.0, 1.5),
            "zoom" => self.camera.zoom_at(if swing > 0.0 { 0.985 } else { 1.0 / 0.985 }, (size.0 * 0.5, size.1 * 0.5), size),
            "hover" => {
                let p = (size.0 * 0.5 + (k * 0.21).cos() * size.0 * 0.3, size.1 * 0.5 + (k * 0.13).sin() * size.1 * 0.3);
                self.hover = self.pick_at(p);
            }
            "drag" => self.place_drag(5.0 * swing, 2.0 * swing, false),
            "switch" => return self.profile_switch(ctx, (n - START) as usize),
            _ => {}
        }
        let now = std::time::Instant::now();
        let done = PROFILE.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(last) = p.0 {
                p.1.push(now.duration_since(last).as_secs_f64() * 1000.0);
            }
            p.0 = Some(now);
            if p.1.len() < FRAMES {
                return None;
            }
            let mut t = std::mem::take(&mut p.1);
            t.sort_by(|a, b| a.total_cmp(b));
            Some(t)
        });
        ctx.request_repaint();
        if let Some(t) = done {
            let m = t.iter().sum::<f64>() / t.len() as f64;
            let slow = t.iter().filter(|&&x| x > 25.0).count();
            eprintln!(
                "FREO_PROFILE {mode} ({}): frame interval mean {m:.2} ms  p50 {:.2}  p95 {:.2}  p99 {:.2}  max {:.2}  frames > 25 ms: {slow}/{}",
                std::env::var("FREO_DEMO").unwrap_or_default(),
                t[t.len() / 2],
                t[t.len() * 95 / 100],
                t[t.len() * 99 / 100],
                t[t.len() - 1],
                t.len()
            );
            if std::env::var("FREO_EXIT").is_ok() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

impl App {
    /// FREO_PROFILE=switch: goes round the tools twice, as a user clicking from one to the next,
    /// and prints for each how long its first two frames and its later frames took.
    fn profile_switch(&mut self, ctx: &egui::Context, k: usize) {
        const HOLD: usize = 30;
        const STEPS: [(&str, Tab); 6] = [("Slicer", Tab::Print), ("CNC", Tab::Cnc), ("Leiterplatte", Tab::Pcb), ("Formenbau", Tab::Mould), ("2D", Tab::Draft2d), ("Modell", Tab::Model)];
        let now = std::time::Instant::now();
        PROFILE.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(last) = p.0.replace(now) {
                p.1.push(now.duration_since(last).as_secs_f64() * 1000.0);
            }
            if k > 0 && k.is_multiple_of(HOLD) && p.1.len() >= HOLD {
                let t = std::mem::take(&mut p.1);
                let mut rest = t[3..].to_vec();
                rest.sort_by(|a, b| a.total_cmp(b));
                eprintln!("FREO_PROFILE switch {:<13} first frames {:6.1} {:6.1} ms, then p50 {:5.1} max {:5.1} ms", STEPS[(k / HOLD - 1) % STEPS.len()].0, t[0], t[1], rest[rest.len() / 2], rest[rest.len() - 1]);
            }
        });
        if k.is_multiple_of(HOLD) {
            if k / HOLD >= 2 * STEPS.len() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            match STEPS[k / HOLD % STEPS.len()].1 {
                Tab::Print => self.print_open(),
                Tab::Cnc => self.cnc_open(),
                Tab::Pcb => self.pcb_open(),
                Tab::Mould => self.mould_open(),
                Tab::Draft2d => self.d2_open(),
                t => self.tab = t,
            }
        }
        ctx.request_repaint();
    }
}

/// Full-window sheet of every icon at 32 px and 16 px (visual check: FREO_DEMO=icons).
pub fn icon_sheet(ctx: &egui::Context) {
    use super::icons::{paint, Icon::*};
    let all = [
        New,
        Open,
        Save,
        SaveAs,
        Undo,
        Redo,
        Regenerate,
        Export,
        Close,
        Exit,
        Options,
        Help,
        Recent,
        Plane,
        Axis,
        Point,
        Csys,
        Sketch,
        Extrude,
        Revolve,
        Sweep,
        Blend,
        Hole,
        Round,
        Chamfer,
        Shell,
        Draft,
        Pattern,
        Mirror,
        PatternFill,
        PatternCurve,
        Parameters,
        Relations,
        Measure,
        MassProps,
        ModelInfo,
        Player,
        Refit,
        ZoomIn,
        ZoomOut,
        Repaint,
        SavedViews,
        DispShadedEdges,
        DispShaded,
        DispHidden,
        DispNoHidden,
        DispWire,
        DatumDisplay,
        SpinCenter,
        Section,
        Perspective,
        Appearance,
        Transparent,
        SkSelect,
        SkLine,
        SkRect,
        SkCenterRect,
        SkCircle,
        SkCircle3,
        SkArc3,
        SkArcCenter,
        SkFillet,
        SkChamfer,
        SkCenterline,
        SkPoint,
        SkPalette,
        SkSpline,
        SkEllipse,
        SkDeleteSeg,
        SkConstruction,
        SkDimension,
        SkModify,
        SkMirror,
        SkDivide,
        SkCorner,
        SkProject,
        ConV,
        ConH,
        ConPerp,
        ConTan,
        ConMid,
        ConCoinc,
        ConSym,
        ConEqual,
        ConPar,
        SketchView,
        Requirements,
        OpenEnds,
        ShadeLoops,
        Grid,
        Vertex,
        DimDisplay,
        ConDisplay,
        Ok,
        Cancel,
        Preview,
        Flip,
        RemoveMaterial,
        Thicken,
        DepthBlind,
        DepthSymmetric,
        DepthThrough,
        DepthNext,
        DepthSelected,
        Taper,
        HoleSimple,
        HoleCbore,
        HoleCsink,
        HoleStandard,
        Delete,
        Suppress,
        Resume,
        Hide,
        Show,
        EditDef,
        EditDims,
        Part,
        InsertHere,
        Failed,
        TreeTab,
        FolderTab,
        FolderItem,
        FileItem,
        Up,
        RegenOk,
        RegenFail,
        Assembly,
        Assemble,
        CreateComp,
        Explode,
        Bom,
        Interference,
        ReturnAsm,
        DragComp,
        AsmAuto,
        AsmDistance,
        AsmAngle,
        AsmParallel,
        AsmCoincident,
        AsmNormal,
        AsmDefault,
        AsmFix,
        Drawing,
        Sheet,
        NewSheet,
        GeneralView,
        ProjView,
        DetailView,
        SectionView,
        DwgDim,
        Note,
        Balloon,
        ShowAnnot,
        TitleBlock,
        Pdf,
        Dxf,
        Svg,
        Cleanup,
        Lock,
        ReturnDwg,
        GeomTol,
        DatumFeature,
        SurfFinish,
        DimTol,
        MachineCam,
        PrPrinter,
        PrSlice,
        PrLayFlat,
        PrArrange,
        PrCenter,
        PrRotate,
        PrScale,
        PrGcode,
        PrFilament,
        PrProcess,
        PrPlate,
        PrPreview,
        PrSupport,
        PrTravel,
        PrStats,
    ];
    egui::CentralPanel::default().show(ctx, |ui| {
        let p = ui.painter();
        let origin = ui.max_rect().min + egui::vec2(10.0, 10.0);
        for (i, ic) in all.iter().enumerate() {
            let (cx, cy) = ((i % 16) as f32, (i / 16) as f32);
            let base = origin + egui::vec2(cx * 86.0, cy * 74.0);
            paint(p, egui::Rect::from_min_size(base, egui::vec2(32.0, 32.0)), *ic, true);
            paint(p, egui::Rect::from_min_size(base + egui::vec2(40.0, 8.0), egui::vec2(16.0, 16.0)), *ic, true);
            paint(p, egui::Rect::from_min_size(base + egui::vec2(60.0, 8.0), egui::vec2(16.0, 16.0)), *ic, false);
            p.text(base + egui::vec2(0.0, 40.0), egui::Align2::LEFT_TOP, format!("{:?}", ic), egui::FontId::proportional(10.0), egui::Color32::DARK_GRAY);
        }
    });
}

impl App {
    /// GD&T on the bracket drawing: datums on the base and a side, tolerances and finishes.
    fn demo_gdt(&mut self) {
        use crate::model::drawing::*;
        let Some(d) = &self.drw else { return };
        let vs = d.data.sheets[0].views.clone();
        let (front, top) = (vs[0].clone(), vs[1].clone());
        let (Some(gf), Some(gt)) = (self.view_geom(front.id), self.view_geom(top.id)) else { return };
        let put = |app: &mut App, view: &DrawView, g: &super::drawing::ViewGeom, p: V3| app.anchor_at(g.world(view.pos, p), 1.5).map(|x| (x.0, x.1));
        // datum A: bottom face (front view bottom edge), datum B: left face (top view left edge)
        let a = put(self, &front, &gf, V3::new(-20.0, 0.0, 40.0));
        let b = put(self, &top, &gt, V3::new(-60.0, 20.0, 5.0));
        let f1 = put(self, &front, &gf, V3::new(-40.0, 20.0, 40.0));
        let f2 = put(self, &front, &gf, V3::new(-8.0, 50.0, 0.0));
        let flat = put(self, &front, &gf, V3::new(42.0, 20.0, 40.0));
        let si = 0;
        self.drw_commit(|d| {
            if let Some((v, r)) = a {
                let id = d.take_id();
                d.sheets[si].datums.push(DatumSym { id, view: v, letter: "A".into(), at: r, pos: V2::new(-30.0, -40.0) });
            }
            if let Some((v, r)) = b {
                let id = d.take_id();
                d.sheets[si].datums.push(DatumSym { id, view: v, letter: "B".into(), at: r, pos: V2::new(-74.0, 52.0) });
            }
            if let Some((v, r)) = f1 {
                let id = d.take_id();
                d.sheets[si].finishes.push(Finish { id, view: v, kind: FinishKind::Removal, value: "Ra 1.6".into(), method: String::new(), at: r, flip: false });
            }
            if let Some((v, r)) = f2 {
                let id = d.take_id();
                d.sheets[si].finishes.push(Finish { id, view: v, kind: FinishKind::Removal, value: "Ra 0.8".into(), method: "GESCHLIFFEN".into(), at: r, flip: false });
            }
            if let Some((v, r)) = flat {
                let id = d.take_id();
                d.sheets[si].gtols.push(Gtol {
                    id,
                    view: v,
                    ch: GChar::Flatness,
                    diameter: false,
                    value: 0.02,
                    mat: MatCond::Rfs,
                    datums: vec![],
                    target: Attach::Geom(r),
                    pos: V2::new(48.0, 24.0),
                });
            }
            // tolerances on shown dimensions
            for s in &mut d.sheets[si].shown {
                if s.key.ends_with(":f:diameter") && s.key.starts_with("14:") {
                    s.tol = Tolerance { mode: TolMode::Fit, fit: "H7".into(), ..Default::default() };
                }
                if s.key.ends_with("10:f:depth") {
                    s.tol = Tolerance { mode: TolMode::PlusMinus, upper: 0.05, lower: -0.02, ..Default::default() };
                }
                if s.key.ends_with("11:f:depth") {
                    s.tol = Tolerance { mode: TolMode::Symmetric, upper: 0.1, ..Default::default() };
                }
                if s.key.ends_with(":f:spacing1") || s.key.ends_with(":f:spacing2") {
                    s.tol = Tolerance { mode: TolMode::Basic, ..Default::default() };
                }
            }
            let targets: Vec<DimTarget> =
                d.sheets[si].shown.iter().filter(|s| s.key.ends_with(":f:diameter") && s.key.starts_with("12:")).map(|s| DimTarget::Shown(s.key.clone())).collect();
            for t in targets {
                let view = d.sheets[si].shown.iter().find(|s| DimTarget::Shown(s.key.clone()) == t).map(|s| s.view).unwrap_or(0);
                let id = d.take_id();
                d.sheets[si].gtols.push(Gtol {
                    id,
                    view,
                    ch: GChar::Position,
                    diameter: true,
                    value: 0.1,
                    mat: MatCond::Mmc,
                    datums: vec![("A".into(), MatCond::Rfs), ("B".into(), MatCond::Rfs)],
                    target: Attach::Dim(t),
                    pos: V2::ZERO,
                });
            }
        });
    }
}

/// `FREO_DEMO_RIGHTCLICK=x,y`: a right click there, for screenshots of the right-click menus.
pub fn right_click(raw: &mut egui::RawInput) {
    let Some(at) = std::env::var("FREO_DEMO_RIGHTCLICK").ok() else { return };
    let Some((x, y)) = at.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))) else { return };
    let pos = egui::pos2(x, y);
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
    raw.events.retain(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerGone));
    match FRAME.load(Ordering::Relaxed) {
        5 => raw.events.push(egui::Event::PointerMoved(pos)),
        6 => raw.events.push(button(true)),
        7 => raw.events.push(button(false)),
        _ => {}
    }
}
