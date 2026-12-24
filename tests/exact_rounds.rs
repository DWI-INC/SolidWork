//! Rounds along edges that meet stay on the exact solid: ball corners, mitres and tangent
//! chains come out as spheres, cylinders and tori, their volumes as the formulas say, and the
//! features after them go on exactly.

use freo::app::export::mass_properties;
use freo::kernel::math::{V2, V3};
use freo::kernel::topology::EdgeChain;
use freo::model::features::*;
use freo::model::regen::{self, RegenResult};
use freo::sketch::sketch::Sketch;
use std::f64::consts::PI;

const A: f64 = 60.0;
const B: f64 = 40.0;
const C: f64 = 30.0;

fn add(m: &mut ModelData, kind: FeatureKind) -> u64 {
    let id = m.features.iter().map(|f| f.id).max().unwrap_or(0).max(9) + 1;
    m.features.push(Feature { id, name: format!("F{id}"), suppressed: false, hidden: false, kind });
    id
}

fn extrude(sk: Sketch, depth: f64, remove: bool) -> FeatureKind {
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(FRONT_ID));
    e.sketch = sk;
    e.depth = Dim::v(depth);
    e.remove = remove;
    if remove {
        e.depth_type = DepthType::Symmetric;
    }
    FeatureKind::Extrude(e)
}

/// 60 × 40 × 30, z from 0 to 30.
fn block() -> ModelData {
    let mut m = ModelData::new_part("Q");
    add(&mut m, extrude(Sketch::rect(A, B, 0.0, 0.0), C, false));
    m
}

/// A round over the edges `pick` accepts, one set per radius.
fn round(m: &mut ModelData, sets: &[(f64, &dyn Fn(&EdgeChain) -> bool)]) -> u64 {
    let t = regen::run(m).topo;
    let FeatureKind::Round(mut d) = FeatureKind::new_round() else { unreachable!() };
    d.sets = sets
        .iter()
        .map(|(r, pick)| {
            let mut s = RoundSet::new(*r);
            s.edges = (0..t.chains.len()).filter(|&i| pick(&t.chains[i])).map(|i| t.edge_ref(i)).collect();
            assert!(!s.edges.is_empty());
            s
        })
        .collect();
    add(m, FeatureKind::Round(d))
}

fn upright(c: &EdgeChain) -> bool {
    let d = c.points[c.points.len() - 1] - c.points[0];
    d.z.abs() > 1.0 && d.x.abs() + d.y.abs() < 1e-6
}

fn on_top(c: &EdgeChain) -> bool {
    c.points.iter().all(|p| (p.z - C).abs() < 1e-6)
}

fn run(m: &ModelData, exact: &[u64]) -> RegenResult {
    let r = regen::run(m);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    for id in exact {
        assert!(r.exact_booleans.contains(id), "feature {id} left the exact solid: {:?}", r.exact_booleans);
    }
    r
}

fn volume(r: &RegenResult) -> f64 {
    mass_properties(r, 1.0).volume
}

fn surfaces(r: &RegenResult, name: &str) -> usize {
    let used: std::collections::BTreeSet<u32> = r.polys.iter().map(|p| p.tag).collect();
    used.iter().filter(|t| r.exact_surfaces.get(t).is_some_and(|s| s.name() == name)).count()
}

/// The area between a right angle and the arc of radius r in it, and how far its centroid lies
/// from either side.
fn fillet(r: f64) -> (f64, f64) {
    let area = r * r * (1.0 - PI / 4.0);
    (area, (r * r * r / 2.0 - PI * r * r / 4.0 * (r - 4.0 * r / (3.0 * PI))) / area)
}

/// The mass properties integrate facet by facet on the true surfaces, which leaves a few parts
/// in 100 000 along edges that are no straight lines in (u, v); the kernel's own tests hold the
/// bodies to 1e-9. A corner left out would be ten times as much.
fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 5e-5 * want, "{got} vs {want}");
}

#[test]
fn all_edges_of_a_block_and_a_hole_through_a_corner_after() {
    let mut m = block();
    let r = 5.0;
    let id = round(&mut m, &[(r, &|_| true)]);
    let res = run(&m, &[id]);
    let (x, y, z) = (A - 2.0 * r, B - 2.0 * r, C - 2.0 * r);
    near(volume(&res), x * y * z + 2.0 * r * (x * y + y * z + z * x) + PI * r * r * (x + y + z) + 4.0 / 3.0 * PI * r.powi(3));
    assert_eq!((surfaces(&res, "Kugel"), surfaces(&res, "Zylinder")), (8, 12));
    // a hole that takes one upright round and its two ball corners with it
    let hole = add(&mut m, extrude(Sketch::circle(9.0, A / 2.0, B / 2.0), 200.0, true));
    let cut = run(&m, &[id, hole]);
    assert_eq!((surfaces(&cut, "Kugel"), surfaces(&cut, "Zylinder")), (6, 12));
    assert!(volume(&cut) < volume(&res) - 100.0);
}

