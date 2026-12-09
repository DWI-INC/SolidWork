//! The Tipps card of Slicer, CNC and Leiterplatte: the step it names and the problems it warns
//! about follow the workspace's state.

use freo::app::tipps::TipKind;
use freo::app::tipps_rules::{self, CamState, PartInfo, PcbState, SliceState};
use freo::cam::machines::{all_machines, MachineKind};
use freo::cam::materials::MATERIALS;
use freo::cam::Setup;
use freo::pcb::Project;
use freo::slicer::config::Material;
use freo::slicer::{printers, Settings};

fn slice_state(part: Option<PartInfo>) -> SliceState<'static> {
    SliceState { part, running: false, error: None, sliced: None, fresh: false, preview: false }
}

const SMALL: PartInfo = PartInfo { size: [40.0, 40.0, 20.0], fits: true };

#[test]
fn slicer_without_a_part_says_so() {
    let t = tipps_rules::slicer(&Settings::default(), &slice_state(None));
    assert!(t.step.contains("Kein Modell"));
    assert!(t.items.is_empty());
}

#[test]
fn slicer_starts_at_preparing_and_names_slicing_next() {
    let t = tipps_rules::slicer(&Settings::default(), &slice_state(Some(SMALL)));
    assert!(t.step.starts_with("Vorbereiten"), "{}", t.step);
    assert!(t.next.as_deref().unwrap_or_default().contains("Slicen"));
    assert_eq!(t.count(TipKind::Error), 0, "{:?}", t.items);
}

#[test]
fn slicer_flags_a_part_that_does_not_fit() {
    let big = PartInfo { size: [400.0, 40.0, 20.0], fits: false };
    let t = tipps_rules::slicer(&Settings::default(), &slice_state(Some(big)));
    assert!(t.has("Passt nicht in den Bauraum"));
    assert_eq!(t.sorted()[0].kind, TipKind::Error);
}

#[test]
fn slicer_flags_abrasive_filament_on_a_brass_nozzle() {
    let mut s = Settings::default();
    s.printer.nozzle_kind = freo::slicer::config::NozzleKind::Brass;
    s.filament = printers::filament_presets().into_iter().find(|f| f.material == Material::PlaCf).unwrap();
    let t = tipps_rules::slicer(&s, &slice_state(Some(SMALL)));
    assert!(t.has("Nozzle passt nicht"));
}

#[test]
fn slicer_warns_about_warping_and_tall_thin_parts() {
    let mut s = Settings::default();
    s.filament = printers::filament_presets().into_iter().find(|f| f.material == Material::Abs).unwrap();
    s.printer.heated_chamber = false;
    let tower = PartInfo { size: [10.0, 10.0, 80.0], fits: true };
    let t = tipps_rules::slicer(&s, &slice_state(Some(tower)));
    assert!(t.has("verzieht sich"), "{:?}", t.items);
    assert!(t.has("Hohes, schmales Teil"));
}

#[test]
fn slicer_warns_about_thin_tops_and_layers_too_thick() {
    let mut s = Settings::default();
    s.process.top_layers = 2;
    s.process.layer_height = 0.2;
    let t = tipps_rules::slicer(&s, &slice_state(Some(SMALL)));
    assert!(t.has("Decke zu dünn"));
    s.process.layer_height = s.printer.nozzle;
    let t = tipps_rules::slicer(&s, &slice_state(Some(SMALL)));
    assert!(t.has("Schichthöhe zu groß"));
}

fn cam_state(stock: Option<[f64; 3]>) -> CamState<'static> {
    CamState { has_part: stock.is_some(), stock, running: false, error: None, sim: None, fresh: false, bigger_machine: None }
}

#[test]
fn cnc_starts_at_setup() {
    let t = tipps_rules::cnc(&Setup::default(), &cam_state(Some([50.0, 50.0, 20.0])));
    assert!(t.step.starts_with("Einrichten"), "{}", t.step);
    assert_eq!(t.count(TipKind::Error), 0, "{:?}", t.items);
}

