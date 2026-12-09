//! Schweißen: fillet bead volume against a-dimension and length, intermittent seams, butt
//! weld edge preparation, spot and plug welds, ISO 2553 symbol texts, the weld table totals
//! and saving the seams with the assembly.

use freo::kernel::csg::signed_volume;
use freo::kernel::math::*;
use freo::kernel::topology::{EdgeRef, FaceRef};
use freo::model::assembly::*;
use freo::model::features::*;
use freo::model::regen;
use freo::model::weld::*;
use freo::sketch::sketch::Sketch;

fn block(name: &str, x: f64, y: f64, z: f64) -> ModelData {
    let mut m = ModelData::new_part(name);
    let FeatureKind::Extrude(mut e) = FeatureKind::new_extrude() else { unreachable!() };
    e.plane = Some(PlaneRef::Datum(TOP_ID));
    e.sketch = Sketch::rect(x, z, 0.0, 0.0);
    e.depth = Dim::v(y);
    m.features.push(Feature { id: 10, name: "Profil 1".into(), suppressed: false, hidden: false, kind: FeatureKind::Extrude(e) });
    m.next_id = 20;
    m
}

fn fixed(id: u64, part: &str, pos: V3) -> Component {
    let mut c = Component::new(id, part, Placement::translation(pos));
    c.constraints.push(AsmConstraint::new(AsmCType::Fix));
    c
}

/// Local edge of a part between faces with normals n1 and n2, nearest `near`.
fn edge(m: &ModelData, n1: V3, n2: V3, near: V3) -> EdgeRef {
    let r = regen::run(m);
    let t = &r.topo;
    let i = (0..t.chains.len())
        .filter(|&i| {
            let k = t.chains[i].points.len() / 2;
            let (a, b) = (t.chains[i].n_a[k], t.chains[i].n_b[k]);
            (a.dot(n1) > 0.99 && b.dot(n2) > 0.99) || (a.dot(n2) > 0.99 && b.dot(n1) > 0.99)
        })
        .min_by(|&a, &b| t.chains[a].distance_to(near).partial_cmp(&t.chains[b].distance_to(near)).unwrap())
        .unwrap();
    t.edge_ref(i)
}

fn face(m: &ModelData, n: V3) -> FaceRef {
    let r = regen::run(m);
    let t = &r.topo;
    t.face_ref((0..t.faces.len()).find(|&f| t.faces[f].planar && t.faces[f].normal.dot(n) > 0.999).unwrap())
}

/// A 300 x 12 x 200 plate with a 200 x 100 x 10 web standing on it (T-joint along X, 200 long).
fn tee() -> (AssemblyData, ModelData) {
    let plate = block("PLATTE", 300.0, 12.0, 200.0);
    let web = block("STEG", 200.0, 100.0, 10.0);
    let mut asm = AssemblyData::new("T");
    asm.add_part(plate, None);
    asm.add_part(web.clone(), None);
    asm.components.push(fixed(100, "PLATTE", V3::ZERO));
    asm.components.push(fixed(101, "STEG", V3::new(0.0, 12.0, 0.0)));
    asm.next_id = 102;
    (asm, web)
}

fn fillet(web: &ModelData, a: f64) -> Weld {
    let mut w = Weld::new(1, WeldType::Fillet);
    w.size = a;
    w.refs.push(WeldRef::Edge { comp: 101, edge: edge(web, -V3::Y, V3::Z, V3::new(0.0, 0.0, 5.0)) });
    w
}

fn solve(asm: &AssemblyData) -> AsmResult {
    freo::model::assembly::regen(asm, &mut PartCache::default(), &RegenOpts::default())
}

fn bead_volume(g: &WeldGeom) -> f64 {
    g.beads.iter().map(|b| signed_volume(b)).sum()
}