#[test]
fn the_rim_of_a_face_with_sharp_and_with_rounded_uprights() {
    let r = 4.0;
    let (area, q) = fillet(r);
    let mut m = block();
    let id = round(&mut m, &[(r, &on_top)]);
    near(volume(&run(&m, &[id])), A * B * C - area * (2.0 * (A + B) - 8.0 * q));
    // uprights first, then the rim: lines and arcs that run into each other
    let mut m = block();
    let big = 10.0;
    let first = round(&mut m, &[(big, &upright)]);
    let rim = round(&mut m, &[(r, &on_top)]);
    let res = run(&m, &[first, rim]);
    let plate = (A * B - (4.0 - PI) * big * big) * C;
    near(volume(&res), plate - area * (2.0 * (A + B) - 8.0 * big + 2.0 * PI * (big - q)));
    assert_eq!(surfaces(&res, "Torus"), 4);
    // the solid under it shells on
    let FeatureKind::Shell(mut sh) = FeatureKind::new_shell() else { unreachable!() };
    sh.thickness = Dim::v(1.5);
    let t = &res.topo;
    let bottom = (0..t.faces.len()).find(|&f| t.faces[f].planar && t.faces[f].normal.z < -0.99).unwrap();
    sh.faces = vec![t.face_ref(bottom)];
    let shell = add(&mut m, FeatureKind::Shell(sh));
    let v = volume(&run(&m, &[first, rim]));
    assert!(v > 0.0 && v < volume(&res) / 3.0, "{v}, {shell}");
}

#[test]
fn a_chord_round_and_fine_rounds_meet_in_corners_too() {
    let mut m = block();
    let r = 4.0;
    let id = round(&mut m, &[(r, &on_top)]);
    let want = volume(&run(&m, &[id]));
    for fine in [false, true] {
        let FeatureKind::Round(d) = &mut m.features.last_mut().unwrap().kind else { unreachable!() };
        d.fine = fine;
        // the chord a right angle's round of 4 spans
        d.sets[0].chord = !fine;
        d.sets[0].radius = Dim::v(if fine { r } else { r * 2f64.sqrt() });
        near(volume(&run(&m, &[id])), want);
    }
}

#[test]
fn corners_the_exact_tool_does_not_make_still_come_out() {
    // two radii in a corner: the polygon rounds with their setback blend, no error
    let mut m = block();
    let id = round(&mut m, &[(8.0, &upright), (4.0, &|c| !upright(c))]);
    let r = run(&m, &[]);
    assert!(!r.exact_booleans.contains(&id));
    let v = volume(&r);
    assert!(v < A * B * C && v > 0.9 * A * B * C, "{v}");
    // a step's inner corner: convex and concave edges in one feature
    let mut m = ModelData::new_part("L");
    let mut sk = Sketch::default();
    let p: Vec<i64> = [(0.0, 0.0), (50.0, 0.0), (50.0, 15.0), (20.0, 15.0), (20.0, 40.0), (0.0, 40.0)].iter().map(|&(x, y)| sk.add_point(V2::new(x, y))).collect();
    (0..6).for_each(|k| {
        sk.add_line(p[k], p[(k + 1) % 6]);
    });
    add(&mut m, extrude(sk, C, false));
    let id = round(&mut m, &[(3.0, &on_top)]);
    let r = run(&m, &[id]);
    // the rim's section along its centroid's path: shorter at the five outer corners, longer
    // at the inner one
    let (area, q) = fillet(3.0);
    near(volume(&r), 1250.0 * C - area * (180.0 - 5.0 * 2.0 * q + 2.0 * q));
    assert!(r.topo.contains(V3::new(10.0, 10.0, 29.0)));
}

#[test]
fn rounded_corners_go_out_and_come_back_as_step_solids() {
    let r = 5.0;
    let grown = {
        let (x, y, z) = (A - 2.0 * r, B - 2.0 * r, C - 2.0 * r);
        x * y * z + 2.0 * r * (x * y + y * z + z * x) + PI * r * r * (x + y + z) + 4.0 / 3.0 * PI * r.powi(3)
    };
    let (area, q) = fillet(r);
    let rim = A * B * C - area * (2.0 * (A + B) - 8.0 * q);
    for (all, want, balls) in [(true, grown, 8), (false, rim, 0)] {
        let mut m = block();
        round(&mut m, &[(r, &|c| all || on_top(c))]);
        let text = freo::model::step_export::step_text(&regen::run(&m), "Q", "q.stp").expect("exact export");
        assert_eq!(text.matches("SPHERICAL_SURFACE").count(), balls);
        let back = freo::model::step_import::import_exact(&text).unwrap();
        let b = back.body.unwrap_or_else(|| panic!("{}", back.note));
        b.validate().unwrap();
        let v = freo::kernel::brep::query::volume(&b);
        assert!((v - want).abs() < 1e-5 * want, "{v} vs {want}: {}", back.note);
    }
}