#[test]
fn cnc_flags_hard_material_on_a_router_and_oversized_stock() {
    let mut s = Setup::default();
    s.machine = all_machines().into_iter().find(|m| m.kind == MachineKind::Router).unwrap();
    s.material = MATERIALS.iter().position(|m| m.needs_mill).expect("a material that needs a mill");
    let huge = [s.machine.x + 100.0, 50.0, s.machine.clearance + 10.0];
    let t = tipps_rules::cnc(&s, &cam_state(Some(huge)));
    assert!(t.has("zu hart für diese Fräse"), "{:?}", t.items);
    assert!(t.has("größer als der Verfahrweg"));
    assert!(t.has("zu hoch für die Maschine"));
}

#[test]
fn cnc_flags_no_operations() {
    let mut s = Setup::default();
    for o in &mut s.ops {
        o.enabled = false;
    }
    let t = tipps_rules::cnc(&s, &cam_state(Some([50.0, 50.0, 20.0])));
    assert!(t.has("Keine Bearbeitung"));
}

fn pcb_state(board: bool) -> PcbState<'static> {
    PcbState { board_view: board, tool: None, erc: None, drc: None, unrouted: 0 }
}

#[test]
fn pcb_empty_schematic_and_board_name_the_first_step() {
    let pr = Project::new("T");
    let t = tipps_rules::pcb(&pr, &pcb_state(false));
    assert!(t.step.contains("leer"), "{}", t.step);
    let t = tipps_rules::pcb(&pr, &pcb_state(true));
    assert!(t.step.contains("Umriss"), "{}", t.step);
}

#[test]
fn pcb_tool_hint_replaces_the_step() {
    let pr = Project::new("T");
    let hint = freo::app::pcb::pcb_tool_hint(&freo::app::pcb::PTool::Wire, false).unwrap();
    let st = PcbState { tool: Some(hint), ..pcb_state(false) };
    assert!(tipps_rules::pcb(&pr, &st).step.starts_with("Draht"));
    assert!(freo::app::pcb::pcb_tool_hint(&freo::app::pcb::PTool::Select, false).is_none());
}

#[test]
fn pcb_board_with_open_connections_says_how_many() {
    let mut pr = Project::new("T");
    pr.board.outline = vec![vec![freo::pcb::geom::P::new(0.0, 0.0), freo::pcb::geom::P::new(50.0, 0.0), freo::pcb::geom::P::new(50.0, 30.0)]];
    let fp = freo::pcb::footprints::all().into_iter().next().expect("a built-in footprint").clone();
    pr.board.footprints.push(freo::pcb::board::FpInst { reference: "R1".into(), value: "1k".into(), fp, pos: Default::default(), rot: 0.0, bottom: false, nets: vec![], locked: false });
    let st = PcbState { unrouted: 3, ..pcb_state(true) };
    let t = tipps_rules::pcb(&pr, &st);
    assert!(t.step.contains("3 Verbindung"), "{}", t.step);
}

// ---------------------------------------------------------------- Blech

mod blech {
    use freo::app::tipps_rules;
    use freo::model::features::*;
    use freo::model::regen;
    use freo::model::sheet::*;

    fn part(t: f64, r: f64, flange_len: f64) -> regen::RegenResult {
        let mut wall = SheetDef::wall(Some(PlaneRef::Datum(TOP_ID)));
        if let SheetOp::Wall(x) = &mut wall.op {
            x.width = Dim::v(100.0);
            x.depth = Dim::v(60.0);
            x.thickness = Dim::v(t);
            x.radius = Dim::v(r);
            x.k_factor = Dim::v(0.4);
        }
        let mut fl = SheetDef::flange(0, 0);
        if let SheetOp::Flange(f) = &mut fl.op {
            f.length = Dim::v(flange_len);
            f.angle = Dim::v(90.0);
            f.relief = ReliefKind::None;
        }
        let mut m = ModelData::new_part("B");
        for (i, def) in [wall, fl].into_iter().enumerate() {
            m.features.push(Feature { id: 100 + i as u64, name: format!("B{}", i), suppressed: false, hidden: false, kind: FeatureKind::Sheet(def) });
        }
        let r = regen::run(&m);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        r
    }

    #[test]
    fn empty_part_starts_with_the_primary_wall() {
        assert!(tipps_rules::sheet(None).next.unwrap().contains("Primärwand"));
    }

    #[test]
    fn good_part_has_no_warnings() {
        let r = part(2.0, 2.0, 30.0);
        let t = tipps_rules::sheet(r.sheet.as_ref());
        assert!(t.step.contains("1 Biegung"), "{}", t.step);
        assert!(!t.has("zu kurz") && !t.has("Biegeradius"), "{:?}", t.items);
    }

