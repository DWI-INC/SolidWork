//! Where three rounded edges meet in a vertex, the corner must be one smooth patch that joins
//! the three rounds tangentially: a sphere octant for equal radii, a smooth setback blend for
//! unequal ones, both watertight and without seam lines or spikes.

use freo::kernel::math::*;
use freo::mcp::Session;
use freo::model::features::{Dim, FeatureKind, RoundSet};
use serde_json::{json, Value};

fn call(s: &mut Session, tool: &str, args: Value) -> Value {
    let out = s.call(tool, args.as_object().unwrap()).unwrap_or_else(|e| panic!("{}: {}", tool, e));
    out.value
}

const A: f64 = 60.0;
const B: f64 = 40.0;
const C: f64 = 30.0;

/// 60 x 40 x 30 block (x ±30, y ±20, z 0..30).
fn block() -> Session {
    let mut s = Session::new();
    call(&mut s, "new_part", json!({}));
    call(&mut s, "add_extrude", json!({ "plane": "FRONT", "shapes": [{ "type": "rect", "width": A, "height": B }], "depth": C }));
    s
}

fn volume(s: &mut Session) -> f64 {
    call(s, "mass_properties", json!({}))["volume_mm3"].as_f64().unwrap()
}

/// Every mesh edge is shared by exactly two polygons (closed, manifold), and no edge is drawn
/// inside the region `inside` (no seam lines across the corner patch).
fn check_mesh(s: &Session, inside: &dyn Fn(V3) -> bool) {
    let t = &s.result.topo;
    let mut count: std::collections::HashMap<(usize, usize), usize> = Default::default();
    for p in &t.polys {
        for i in 0..p.len() {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            if a != b {
                *count.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
    }
    let open: Vec<_> = count.iter().filter(|(_, &n)| n != 2).map(|(k, n)| (t.positions[k.0], t.positions[k.1], *n)).collect();
    assert!(open.is_empty(), "mesh not closed: {} bad edges, e.g. {:?}", open.len(), &open[..open.len().min(4)]);
    let drawn: Vec<_> = t.draw_edges.iter().filter(|&&(a, b)| inside((t.positions[a] + t.positions[b]) * 0.5)).map(|&(a, b)| (t.positions[a], t.positions[b])).collect();
    assert!(drawn.is_empty(), "{} edges drawn across the corner patch, e.g. {:?}", drawn.len(), &drawn[..drawn.len().min(4)]);
}

/// Points within `r` of all three faces at a corner of the block.
fn in_corner(p: V3, r: f64) -> bool {
    let e = 1e-6;
    A / 2.0 - p.x.abs() < r - e && B / 2.0 - p.y.abs() < r - e && p.z.min(C - p.z) < r - e
}

/// Exact volume of the block with all edges rounded by r: the Minkowski sum of the inner block
/// with a ball. The mesh is a polygon approximation, so the result runs slightly below.
fn analytic(r: f64) -> f64 {
    let (a, b, c) = (A - 2.0 * r, B - 2.0 * r, C - 2.0 * r);
    a * b * c + 2.0 * r * (a * b + b * c + a * c) + std::f64::consts::PI * r * r * (a + b + c) + 4.0 / 3.0 * std::f64::consts::PI * r.powi(3)
}

#[test]
fn equal_radii_make_a_sphere_corner() {
    let r = 5.0;
    let mut s = block();
    call(&mut s, "add_round", json!({ "edges": "all", "radius": r }));
    let v = volume(&mut s);
    let want = analytic(r);
    assert!((v - want).abs() / want < 1e-3, "volume {} vs analytic {}", v, want);
    // the shading of the corner is the sphere's: every vertex in a corner region lies on the
    // sphere of radius r about the corner's centre, with the sphere's normal
    let t = &s.result.topo;
    let mut seen = 0;
    for (pi, poly) in t.polys.iter().enumerate() {
        for (k, &vi) in poly.iter().enumerate() {
            let p = t.positions[vi];
            if !in_corner(p, r) {
                continue;
            }
            let c = V3::new(p.x.signum() * (A / 2.0 - r), p.y.signum() * (B / 2.0 - r), if p.z < C / 2.0 { r } else { C - r });
            assert!(((p - c).length() - r).abs() < 1e-6 * r, "corner point {:?} is {} from the centre, not {}", p, (p - c).length(), r);
            let n = safe_norm(t.vnormals[pi][k], V3::Z);
            assert!(n.dot(safe_norm(p - c, V3::Z)) > 0.9999, "corner normal {:?} at {:?} is not the sphere's", n, p);
            seen += 1;
        }
    }
    assert!(seen > 8 * 100, "only {} corner vertices", seen);
    check_mesh(&s, &|p| in_corner(p, r * 0.98));
    // Kugelecke makes the same corner
    let mut s2 = block();
    call(&mut s2, "add_round", json!({ "edges": "all", "radius": r, "corner_transition": "sphere" }));
    assert!((volume(&mut s2) - v).abs() < 1e-6 * v);
}

#[test]
fn one_corner_three_edges() {
    let r = 6.0;
    let mut s = block();
    // the three edges at the corner (+30, +20, 30)
    let t = &s.result.topo;
    let corner = V3::new(30.0, 20.0, 30.0);
    let edges: Vec<usize> = (0..t.chains.len()).filter(|&i| [t.chains[i].points[0], *t.chains[i].points.last().unwrap()].iter().any(|p| (*p - corner).length() < 1e-6)).collect();
    assert_eq!(edges.len(), 3);
    call(&mut s, "add_round", json!({ "edges": edges, "radius": r }));
    let v = volume(&mut s);
    // block minus three quarter-round strips minus the corner: (r² - πr²/4) per mm of edge,
    // the strips counted from the corner sphere's border, plus the octant's own deficit
    let strip = r * r - std::f64::consts::PI * r * r / 4.0;
    let cube_minus_octant = r.powi(3) - std::f64::consts::PI * r.powi(3) / 6.0;
    let want = A * B * C - strip * ((A - r) + (B - r) + (C - r)) - cube_minus_octant;
    assert!((v - want).abs() / want < 2e-4, "volume {} vs {}", v, want);
    check_mesh(&s, &|p| (corner - p).x < r * 0.98 && (corner - p).y < r * 0.98 && (corner - p).z < r * 0.98);
}

#[test]
fn unequal_radii_blend_smoothly() {
    // vertical (Z) edges R8, all others R4
    let mut s = block();
    call(&mut s, "add_round", json!({ "edges": { "direction": "Z" }, "radius": 8 }));
    let id = s.data.features.last().unwrap().id;
    let others: Vec<usize> = {
        let t = &s.result.topo;
        (0..t.chains.len()).filter(|&i| t.chains[i].is_straight() && (t.chains[i].points[0].z - t.chains[i].points.last().unwrap().z).abs() < 1e-6).collect()
    };
    assert_eq!(others.len(), 8);
    // both sets in the one round feature: the corners see R8, R4, R4
    let refs: Vec<_> = others.iter().map(|&i| s.result.topo.edge_ref(i)).collect();
    call(&mut s, "delete_features", json!({ "features": [id] }));
    call(&mut s, "add_round", json!({ "edges": { "direction": "Z" }, "radius": 8 }));
    let f = s.data.features.last_mut().unwrap();
    let FeatureKind::Round(d) = &mut f.kind else { panic!() };
    let mut set = RoundSet::new(4.0);
    set.radius = Dim::v(4.0);
    set.edges = refs;
    d.sets.push(set);
    call(&mut s, "regenerate", json!({}));
    assert!(s.result.errors.is_empty(), "{:?}", s.result.errors);
    let v = volume(&mut s);
    // between the block with all edges at R4 and all at R8
    assert!(v < analytic(4.0) && v > analytic(8.0), "volume {} not between {} and {}", v, analytic(8.0), analytic(4.0));
    check_mesh(&s, &|p| in_corner(p, 3.5));
    // the blend joins the rounds without a crease: shading normals agree across every seam
    // between two surfaces near the corners
    let t = &s.result.topo;
    let mut at: std::collections::HashMap<usize, Vec<V3>> = Default::default();
    for (pi, poly) in t.polys.iter().enumerate() {
        for (k, &vi) in poly.iter().enumerate() {
            if in_corner(t.positions[vi], 8.0) {
                at.entry(vi).or_default().push(safe_norm(t.vnormals[pi][k], V3::Z));
            }
        }
    }
    let mut worst: f64 = 0.0;
    for list in at.values() {
        for a in list {
            for b in list {
                worst = worst.max(a.dot(*b).clamp(-1.0, 1.0).acos().to_degrees());
            }
        }
    }
    assert!(worst < 3.0, "shading jumps by {:.1}° at a corner vertex", worst);
}

#[test]
fn concave_corner_is_a_sphere_too() {
    // a pocket 30 x 20, 15 deep from the top; round its eight inner edges (all concave)
    let r = 4.0;
    let mut s = block();
    call(&mut s, "add_extrude", json!({ "plane": "+Z", "shapes": [{ "type": "rect", "width": 30, "height": 20 }], "depth": 15, "remove": true }));
    let t = &s.result.topo;
    let edges: Vec<usize> = (0..t.chains.len()).filter(|&i| !t.chains[i].convex).collect();
    assert_eq!(edges.len(), 8, "pocket edges");
    let before = volume(&mut s);
    call(&mut s, "add_round", json!({ "edges": edges, "radius": r }));
    let added = volume(&mut s) - before;
    // every point of the corner patches lies on the sphere about the corner's centre
    let t = &s.result.topo;
    let centres: Vec<V3> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().map(|&(sx, sy)| V3::new(sx * (15.0 - r), sy * (10.0 - r), 15.0 + r)).collect();
    let mut seen = 0;
    for &p in &t.positions {
        for c in &centres {
            let d = p - *c;
            if d.x * c.x.signum() > 1e-6 && d.y * c.y.signum() > 1e-6 && d.z < -1e-6 && d.length() < r * 1.5 {
                assert!((d.length() - r).abs() < 1e-6 * r, "concave corner point {:?} is {} from the centre", p, d.length());
                seen += 1;
            }
        }
    }
    assert!(seen >= 4 * 80, "only {} concave corner vertices", seen);
    assert!(added > 0.0);
    check_mesh(&s, &|p| centres.iter().any(|c| {
        let d = p - *c;
        d.x * c.x.signum() > 0.02 * r && d.y * c.y.signum() > 0.02 * r && d.z < -0.02 * r && d.length() < 1.5 * r
    }));
}

#[test]
#[ignore]
fn pictures() {
    let dir = std::env::var("FREO_CORNER_DIR").unwrap_or_else(|_| "/tmp".into());
    let mut s = block();
    call(&mut s, "add_round", json!({ "edges": "all", "radius": 5 }));
    call(&mut s, "render_png", json!({ "path": format!("{}/box_all.png", dir) }));
}
