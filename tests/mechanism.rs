//! Mechanism application: joints, closed-loop position solve, motors, limits, gears, cams,
//! interference during motion, measures and saving with the assembly.

use freo::kernel::math::*;
use freo::model::assembly::*;
use freo::model::features::*;
use freo::model::mechanism::*;
use freo::sketch::sketch::Sketch;
use glam::DQuat;

fn feat(id: u64, kind: FeatureKind) -> Feature {
    Feature { id, name: format!("F{}", id), suppressed: false, hidden: false, kind }
}

/// A plate sketched on FRONT (XY) and extruded `t` along +Z.
fn plate(name: &str, sk: Sketch, t: f64) -> ModelData {
    let mut m = ModelData::new_part(name);
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(FRONT_ID));
    e.sketch = sk;
    e.depth = Dim::v(t);
    m.features.push(feat(10, FeatureKind::Extrude(e)));
    m
}

/// A link from its origin along +X, `len` between the joint centres.
fn bar(name: &str, len: f64) -> ModelData {
    plate(name, Sketch::rect(len + 10.0, 10.0, len / 2.0, 0.0), 5.0)
}

/// Placement of a link from `a` to `b` in the XY plane at height `z`.
fn link_at(a: V2, b: V2, z: f64) -> Placement {
    let d = b - a;
    Placement { rot: DQuat::from_rotation_z(d.y.atan2(d.x)), pos: V3::new(a.x, a.y, z) }
}

fn z_axis(p: V2) -> JFrame {
    JFrame::from_axis(V3::new(p.x, p.y, 0.0), V3::Z)
}

fn circle_cut(c1: V2, r1: f64, c2: V2, r2: f64, upper: bool) -> V2 {
    let d = (c2 - c1).length();
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h = (r1 * r1 - a * a).max(0.0).sqrt();
    let e = (c2 - c1) / d;
    let m = c1 + e * a;
    let n = V2::new(-e.y, e.x);
    if upper {
        m + n * h
    } else {
        m - n * h
    }
}

struct Built {
    asm: AssemblyData,
    ctx: MechContext,
}

fn build(mut asm: AssemblyData) -> Built {
    let res = regen(&asm, &mut PartCache::default(), &RegenOpts::default());
    for c in &mut asm.components {
        if let Some(pl) = res.placements.get(&c.id) {
            c.placement = *pl;
        }
    }
    let ctx = MechContext::from_asm(&asm, &res);
    Built { asm, ctx }
}

fn add_joint(asm: &mut AssemblyData, kind: JointKind, a: u64, b: u64, f: JFrame) -> u32 {
    let pa = asm.component(a).map(|c| c.placement).unwrap_or_default();
    let pb = asm.component(b).map(|c| c.placement).unwrap_or_default();
    let id = asm.mechanism.new_id();
    let n = format!("Verbindung_{}", id);
    asm.mechanism.joints.push(Joint::new(id, &n, kind, a, b, f, &pa, &pb));
    id
}

const A: f64 = 40.0; // crank
const B: f64 = 120.0; // coupler
const C: f64 = 80.0; // rocker
const D: f64 = 100.0; // ground

/// Crank–rocker four-bar in the XY plane, crank at 90°; returns the assembly and joint ids.
fn four_bar() -> (AssemblyData, [u32; 4]) {
    let mut asm = AssemblyData::new("FOURBAR");
    for (n, l) in [("CRANK", A), ("COUPLER", B), ("ROCKER", C)] {
        asm.add_part(bar(n, l), None);
    }
    let pa = V2::new(0.0, 0.0);
    let pd = V2::new(D, 0.0);
    let pb = V2::new(0.0, A);
    let pc = circle_cut(pb, B, pd, C, true);
    asm.components.push(Component::new(100, "CRANK", link_at(pa, pb, 0.0)));
    asm.components.push(Component::new(101, "COUPLER", link_at(pb, pc, 5.0)));
    asm.components.push(Component::new(102, "ROCKER", link_at(pd, pc, 10.0)));
    asm.next_id = 103;
    let j1 = add_joint(&mut asm, JointKind::Pin, GROUND, 100, z_axis(pa));
    let j2 = add_joint(&mut asm, JointKind::Pin, 100, 101, z_axis(pb));
    let j3 = add_joint(&mut asm, JointKind::Pin, 101, 102, z_axis(pc));
    let j4 = add_joint(&mut asm, JointKind::Pin, 102, GROUND, z_axis(pd));
    (asm, [j1, j2, j3, j4])
}

