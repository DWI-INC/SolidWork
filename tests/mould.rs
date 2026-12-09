//! Formenbau: shrinkage, draft classification, undercuts, parting line and the core/cavity
//! split, checked against hand calculations on simple blocks.

use freo::apps::mold::DraftClass;
use freo::apps::mould::{self, MouldSetup, Shrink};
use freo::kernel::csg;
use freo::kernel::math::*;
use freo::model::features::*;
use freo::model::regen;
use freo::sketch::sketch::Sketch;

/// Block 40 (X) × 20 (Y) × 30 (Z) standing on the TOP plane, optionally with a Ø8 hole along
/// X at half height (an undercut for a pull along Y) and drafted side walls.
fn block(side_hole: bool, taper: f64) -> regen::RegenResult {
    let mut m = ModelData::new_part("FORMTEIL");
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(TOP_ID));
    e.sketch = Sketch::rect(40.0, 30.0, 0.0, 0.0);
    e.depth = Dim::v(20.0);
    e.taper = Dim::v(taper);
    m.features.push(Feature { id: 10, name: "Profil 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(e) });
    if side_hole {
        let FeatureKind::Extrude(mut h) = FeatureKind::new_extrude() else { unreachable!() };
        h.plane = Some(PlaneRef::Datum(RIGHT_ID));
        h.sketch = Sketch::circle(4.0, 0.0, 10.0);
        h.depth_type = DepthType::Symmetric;
        h.depth = Dim::v(80.0);
        h.remove = true;
        m.features.push(Feature { id: 11, name: "Querbohrung".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(h) });
    }
    let r = regen::run(&m);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    r
}

fn size(polys: &[csg::CPolygon]) -> V3 {
    csg::bbox(polys).size()
}

#[test]
fn shrinkage_scales_isotropic_and_per_axis() {
    let r = block(false, 0.0);
    let s0 = size(&r.polys);
    assert!((s0 - V3::new(40.0, 20.0, 30.0)).length() < 1e-6, "{:?}", s0);
    let v0 = csg::signed_volume(&r.polys);
    // isotropic 1 %: every length × 1.01, the volume × 1.01³
    let f = Shrink::iso(1.0).factors();
    assert_eq!(f, [1.01; 3]);
    let iso = mould::shrink_polys(&r.polys, f, V3::ZERO);
    let s1 = size(&iso);
    assert!((s1 - s0 * 1.01).length() < 1e-9, "{:?}", s1);
    assert!((csg::signed_volume(&iso) / v0 - 1.01f64.powi(3)).abs() < 1e-9);
    // per axis: 0.5 % in X, 1 % in Y, 2 % in Z
    let f = Shrink::axes(0.5, 1.0, 2.0).factors();
    let ax = mould::shrink_polys(&r.polys, f, V3::ZERO);
    let s2 = size(&ax);
    assert!((s2.x - 40.0 * 1.005).abs() < 1e-9 && (s2.y - 20.0 * 1.01).abs() < 1e-9 && (s2.z - 30.0 * 1.02).abs() < 1e-9, "{:?}", s2);
    assert!((csg::signed_volume(&ax) / v0 - 1.005 * 1.01 * 1.02).abs() < 1e-9);
    // about another origin the part grows away from it: the bottom at Y = 0 stays where it is
    let up = mould::shrink_polys(&r.polys, Shrink::iso(2.0).factors(), V3::new(0.0, 0.0, 0.0));
    assert!(csg::bbox(&up).min.y.abs() < 1e-9);
    // the model built by `prepare` carries the shrinkage
    let s = MouldSetup { shrink: Shrink::iso(1.5), ..Default::default() };
    let m = mould::prepare(&r.polys, &s).unwrap();
    assert!((size(&m.part).x - 40.0 * 1.015).abs() < 1e-9);
}

#[test]
fn draft_angles_are_classified() {
    // the bare classification
    assert_eq!(mould::classify(5.0, 1.0), DraftClass::Cavity);
    assert_eq!(mould::classify(-5.0, 1.0), DraftClass::Core);
    assert_eq!(mould::classify(0.5, 1.0), DraftClass::Low);
    assert_eq!(mould::classify(-0.5, 1.0), DraftClass::Low);
    assert_eq!(mould::classify(0.0, 1.0), DraftClass::None);
    assert!((mould::draft_angle(V3::new(0.0, 0.5f64.sin(), 0.5f64.cos()), V3::Y) - 0.5f64.to_degrees()).abs() < 1e-9);
    // straight block pulled along Y: top to the cavity, bottom to the core, walls without draft
    let r = block(false, 0.0);
    let d = mould::draft_analysis(&r.topo, V3::Y, 1.0);
    assert!((d.area_of(DraftClass::Cavity) - 1200.0).abs() < 1e-6, "{:?}", d.area);
    assert!((d.area_of(DraftClass::Core) - 1200.0).abs() < 1e-6);
    assert!((d.area_of(DraftClass::None) - 2.0 * (40.0 + 30.0) * 20.0).abs() < 1e-6);
    assert!(d.undercut_polys.is_empty());
    // with 3° taper the walls get 3° of draft and pass a 1° requirement but not a 5° one
    let r = block(false, 3.0);
    let d = mould::draft_analysis(&r.topo, V3::Y, 1.0);
    let walls: Vec<usize> = (0..r.topo.polys.len()).filter(|&p| r.topo.planes[p].n.y.abs() < 0.5).collect();
    assert!(!walls.is_empty());
    for &p in &walls {
        assert!((d.angle[p].abs() - 3.0).abs() < 0.05, "wall draft {}", d.angle[p]);
        assert!(matches!(d.class[p], DraftClass::Cavity | DraftClass::Core), "{:?}", d.class[p]);
    }
    let strict = mould::draft_analysis(&r.topo, V3::Y, 5.0);
    assert!(walls.iter().all(|&p| strict.class[p] == DraftClass::Low));
    // pulled along X instead, the ±X end faces take the pull and the top becomes a wall
    let r = block(false, 0.0);
    let dx = mould::draft_analysis(&r.topo, V3::X, 1.0);
    assert!((dx.area_of(DraftClass::Cavity) - 600.0).abs() < 1e-6 && (dx.area_of(DraftClass::Core) - 600.0).abs() < 1e-6, "{:?}", dx.area);
}

#[test]
fn side_hole_is_an_undercut() {
    let r = block(true, 0.0);
    let d = mould::draft_analysis(&r.topo, V3::Y, 1.0);
    assert!(!d.undercut_polys.is_empty(), "the cross hole must be found");
    assert!(!d.undercut_faces.is_empty());
    // every undercut polygon lies on the hole wall (4 mm from its axis at Y = 10, Z = 0)
    for &p in &d.undercut_polys {
        let c = r.topo.poly_centroid(p);
        let rad = ((c.y - 10.0).powi(2) + c.z.powi(2)).sqrt();
        assert!((rad - 4.0).abs() < 0.3, "undercut off the hole at {:?}", c);
    }
    // about the upper and lower half of the wall of a Ø8 × 40 hole (faceted)
    let wall = std::f64::consts::PI * 8.0 * 40.0;
    assert!(d.undercut_area > wall * 0.5 && d.undercut_area < wall * 1.01, "{} of {}", d.undercut_area, wall);
    // pulled along X the hole is in the pull direction: no undercut
    let dx = mould::draft_analysis(&r.topo, V3::X, 1.0);
    assert!(dx.undercut_polys.is_empty());
}

#[test]
fn parting_line_follows_the_silhouette() {
    let r = block(false, 0.0);
    let p = mould::parting_line(&r.topo, V3::Y, None);
    // the largest section reaches the bottom: the part sits in the cavity, parted at Y = 0
    assert!(p.level.abs() < 1e-9, "level {}", p.level);
    assert!((p.length() - 2.0 * (40.0 + 30.0)).abs() < 1e-6, "length {}", p.length());
    // the silhouette has both rims of the walls
    let sl: f64 = p.silhouette.iter().map(|(a, b)| (*b - *a).length()).sum();
    assert!((sl - 4.0 * (40.0 + 30.0)).abs() < 1e-6, "{}", sl);
    // a level given by the user: the section there
    let q = mould::parting_line(&r.topo, V3::Y, Some(12.0));
    assert!((q.level - 12.0).abs() < 1e-9 && (q.length() - 140.0).abs() < 1e-6);
}

fn check_split(setup: &MouldSetup, r: &regen::RegenResult) -> mould::Split {
    let m = mould::prepare(&r.polys, setup).unwrap();
    let s = mould::split(&m).unwrap();
    let wp = (m.wp_hi - m.wp_lo).x * (m.wp_hi - m.wp_lo).y * (m.wp_hi - m.wp_lo).z;
    assert!((s.vol_workpiece - wp).abs() < 1e-6 * wp);
    assert!(s.vol_cavity > 0.0 && s.vol_core > 0.0, "{} {}", s.vol_cavity, s.vol_core);
    // each half lies on its side of the parting plane
    let (cl, _) = m.frame.bounds(&s.cavity);
    let (_, kh) = m.frame.bounds(&s.core);
    assert!(cl.z >= m.parting.level - 1e-6 && kh.z <= m.parting.level + 1e-6);
    s
}

#[test]
fn core_and_cavity_add_up_to_workpiece_minus_part() {
    let r = block(false, 0.0);
    let setup = MouldSetup { shrink: Shrink::iso(0.6), level: Some(8.0), ..Default::default() };
    let s = check_split(&setup, &r);
    let vp = 40.0 * 20.0 * 30.0 * 1.006f64.powi(3);
    assert!((s.vol_part - vp).abs() < 1e-6 * vp);
    let want = s.vol_workpiece - s.vol_part;
    assert!((s.vol_cavity + s.vol_core - want).abs() < 1e-6 * want, "{} + {} vs {}", s.vol_cavity, s.vol_core, want);
    // parted 8 mm up the 20.12 mm high block: the core holds the lower 8 mm of the part
    let m = mould::prepare(&r.polys, &setup).unwrap();
    let ext = m.wp_hi - m.wp_lo;
    let core_want = ext.x * ext.y * (8.0 - m.wp_lo.z) - (40.0 * 1.006) * (30.0 * 1.006) * 8.0;
    assert!((s.vol_core - core_want).abs() < 1e-6 * core_want, "{} vs {}", s.vol_core, core_want);

    // parted at the silhouette (the bottom face lies in the parting plane)
    let s = check_split(&MouldSetup::default(), &r);
    assert!(s.balance_error() < 1e-6 * s.vol_workpiece, "{}", s.balance_error());

    // with sprue, runner and gate the halves still add up (minus the feed system)
    let mut feed = MouldSetup { level: Some(8.0), ..Default::default() }.with_feed();
    feed.cooling = None;
    let s = check_split(&feed, &r);
    assert!(s.vol_feed > 50.0, "feed volume {}", s.vol_feed);
    assert!(s.balance_error() < 1e-5 * s.vol_workpiece, "{}", s.balance_error());

    // cooling bores take material from both halves
    let cool = MouldSetup { level: Some(8.0), cooling: Some(mould::Cooling::default()), ..Default::default() };
    let m = mould::prepare(&r.polys, &cool).unwrap();
    assert_eq!(m.cool_cavity.len(), 3);
    assert_eq!(m.cool_core.len(), 3);
    let c = mould::split(&m).unwrap();
    let bores: f64 = m.cool_cavity.iter().chain(&m.cool_core).map(|b| csg::signed_volume(b)).sum::<f64>();
    let lost = want - (c.vol_cavity + c.vol_core);
    assert!(lost > 0.8 * bores && lost < 1.01 * bores, "{} vs bores {}", lost, bores);
}

#[test]
fn split_with_undercut_part_and_other_pull() {
    let r = block(true, 2.0);
    let s = check_split(&MouldSetup { dir: V3::Z, ..Default::default() }, &r);
    assert!(s.balance_error() < 1e-5 * s.vol_workpiece, "{}", s.balance_error());
}
