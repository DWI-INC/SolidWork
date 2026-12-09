use freo::model::regen;
use freo::pcb::board::FpInst;
use freo::pcb::enclosure::{build, CaseOptions};
use freo::pcb::footprints::{self, Pad, PadShape};
use freo::pcb::geom::p;

fn board_with_usb_and_holes() -> freo::pcb::Project {
    let mut pr = freo::pcb::demo::routed();
    let (lo, hi) = pr.board.size().unwrap();
    let usb = footprints::find("Connector_USB:USB_C_Receptacle_PowerOnly_6P").unwrap().clone();
    // front of the receptacle at the lower board edge (y = hi.y)
    pr.board.footprints.push(FpInst { reference: "J9".into(), value: "USB-C".into(), fp: usb, pos: p((lo.x + hi.x) / 2.0, hi.y - 3.65), rot: 180.0, bottom: false, nets: vec![], locked: false });
    let mut hole = footprints::all().into_iter().next().unwrap().clone();
    hole.id = "MountingHole:MountingHole_2.7mm".into();
    hole.pads = vec![Pad { num: "".into(), pos: p(0.0, 0.0), size: p(2.7, 2.7), shape: PadShape::Circle, drill: 2.7, rot: 0.0, npth: true, slot: 0.0, ..hole.pads[0].clone() }];
    hole.body.clear();
    hole.port = None;
    for (i, at) in [p(lo.x + 3.5, lo.y + 3.5), p(hi.x - 3.5, hi.y - 3.5)].into_iter().enumerate() {
        pr.board.footprints.push(FpInst { reference: format!("H{}", i + 1), value: "M2.5".into(), fp: hole.clone(), pos: at, rot: 0.0, bottom: false, nets: vec![], locked: false });
    }
    pr
}

#[test]
fn case_and_lid_regenerate_with_posts_and_an_opening() {
    let pr = board_with_usb_and_holes();
    let (base, lid, rep) = build(&pr, "CASE", &CaseOptions::default()).unwrap();
    assert_eq!(rep.posts, 2, "{:?}", rep);
    assert!(rep.openings.iter().any(|(r, _)| r == "J9"), "{:?}", rep);
    assert!(rep.inside.is_empty());
    let rb = regen::run(&base);
    assert!(rb.errors.is_empty(), "case: {:?}", rb.errors);
    let rl = regen::run(&lid);
    assert!(rl.errors.is_empty(), "lid: {:?}", rl.errors);
    // the hollow, the posts and the opening all add faces to a plain box
    assert!(rb.topo.faces.len() > 20, "{}", rb.topo.faces.len());
    let (lo, hi) = pr.board.size().unwrap();
    assert!((rep.outer[0] - (hi.x - lo.x + 6.0)).abs() < 1e-6);
}

#[test]
fn a_board_without_outline_is_refused() {
    let mut pr = freo::pcb::demo::routed();
    pr.board.outline.clear();
    assert!(build(&pr, "X", &CaseOptions::default()).is_err());
}

#[test]
fn order_package_has_gerber_drill_bom_and_placement() {
    let pr = freo::pcb::demo::routed();
    let (files, warn) = freo::pcb::fab::order_package(&pr, "DEMO");
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.iter().any(|n| n.starts_with("gerber/") && n.ends_with(".gbrjob")), "{:?}", names);
    assert!(names.iter().any(|n| n.contains(".drl") || n.contains("PTH")), "{:?}", names);
    assert!(names.contains(&"bestueckung/DEMO-BOM.csv") && names.contains(&"bestueckung/DEMO-CPL.csv"));
    assert!(names.contains(&"LIESMICH.txt"));
    assert!(warn.is_empty(), "{:?}", warn);
    let zip = freo::app::export::zip_stored(&files.iter().map(|(n, t)| (n.as_str(), t.as_bytes().to_vec())).collect::<Vec<_>>());
    let back = freo::slicer::modelfile::unzip(&zip).unwrap();
    assert_eq!(back.len(), files.len());
}