#[test]
fn four_bar_position_solve_matches_the_loop_closure() {
    let (asm, j) = four_bar();
    let b = build(asm);
    let s = Solver::new(&b.asm.mechanism, &b.ctx);
    let mut st = s.state(&b.ctx);
    assert_eq!(s.bodies, vec![100, 101, 102]);
    assert_eq!(s.dof(&st), 1, "a four-bar has one degree of freedom");
    let pd = V2::new(D, 0.0);
    let mut prev_c = circle_cut(V2::new(0.0, A), B, pd, C, true);
    for step in 1..=36 {
        let q = (step as f64 * 10.0).to_radians();
        s.set_coord(&mut st, j[0], 0, q).expect("four-bar solves at every crank angle");
        let phi = 90f64.to_radians() + q;
        let pb = V2::new(A * phi.cos(), A * phi.sin());
        // the rocker end on the branch nearest to the previous one
        let (u, l) = (circle_cut(pb, B, pd, C, true), circle_cut(pb, B, pd, C, false));
        let pc = if (u - prev_c).length() < (l - prev_c).length() { u } else { l };
        prev_c = pc;
        let crank_tip = st.pl[0].point(V3::new(A, 0.0, 0.0));
        let coupler_end = st.pl[1].point(V3::new(B, 0.0, 0.0));
        let rocker_end = st.pl[2].point(V3::new(C, 0.0, 0.0));
        assert!((crank_tip - V3::new(pb.x, pb.y, 0.0)).length() < 1e-5, "crank tip at {}°: {:?}", step * 10, crank_tip);
        assert!((coupler_end.truncate() - pc).length() < 1e-4, "coupler end at {}°: {:?} vs {:?}", step * 10, coupler_end, pc);
        assert!((rocker_end.truncate() - pc).length() < 1e-4, "rocker end at {}°", step * 10);
        // the links stay in their planes
        assert!((coupler_end.z - 5.0).abs() < 1e-6 && (st.pl[1].pos.z - 5.0).abs() < 1e-6 && (st.pl[2].pos.z - 10.0).abs() < 1e-6);
        // the rocker joint's coordinate is the rocker's rotation from the assembled position
        let ang = |v: V2| v.y.atan2(v.x);
        let r0 = ang(circle_cut(V2::new(0.0, A), B, pd, C, true) - pd);
        let r = ang(pc - pd);
        let q4 = s.coord(&st, j[3], 0).unwrap();
        assert!((wrap_angle(-(r - r0)) - wrap_angle(q4)).abs() < 1e-6, "rocker angle {} vs {}", q4, r - r0);
    }
}

fn wrap_angle(a: f64) -> f64 {
    (a + std::f64::consts::PI).rem_euclid(2.0 * std::f64::consts::PI) - std::f64::consts::PI
}

fn spin_motor(m: &mut Mechanism, joint: u32, deg_per_s: f64) -> u32 {
    let id = m.new_id();
    m.motors.push(Motor { id, name: format!("Motor_{}", id), joint, coord: 0, mode: MotorMode::Velocity, profile: Profile::Const { a: deg_per_s }, enabled: true });
    id
}

fn analysis(end: f64, rate: f64, interference: InterfMode) -> Analysis {
    Analysis { name: "Analyse1".into(), start: 0.0, end, rate, motors: vec![], interference }
}

const R: f64 = 30.0;
const L: f64 = 100.0;