    #[test]
    fn tight_radius_and_short_flange_are_flagged() {
        let r = part(3.0, 1.0, 6.0);
        let t = tipps_rules::sheet(r.sheet.as_ref());
        assert!(t.has("Biegeradius kleiner"), "{:?}", t.items);
        assert!(t.has("zu kurz zum Abkanten"), "{:?}", t.items);
    }
}

// ---------------------------------------------------------------- Schweißen, Mechanismus, Formenbau

mod others {
    use freo::app::tipps::TipKind;
    use freo::app::tipps_rules::{self, MechState, MouldState, WeldFacts};
    use freo::model::mechanism::Mechanism;
    use freo::model::weld::WeldType;

    fn fillet(name: &str, a: f64, t: f64) -> WeldFacts {
        WeldFacts { name: name.into(), ty: WeldType::Fillet, size: a, t_min: t, t_max: t, segment: None, field: false, error: None }
    }

    #[test]
    fn weld_sizes_against_the_plates() {
        let t = tipps_rules::weld(&[fillet("N1", 4.0, 8.0)], 2, false);
        assert_eq!(t.count(TipKind::Warn), 0, "{:?}", t.items);
        let t = tipps_rules::weld(&[fillet("N2", 2.0, 2.0)], 2, false);
        assert!(t.has("N2: a-Maß unter 3 mm"));
        assert!(t.has("N2: Naht zu dick"));
        let broken = WeldFacts { error: Some("Kante 3".into()), ..fillet("N3", 4.0, 8.0) };
        assert!(tipps_rules::weld(&[broken], 2, false).has("N3: Referenz fehlt"));
    }

    #[test]
    fn weld_needs_two_parts() {
        assert!(tipps_rules::weld(&[], 1, false).step.contains("zwei Bauteile"));
    }

    #[test]
    fn mechanism_steps_follow_the_model() {
        let m = Mechanism::default();
        let st = MechState { mech: &m, dof: None, running: false, dragging: false };
        assert!(tipps_rules::mechanism(&st).next.unwrap().contains("Verbindung"));
    }

    #[test]
    fn mould_without_shrinkage_warns() {
        let mut setup = freo::apps::mould::MouldSetup::default();
        setup.shrink.pct = [0.0; 3];
        let st = MouldState { has_reference: true, model: None, setup: &setup, split_done: false, running: false, error: None };
        let t = tipps_rules::mould(&st);
        assert!(t.has("Keine Schwindung"));
        assert!(t.has("Noch kein Anguss"));
    }
}

mod fit_actions {
    use freo::app::tipps_rules::{self, CamState, PartInfo, SliceState};
    use freo::app::App;
    use freo::cam::Setup;
    use freo::slicer::Settings;

    #[test]
    fn oversize_problems_carry_a_fix_button() {
        let big = PartInfo { size: [400.0, 40.0, 20.0], fits: false };
        let st = SliceState { part: Some(big), running: false, error: None, sliced: None, fresh: false, preview: false };
        assert_eq!(tipps_rules::slicer(&Settings::default(), &st).action("Passt nicht"), Some("fit"));
        let s = Setup::default();
        let st = CamState { has_part: true, stock: Some([s.machine.x + 50.0, 20.0, 20.0]), running: false, error: None, sim: None, fresh: false, bigger_machine: Some("Große Fräse".into()) };
        let t = tipps_rules::cnc(&s, &st);
        assert_eq!(t.action("Verfahrweg"), Some("fit"));
        assert_eq!(t.action("Passt auf"), Some("machine"));
    }

    #[test]
    fn library_has_a_machine_for_a_big_aluminium_block() {
        let app = App::new(None);
        let m = app.cnc_bigger_machine(glam::DVec3::new(300.0, 200.0, 60.0)).expect("a bigger machine");
        assert!(m.x >= 300.0 && m.y >= 200.0, "{}", m.name());
    }

    #[test]
    fn layer_and_top_helpers() {
        assert!((tipps_rules::layer_for(0.4) - 0.2).abs() < 1e-9);
        assert_eq!(tipps_rules::top_layers_for(0.2), 4);
    }
}
