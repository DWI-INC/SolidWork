use freo::app::print3d::PlateItem;
use freo::app::App;
use freo::slicer::mesh::Mesh;

fn cube(s: f64) -> Mesh {
    let c = |i: u32| glam::DVec3::new(if i & 1 == 0 { 0.0 } else { s }, if i & 2 == 0 { 0.0 } else { s }, if i & 4 == 0 { 0.0 } else { s });
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let mut m = Mesh::default();
    m.v = (0..8).map(c).collect();
    for q in quads {
        m.t.push([q[0], q[1], q[2]]);
        m.t.push([q[0], q[2], q[3]]);
    }
    m
}

fn stl_cube(s: f32) -> Vec<u8> {
    let m = cube(s as f64);
    let mut b = vec![0u8; 80];
    b.extend_from_slice(&(m.t.len() as u32).to_le_bytes());
    for i in 0..m.t.len() {
        b.extend_from_slice(&[0u8; 12]);
        for p in m.tri(i) {
            for c in [p.x, p.y, p.z] {
                b.extend_from_slice(&(c as f32).to_le_bytes());
            }
        }
        b.extend_from_slice(&[0, 0]);
    }
    b
}

#[test]
fn binary_and_ascii_stl_read_back() {
    let m = Mesh::from_stl(&stl_cube(20.0)).unwrap();
    assert!((m.volume().abs() - 8000.0).abs() < 1.0, "{}", m.volume());
    let ascii = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid x\n";
    assert_eq!(Mesh::from_stl(ascii.as_bytes()).unwrap().t.len(), 1);
    assert!(Mesh::from_stl(b"short").is_err());
}

#[test]
fn extra_parts_are_arranged_apart_and_sliced_together() {
    let mut app = App::new(None);
    for k in 0..3 {
        app.print.plate.push(PlateItem::new(format!("W{}", k), cube(30.0)));
    }
    app.print_arrange();
    let bed = app.print.settings.printer.bed_size();
    let centres: Vec<[f64; 2]> = app.print.plate.iter().map(|i| i.placement.center.unwrap()).collect();
    for i in 0..3 {
        for j in 0..i {
            let d = ((centres[i][0] - centres[j][0]).powi(2) + (centres[i][1] - centres[j][1]).powi(2)).sqrt();
            assert!(d >= 30.0, "{:?}", centres);
        }
    }
    let mut all = Mesh::default();
    for it in &app.print.plate {
        all.append(&it.placement.apply(&it.mesh, bed));
    }
    assert!((all.volume().abs() - 3.0 * 27000.0).abs() < 10.0);
}