/// Slider-crank: crank R about the origin, rod L, slider moving along X; crank at 0°.
fn slider_crank() -> (AssemblyData, u32, u32) {
    let mut asm = AssemblyData::new("SLIDERCRANK");
    asm.add_part(bar("CRANK", R), None);
    asm.add_part(bar("ROD", L), None);
    asm.add_part(plate("SLIDER", Sketch::rect(20.0, 14.0, 0.0, 0.0), 5.0), None);
    asm.components.push(Component::new(100, "CRANK", link_at(V2::ZERO, V2::new(R, 0.0), 0.0)));
    asm.components.push(Component::new(101, "ROD", link_at(V2::new(R, 0.0), V2::new(R + L, 0.0), 5.0)));
    asm.components.push(Component::new(102, "SLIDER", Placement::translation(V3::new(R + L, 0.0, 10.0))));
    asm.next_id = 103;
    let crank = add_joint(&mut asm, JointKind::Pin, GROUND, 100, z_axis(V2::ZERO));
    add_joint(&mut asm, JointKind::Pin, 100, 101, z_axis(V2::new(R, 0.0)));
    add_joint(&mut asm, JointKind::Pin, 101, 102, z_axis(V2::new(R + L, 0.0)));
    let slide = add_joint(&mut asm, JointKind::Slider, GROUND, 102, JFrame::from_axis(V3::new(R + L, 0.0, 0.0), V3::X));
    (asm, crank, slide)
}

#[test]
fn slider_crank_analysis_follows_the_crank_formula() {
    let (mut asm, crank, slide) = slider_crank();
    spin_motor(&mut asm.mechanism, crank, 360.0);
    let b = build(asm);
    assert_eq!(Solver::new(&b.asm.mechanism, &b.ctx).dof(&Solver::new(&b.asm.mechanism, &b.ctx).state(&b.ctx)), 1);
    let an = analysis(1.0, 72.0, InterfMode::None);
    let r = run(&b.asm.mechanism, &an, &b.ctx, |_| true);
    assert!(r.complete(), "{:?}", r.message);
    assert_eq!(r.times.len(), 73);
    let x = |th: f64| R * th.cos() + (L * L - (R * th.sin()).powi(2)).sqrt();
    for (f, t) in r.times.iter().enumerate() {
        let th = 2.0 * std::f64::consts::PI * t;
        let pos = r.pose(f, 102).unwrap().pos;
        assert!((pos.x - x(th)).abs() < 1e-4, "slider at t={}: {} vs {}", t, pos.x, x(th));
        assert!(pos.y.abs() < 1e-6 && (pos.z - 10.0).abs() < 1e-6);
        // the slider joint reads the travel from the assembled position (R + L)
        let q = r.coord(f, slide, 0).unwrap();
        assert!((q - (x(th) - R - L)).abs() < 1e-4);
        let qc = r.coord(f, crank, 0).unwrap();
        assert!((qc - 360.0 * t).abs() < 1e-6, "crank keeps turning past 180°: {}", qc);
    }
    // velocity and acceleration of the slider (finite differences of the recorded motion)
    let pt = |q| Measure { name: "v".into(), kind: MeasureKind::Point { comp: 102, p: V3::ZERO, axis: Component3::X }, quantity: q };
    let v = series(&b.asm.mechanism, &pt(Quantity::Velocity), &r, &b.ctx);
    let w = 2.0 * std::f64::consts::PI;
    for (t, val) in v.iter().map(|p| (p[0], p[1])).skip(1).take(70) {
        let th = w * t;
        let exact = -R * w * th.sin() * (1.0 + R * th.cos() / (L * L - (R * th.sin()).powi(2)).sqrt());
        assert!((val - exact).abs() < 0.01 * R * w * 1.5, "velocity at t={}: {} vs {}", t, val, exact);
    }
    let a = series(&b.asm.mechanism, &pt(Quantity::Acceleration), &r, &b.ctx);
    // at θ = 0 the slider decelerates hardest: −Rω²(1 + R/L)
    let a0 = a[72][1];
    let exact = -R * w * w * (1.0 + R / L);
    assert!((a0 - exact).abs() < 0.02 * exact.abs(), "acceleration at the end {} vs {}", a0, exact);
}