#[test]
fn fillet_volume_follows_a_squared_times_length() {
    let (asm, web) = tee();
    let res = solve(&asm);
    let ctx = Ctx::of(&asm, &res);
    for a in [3.0, 5.0, 7.0] {
        let w = fillet(&web, a);
        let g = geometry(&w, &ctx).unwrap();
        assert_eq!(g.seams.len(), 1);
        assert_eq!(g.seams[0].partner, Some(100), "the web stands on the plate");
        assert!((g.length - 200.0).abs() < 1e-6, "length {}", g.length);
        // a 90° fillet: legs z = a·√2, cross-section a²
        let want = a * a * 200.0;
        assert!((g.volume - want).abs() < 1e-6 * want, "a {}: table volume {} vs {}", a, g.volume, want);
        let mesh = bead_volume(&g);
        assert!((mesh - want).abs() < 1e-3 * want, "a {}: bead solid {} vs {}", a, mesh, want);
        // the bead lies outside both parts: in the corner in front of the web, on the plate
        let b = freo::kernel::csg::bbox(&g.beads[0]);
        assert!(b.min.y >= 12.0 - 1e-6 && b.max.y <= 12.0 + a * 2f64.sqrt() + 1e-6, "{:?}", b);
        assert!(b.min.z >= 5.0 - 1e-6 && b.max.z <= 5.0 + a * 2f64.sqrt() + 1e-6, "{:?}", b);
    }
    // leg length instead of throat: a = z / √2
    let mut w = fillet(&web, 6.0);
    w.leg = true;
    let g = geometry(&w, &ctx).unwrap();
    assert!((g.volume - 18.0 * 200.0).abs() < 1e-6, "{}", g.volume);
    // a shorter seam from the start of the edge
    let mut w = fillet(&web, 4.0);
    w.length = 120.0;
    let g = geometry(&w, &ctx).unwrap();
    assert!((g.length - 120.0).abs() < 1e-6);
    assert!((bead_volume(&g) - 16.0 * 120.0).abs() < 1.0);
    // both sides: the far edge of the web as well
    let mut w = fillet(&web, 4.0);
    w.both_sides = true;
    let g = geometry(&w, &ctx).unwrap();
    assert_eq!(g.seams.len(), 2);
    assert!((g.volume - 2.0 * 16.0 * 200.0).abs() < 1e-6);
    let zs: Vec<f64> = g.beads.iter().map(|b| freo::kernel::csg::bbox(b).center().z).collect();
    assert!(zs.iter().any(|z| *z > 5.0) && zs.iter().any(|z| *z < -5.0), "{:?}", zs);
}

#[test]
fn face_pair_gives_the_same_fillet() {
    let (asm, web) = tee();
    let res = solve(&asm);
    let ctx = Ctx::of(&asm, &res);
    let plate = asm.part("PLATTE").unwrap().data.clone();
    let mut w = Weld::new(1, WeldType::Fillet);
    w.size = 5.0;
    w.refs.push(WeldRef::Faces { a: 101, fa: face(&web, V3::Z), b: 100, fb: face(&plate, V3::Y) });
    let g = geometry(&w, &ctx).unwrap();
    assert!((g.length - 200.0).abs() < 1e-6, "{}", g.length);
    assert!((bead_volume(&g) - 25.0 * 200.0).abs() < 1.0);
}

#[test]
fn intermittent_fillet() {
    let (asm, web) = tee();
    let res = solve(&asm);
    let ctx = Ctx::of(&asm, &res);
    let mut w = fillet(&web, 4.0);
    w.intermittent = Some((40.0, 80.0));
    // 200 long: segments start at 0, 80, 160 (the last one 40 long fits exactly)
    assert_eq!(intermittent_count(200.0, 40.0, 80.0), 3);
    assert_eq!(pieces(&w, 200.0, false), vec![(0.0, 40.0), (80.0, 120.0), (160.0, 200.0)]);
    let g = geometry(&w, &ctx).unwrap();
    assert_eq!(g.count, 3);
    assert_eq!(g.beads.len(), 3);
    assert!((g.length - 120.0).abs() < 1e-6);
    assert!((g.volume - 16.0 * 120.0).abs() < 1e-6);
    assert!((bead_volume(&g) - 16.0 * 120.0).abs() < 0.5);
    let sym = IsoSymbol::of(&w, 200.0, g.count);
    assert_eq!(sym.length, "3×40 (40)");
    // a pitch that does not divide the length: only whole segments
    assert_eq!(intermittent_count(190.0, 50.0, 100.0), 2);
    assert_eq!(intermittent_count(149.0, 50.0, 100.0), 1);
    w.intermittent = Some((50.0, 100.0));
    w.length = 190.0;
    let g = geometry(&w, &ctx).unwrap();
    assert_eq!(g.count, 2);
    assert!((g.length - 100.0).abs() < 1e-6);
}