#[test]
fn joint_limit_stops_a_driven_pin() {
    let mut asm = AssemblyData::new("LIMIT");
    asm.add_part(bar("ARM", 100.0), None);
    asm.components.push(Component::new(100, "ARM", Placement::default()));
    asm.next_id = 101;
    let j = add_joint(&mut asm, JointKind::Pin, GROUND, 100, z_axis(V2::ZERO));
    asm.mechanism.joint_mut(j).unwrap().limits = vec![Some([-30.0, 45.0])];
    spin_motor(&mut asm.mechanism, j, 90.0);
    let b = build(asm);
    let r = run(&b.asm.mechanism, &analysis(1.0, 20.0, InterfMode::None), &b.ctx, |_| true);
    assert!(r.complete(), "{:?}", r.message);
    let last = *r.coords.last().unwrap().first().unwrap();
    assert!((last - 45.0).abs() < 1e-6, "the arm stops at the upper limit, not at {}", last);
    // before 0.5 s it moves freely, after that it sits at the limit
    assert!((r.coord(5, j, 0).unwrap() - 22.5).abs() < 1e-6);
    let first_stop = r.stops.iter().map(|s| s.0).min().expect("limit stop recorded");
    assert!((r.times[first_stop] - 0.5).abs() < 0.051, "stopped at t={}", r.times[first_stop]);
    // dragging past the limit also stops there
    let s = Solver::new(&b.asm.mechanism, &b.ctx);
    let mut st = s.state(&b.ctx);
    let stops = s.drag(&mut st, 100, V3::new(100.0, 0.0, 0.0), V3::new(0.0, -100.0, 0.0), &[]).unwrap();
    assert_eq!(stops, vec![(j, 0)]);
    assert!((s.coord(&st, j, 0).unwrap().to_degrees() + 30.0).abs() < 1e-6);
}

#[test]
fn rocker_limit_blocks_the_four_bar() {
    let (mut asm, j) = four_bar();
    asm.mechanism.joint_mut(j[3]).unwrap().limits = vec![Some([-12.0, 12.0])];
    spin_motor(&mut asm.mechanism, j[0], 90.0);
    let b = build(asm);
    let r = run(&b.asm.mechanism, &analysis(4.0, 20.0, InterfMode::None), &b.ctx, |_| true);
    let msg = r.message.clone().expect("the motion is blocked");
    assert!(msg.contains("Gelenkgrenze"), "{}", msg);
    assert!(r.times.len() > 1 && r.times.len() < 81);
    for row in &r.coords {
        let rocker = row[3];
        assert!(rocker.abs() <= 12.0 + 1e-6, "rocker beyond its limit: {}", rocker);
    }
}

#[test]
fn interference_is_found_while_an_arm_swings_into_a_block() {
    let mut asm = AssemblyData::new("SWING");
    asm.add_part(plate("ARM", Sketch::rect(110.0, 10.0, 50.0, 0.0), 10.0), None);
    asm.add_part(plate("STOP", Sketch::rect(20.0, 20.0, 0.0, 0.0), 10.0), None);
    asm.components.push(Component::new(100, "ARM", Placement::default()));
    let mut stop = Component::new(101, "STOP", Placement::translation(V3::new(0.0, 70.0, 0.0)));
    stop.constraints.push(AsmConstraint::new(AsmCType::Fix));
    asm.components.push(stop);
    asm.next_id = 102;
    let j = add_joint(&mut asm, JointKind::Pin, GROUND, 100, z_axis(V2::ZERO));
    asm.mechanism.ground.push(101);
    spin_motor(&mut asm.mechanism, j, 180.0);
    let b = build(asm);
    let r = run(&b.asm.mechanism, &analysis(1.0, 36.0, InterfMode::Unconnected), &b.ctx, |_| true);
    assert!(r.complete(), "{:?}", r.message);
    assert!(!r.hits.is_empty(), "the arm passes through the block");
    for h in &r.hits {
        assert_eq!((h.a, h.b), (100, 101));
        let ang = r.coord(h.frame, j, 0).unwrap();
        assert!((ang - 90.0).abs() < 20.0, "interference only near 90°, found at {}°", ang);
        assert!(h.volume > 1.0);
    }
    assert!(r.hits.iter().any(|h| (r.coord(h.frame, j, 0).unwrap() - 90.0).abs() < 1e-6), "the frame at 90° interferes");
    let pairs = r.hit_pairs();
    assert_eq!(pairs.len(), 1);
    // full overlap at 90°: the arm's 10 x 20 x 10 piece inside the block
    assert!((pairs[0].2 - 2000.0).abs() < 1.0, "volume {}", pairs[0].2);
    // with the check off nothing is reported
    let r2 = run(&b.asm.mechanism, &analysis(1.0, 36.0, InterfMode::None), &b.ctx, |_| true);
    assert!(r2.hits.is_empty());
}

#[test]
fn gear_pair_turns_the_driven_gear_by_the_ratio() {
    let mut asm = AssemblyData::new("GEARS");
    asm.add_part(plate("G20", Sketch::circle(20.0, 0.0, 0.0), 5.0), None);
    asm.add_part(plate("G40", Sketch::circle(40.0, 0.0, 0.0), 5.0), None);
    asm.components.push(Component::new(100, "G20", Placement::default()));
    asm.components.push(Component::new(101, "G40", Placement::translation(V3::new(60.0, 0.0, 0.0))));
    asm.next_id = 102;
    let ja = add_joint(&mut asm, JointKind::Pin, GROUND, 100, z_axis(V2::ZERO));
    let jb = add_joint(&mut asm, JointKind::Pin, GROUND, 101, z_axis(V2::new(60.0, 0.0)));
    let id = asm.mechanism.new_id();
    asm.mechanism.gears.push(GearPair { id, name: "Zahnradpaar_1".into(), ja, jb, ra: 20.0, rb: 40.0, internal: false, enabled: true });
    spin_motor(&mut asm.mechanism, ja, 360.0);
    let b = build(asm);
    let s = Solver::new(&b.asm.mechanism, &b.ctx);
    assert_eq!(s.dof(&s.state(&b.ctx)), 1);
    let r = run(&b.asm.mechanism, &analysis(1.0, 24.0, InterfMode::None), &b.ctx, |_| true);
    assert!(r.complete(), "{:?}", r.message);
    let last = r.coords.len() - 1;
    assert!((r.coord(last, ja, 0).unwrap() - 360.0).abs() < 1e-6);
    assert!((r.coord(last, jb, 0).unwrap() + 180.0).abs() < 1e-6, "driven gear {}", r.coord(last, jb, 0).unwrap());
}