#[test]
fn iso_2553_symbol_text() {
    let mut w = Weld::new(1, WeldType::Fillet);
    w.size = 5.0;
    assert_eq!(IsoSymbol::of(&w, 200.0, 1).text(), "a5 ◺ 200 < 135");
    w.leg = true;
    w.size = 7.5;
    w.both_sides = true;
    assert_eq!(IsoSymbol::of(&w, 200.0, 1).text(), "z7,5 ◺◺ 200 < 135");
    let mut w = Weld::new(2, WeldType::Fillet);
    w.size = 4.0;
    w.intermittent = Some((50.0, 80.0));
    w.all_around = true;
    w.field = true;
    w.process = 111;
    assert_eq!(IsoSymbol::of(&w, 400.0, 5).text(), "◯ ⚑ a4 ◺ 5×50 (30) < 111");
    let mut w = Weld::new(3, WeldType::Groove);
    for (g, txt) in [(Groove::I, "‖"), (Groove::V, "V"), (Groove::Y, "Y"), (Groove::HV, "⊬")] {
        w.groove = g;
        assert_eq!(IsoSymbol::of(&w, 150.0, 1).text(), format!("{} 150 < 135", txt));
    }
    w.size = 8.0;
    w.groove = Groove::V;
    assert_eq!(IsoSymbol::of(&w, 150.0, 1).text(), "s8 V 150 < 135");
    let mut w = Weld::new(4, WeldType::Spot);
    w.size = 6.0;
    w.pitch = 30.0;
    assert_eq!(IsoSymbol::of(&w, 100.0, 3).text(), "d6 ○ 3 (30) < 21");
    let mut w = Weld::new(5, WeldType::Plug);
    w.size = 12.0;
    w.pitch = 50.0;
    w.process = 0;
    assert_eq!(IsoSymbol::of(&w, 100.0, 2).text(), "d12 ⊓ 2 (50)");
    // the graphic: reference line, dashed identification line, the triangle and both texts
    let mut w = Weld::new(6, WeldType::Fillet);
    w.size = 5.0;
    let prims = IsoSymbol::of(&w, 200.0, 1).prims(3.5, true);
    assert!(prims.iter().any(|p| matches!(p, SymPrim::Line(_, true))), "identification line");
    let texts: Vec<&str> = prims.iter().filter_map(|p| if let SymPrim::Text(_, t, _) = p { Some(t.as_str()) } else { None }).collect();
    assert_eq!(texts, vec!["a5", "200", "135"]);
    // both sides: symbols mirrored on both sides, no identification line
    w.both_sides = true;
    let prims = IsoSymbol::of(&w, 200.0, 1).prims(3.5, false);
    assert!(!prims.iter().any(|p| matches!(p, SymPrim::Line(_, true))));
    let below = prims.iter().any(|p| matches!(p, SymPrim::Line(pts, false) if pts.iter().any(|q| q.y < -1.0)));
    assert!(below, "the other-side symbol hangs below the reference line");
}

#[test]
fn v_groove_preparation_cuts_both_plates() {
    let blech = block("BLECH", 150.0, 10.0, 120.0);
    let mut asm = AssemblyData::new("STOSS");
    asm.add_part(blech.clone(), None);
    asm.components.push(fixed(100, "BLECH", V3::ZERO));
    asm.components.push(fixed(101, "BLECH", V3::new(150.0, 0.0, 0.0)));
    asm.next_id = 102;
    let mut w = Weld::new(1, WeldType::Groove);
    w.groove = Groove::V;
    w.angle = 60.0;
    w.gap = 2.0;
    w.refs.push(WeldRef::Edge { comp: 100, edge: edge(&blech, V3::Y, V3::X, V3::new(75.0, 10.0, 0.0)) });
    asm.welds.welds.push(w.clone());
    let res = solve(&asm);
    let ctx = Ctx::of(&asm, &res);
    let g = geometry(&w, &ctx).unwrap();
    assert_eq!(g.seams[0].partner, Some(101));
    assert!((g.seams[0].thick - 10.0).abs() < 1e-3, "plate thickness {}", g.seams[0].thick);
    assert!((g.length - 120.0).abs() < 1e-6);
    // groove area: (b + top width) / 2 · s, top width b + 2 s tan 30°
    let tn = 30f64.to_radians().tan();
    let groove = (2.0 + 2.0 + 20.0 * tn) / 2.0 * 10.0;
    assert!(g.volume > groove * 120.0, "the bead fills the groove and its cap");
    let prepared = prepared_parts(&asm.welds, &ctx);
    assert_eq!(prepared.len(), 2, "both plates are bevelled");
    let full = 150.0 * 10.0 * 120.0;
    for id in [100, 101] {
        let v = signed_volume(&prepared[&id].polys);
        let removed = full - v;
        let want = groove / 2.0 * 120.0;
        assert!((removed - want).abs() < 0.02 * want, "comp {}: removed {} vs {}", id, removed, want);
    }
    // in the assembly display the cut plates and the bead show up
    let shown = freo::model::weld::regen(&asm, &mut PartCache::default(), &RegenOpts::default());
    assert_eq!(shown.body_colors.len(), 3, "two plates and one bead body");
    assert!(shown.messages.is_empty(), "{:?}", shown.messages);
    // HV: only the picked plate is bevelled when there is no gap
    let mut hv = w.clone();
    hv.groove = Groove::HV;
    hv.angle = 45.0;
    hv.gap = 0.0;
    asm.welds.welds = vec![hv];
    let res = solve(&asm);
    let prepared = prepared_parts(&asm.welds, &Ctx::of(&asm, &res));
    assert_eq!(prepared.keys().copied().collect::<Vec<_>>(), vec![100]);
    let removed = full - signed_volume(&prepared[&100].polys);
    assert!((removed - 0.5 * 10.0 * 10.0 * 120.0).abs() < 0.02 * 6000.0, "{}", removed);
}

#[test]
fn spot_and_plug_welds_on_a_lap_joint() {
    let lower = block("UNTEN", 200.0, 5.0, 100.0);
    let upper = block("OBEN", 120.0, 3.0, 60.0);
    let mut asm = AssemblyData::new("UEBERLAPP");
    asm.add_part(lower.clone(), None);
    asm.add_part(upper.clone(), None);
    asm.components.push(fixed(100, "UNTEN", V3::ZERO));
    asm.components.push(fixed(101, "OBEN", V3::new(0.0, 5.0, 0.0)));
    asm.next_id = 102;
    let res = solve(&asm);
    let ctx = Ctx::of(&asm, &res);
    let mut s = Weld::new(1, WeldType::Spot);
    s.size = 6.0;
    s.pitch = 25.0;
    s.refs.push(WeldRef::Faces { a: 101, fa: face(&upper, -V3::Y), b: 100, fb: face(&lower, V3::Y) });
    let g = geometry(&s, &ctx).unwrap();
    // the overlap is 120 long: four spots 25 apart, centred
    assert_eq!(g.count, 4);
    assert_eq!(spot_positions(120.0, 25.0), vec![22.5, 47.5, 72.5, 97.5]);
    assert_eq!(g.volume, 0.0, "resistance spot welds need no filler");
    // along an edge: one diameter in from the edge of the upper sheet
    let mut e = s.clone();
    e.refs = vec![WeldRef::Edge { comp: 101, edge: edge(&upper, -V3::Y, V3::Z, V3::new(0.0, 0.0, 30.0)) }];
    let g = geometry(&e, &ctx).unwrap();
    assert_eq!(g.count, 4);
    let c = freo::kernel::csg::bbox(&g.beads[0]).center();
    assert!((c.z - 24.0).abs() < 0.2, "spot centre z {}", c.z);
    let mut p = Weld::new(2, WeldType::Plug);
    p.size = 10.0;
    p.pitch = 50.0;
    p.refs = s.refs.clone();
    let g = geometry(&p, &ctx).unwrap();
    assert_eq!(g.count, 2);
    let want = 2.0 * std::f64::consts::PI * 25.0 * 3.0;
    assert!((g.volume - want).abs() < 1e-6, "plug volume {}", g.volume);
    asm.welds.welds = vec![p];
    let res = solve(&asm);
    let prep = prepared_parts(&asm.welds, &Ctx::of(&asm, &res));
    let removed = 120.0 * 3.0 * 60.0 - signed_volume(&prep[&101].polys);
    assert!((removed - want).abs() < 0.03 * want, "holes {} vs {}", removed, want);
}