#[test]
fn eccentric_cam_lifts_the_follower() {
    let (rad, ecc, roller) = (30.0, 10.0, 5.0);
    let mut asm = AssemblyData::new("CAM");
    asm.add_part(plate("CAM", Sketch::circle(rad, ecc, 0.0), 5.0), None);
    asm.add_part(plate("FOLLOWER", Sketch::rect(10.0, 60.0, 0.0, 30.0), 5.0), None);
    asm.components.push(Component::new(100, "CAM", Placement::default()));
    // roller centre on the +Y side of the cam, the follower moving along Y
    let y0 = ((rad + roller) * (rad + roller) - ecc * ecc).sqrt();
    asm.components.push(Component::new(101, "FOLLOWER", Placement::translation(V3::new(0.0, y0, 0.0))));
    asm.next_id = 102;
    let jc = add_joint(&mut asm, JointKind::Pin, GROUND, 100, z_axis(V2::ZERO));
    let jf = add_joint(&mut asm, JointKind::Slider, GROUND, 101, JFrame::from_axis(V3::new(0.0, y0, 0.0), V3::Y));
    let id = asm.mechanism.new_id();
    asm.mechanism.cams.push(CamPair {
        id,
        name: "Kurvenpaar_1".into(),
        cam: 100,
        frame: JFrame { o: V3::ZERO, z: V3::Z, x: V3::X },
        profile: CamProfile::Eccentric { radius: rad, offset: ecc },
        follower: 101,
        point: V3::ZERO,
        roller,
        enabled: true,
    });
    spin_motor(&mut asm.mechanism, jc, 360.0);
    let b = build(asm);
    let r = run(&b.asm.mechanism, &analysis(1.0, 36.0, InterfMode::None), &b.ctx, |_| true);
    assert!(r.complete(), "{:?}", r.message);
    for (f, t) in r.times.iter().enumerate() {
        // disc centre turns with the cam; the roller centre stays R + roller from it on x = 0
        let th = 2.0 * std::f64::consts::PI * t;
        let (cx, cy) = (ecc * th.cos(), ecc * th.sin());
        let y = cy + ((rad + roller) * (rad + roller) - cx * cx).sqrt();
        let fy = r.pose(f, 101).unwrap().pos.y;
        assert!((fy - y).abs() < 1e-4, "follower at t={}: {} vs {}", t, fy, y);
    }
    let _ = jf;
    // the profile radius is the polar distance to the disc outline
    let p = CamProfile::Eccentric { radius: rad, offset: ecc };
    assert!((p.radius(0.0) - 40.0).abs() < 1e-12 && (p.radius(std::f64::consts::PI) - 20.0).abs() < 1e-12);
    // the same outline measured from the part's geometry
    let cam = b.ctx.parts["CAM"].clone();
    let radii = profile_from_part(&cam.polys, &JFrame { o: V3::new(0.0, 0.0, 2.5), z: V3::Z, x: V3::X }, 72);
    let pp = CamProfile::Polar { radii };
    for k in 0..12 {
        let a = k as f64 * 0.5;
        assert!((pp.radius(a) - p.radius(a)).abs() < 0.3, "outline radius at {}: {} vs {}", a, pp.radius(a), p.radius(a));
    }
}

#[test]
fn mechanism_is_saved_with_the_assembly() {
    let (mut asm, j) = four_bar();
    spin_motor(&mut asm.mechanism, j[0], 120.0);
    asm.mechanism.analyses.push(analysis(1.0, 10.0, InterfMode::Unconnected));
    asm.mechanism.measures.push(Measure { name: "Koppelpunkt".into(), kind: MeasureKind::Point { comp: 101, p: V3::new(60.0, 0.0, 0.0), axis: Component3::Magnitude }, quantity: Quantity::Velocity });
    let b = build(asm);
    let mut asm = b.asm.clone();
    let r = run(&asm.mechanism, &asm.mechanism.analyses[0].clone(), &b.ctx, |_| true);
    asm.mechanism.set_result(r);
    let text = serde_json::to_string_pretty(&asm).unwrap();
    let back: AssemblyData = serde_json::from_str(&text).unwrap();
    assert_eq!(back, asm);
    assert_eq!(back.mechanism.result("Analyse1").unwrap().times.len(), 11);
    // an assembly without a mechanism writes no mechanism block (older files stay as they were)
    let plain = serde_json::to_string(&AssemblyData::new("X")).unwrap();
    assert!(!plain.contains("mechanism"));
    // moving bodies keep the mechanism's placement through a regeneration
    let mut moved = back.clone();
    moved.components[1].placement = moved.components[1].placement.moved(V3::new(0.0, 0.0, 1.0));
    moved.components[1].constraints.push(AsmConstraint::new(AsmCType::Default));
    let res = regen(&moved, &mut PartCache::default(), &RegenOpts::default());
    assert_eq!(res.placements[&101], moved.components[1].placement);
}