#[test]
fn weld_table_totals() {
    let (mut asm, web) = tee();
    let mut a = fillet(&web, 5.0);
    a.name = "Naht A".into();
    let mut b = fillet(&web, 4.0);
    b.id = 2;
    b.name = "Naht B".into();
    b.intermittent = Some((40.0, 80.0));
    b.refs = vec![WeldRef::Edge { comp: 101, edge: edge(&web, -V3::Y, -V3::Z, V3::new(0.0, 0.0, -5.0)) }];
    let mut c = fillet(&web, 3.0);
    c.id = 3;
    c.suppressed = true;
    asm.welds.welds = vec![a, b, c];
    let res = solve(&asm);
    let ctx = Ctx::of(&asm, &res);
    let t = table(&asm.welds, &ctx);
    assert_eq!(t.rows.len(), 2, "suppressed seams are left out");
    assert!(t.rows.iter().all(|r| r.error.is_none()));
    assert!((t.rows[0].length - 200.0).abs() < 1e-6);
    assert!((t.rows[1].length - 120.0).abs() < 1e-6);
    assert_eq!(t.rows[1].count, 3);
    let rho = FILLERS[0].1;
    assert!((t.rows[0].mass - 25.0 * 200.0 * rho).abs() < 1e-9);
    assert!((t.length - 320.0).abs() < 1e-6);
    assert!((t.volume - (5000.0 + 1920.0)).abs() < 1e-6);
    assert!((t.mass - t.rows.iter().map(|r| r.mass).sum::<f64>()).abs() < 1e-12);
    assert!((t.mass - 6920.0 * rho).abs() < 1e-9);
    assert_eq!(t.count, 4);
    assert_eq!(t.rows[0].symbol, "a5 ◺ 200 < 135");
    // another filler metal changes the masses only
    asm.welds.filler = 2;
    let t2 = table(&asm.welds, &Ctx::of(&asm, &res));
    assert!((t2.mass - 6920.0 * FILLERS[2].1).abs() < 1e-9);
    assert_eq!(t2.length, t.length);
    let csv = table_csv("T", &asm.welds, &t);
    assert!(csv.lines().last().unwrap().starts_with(";Summe;"), "{}", csv);
    assert!(csv.contains("Naht B;Kehlnaht;a4 ◺ 3×40 (40) < 135;135;120.0;3"));
    // a seam whose edge is gone is listed with its error
    asm.welds.welds[0].refs = vec![WeldRef::Edge { comp: 101, edge: EdgeRef { a: V3::splat(900.0), m: V3::splat(900.0), b: V3::splat(900.0), n1: V3::new(0.6, 0.8, 0.0), n2: V3::new(0.0, 0.6, 0.8), closed: false } }];
    let t3 = table(&asm.welds, &Ctx::of(&asm, &res));
    assert!(t3.rows[0].error.is_some());
    assert!((t3.length - 120.0).abs() < 1e-6);
}

#[test]
fn all_around_fillet_follows_the_contact_outline() {
    let plate = block("PLATTE", 200.0, 10.0, 200.0);
    let post = block("PFOSTEN", 20.0, 60.0, 30.0);
    let mut asm = AssemblyData::new("PFOSTEN");
    asm.add_part(plate, None);
    asm.add_part(post.clone(), None);
    asm.components.push(fixed(100, "PLATTE", V3::ZERO));
    asm.components.push(fixed(101, "PFOSTEN", V3::new(0.0, 10.0, 0.0)));
    let mut w = Weld::new(1, WeldType::Fillet);
    w.size = 3.0;
    w.all_around = true;
    w.refs.push(WeldRef::Edge { comp: 101, edge: edge(&post, -V3::Y, V3::X, V3::new(10.0, 0.0, 0.0)) });
    let res = solve(&asm);
    let g = geometry(&w, &Ctx::of(&asm, &res)).unwrap();
    assert_eq!(g.seams.len(), 4);
    assert!((g.length - 100.0).abs() < 1e-6, "{}", g.length);
    assert_eq!(IsoSymbol::of(&w, g.length, g.count).text(), "◯ a3 ◺ 100 < 135");
}

#[test]
fn seams_are_saved_with_the_assembly() {
    let (mut asm, web) = tee();
    let mut w = fillet(&web, 5.0);
    w.intermittent = Some((40.0, 80.0));
    w.field = true;
    asm.welds.welds.push(w);
    asm.welds.filler = 1;
    let json = serde_json::to_string(&asm).unwrap();
    let back: AssemblyData = serde_json::from_str(&json).unwrap();
    assert_eq!(back.welds, asm.welds);
    // assemblies saved before welding existed still open
    let (plain, _) = tee();
    let json = serde_json::to_string(&plain).unwrap();
    assert!(!json.contains("\"welds\":{"), "no weld data is written for assemblies without seams");
    let back: AssemblyData = serde_json::from_str(&json).unwrap();
    assert!(back.welds.is_empty());
}

#[test]
fn demo_frame_resolves_every_seam() {
    let asm = freo::app::weld::demo_assembly();
    let res = freo::model::weld::regen(&asm, &mut PartCache::default(), &RegenOpts::default());
    assert!(res.messages.is_empty(), "{:?}", res.messages);
    let t = table(&asm.welds, &Ctx::of(&asm, &res));
    assert_eq!(t.rows.len(), 6);
    for r in &t.rows {
        assert!(r.error.is_none(), "{}: {:?}", r.name, r.error);
        assert!(r.count > 0, "{}", r.name);
    }
    // one body per component plus one per seam
    assert_eq!(res.body_colors.len(), asm.components.len() + 6);
    assert!(t.mass > 0.0);
}

