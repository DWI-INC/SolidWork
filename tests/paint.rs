use freo::slicer::config::{PaintKind, PaintMark, Process};
use freo::slicer::poly::Shapes;
use freo::slicer::support;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Shapes {
    vec![vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]]]
}

/// A post 10 × 10 mm, 4 mm high, with a 30 mm wide table on top: 10 mm overhang each side.
fn table() -> (Vec<Shapes>, Vec<f64>) {
    let mut s = vec![];
    for i in 0..40 {
        s.push(if i < 20 { rect(10.0, 10.0, 20.0, 20.0) } else { rect(0.0, 10.0, 30.0, 20.0) });
    }
    (s, vec![0.2; 40])
}

fn supported(q: &Process) -> f64 {
    let (s, h) = table();
    let sup = support::generate(&s, &h, q, 0.45);
    sup.base.iter().chain(sup.interface.iter()).map(|l| freo::slicer::poly::area(l)).sum()
}

#[test]
fn painted_support_works_with_support_off() {
    let mut q = Process::default();
    q.support = false;
    assert_eq!(supported(&q), 0.0);
    // under the left wing only
    q.paint.push(PaintMark { kind: PaintKind::Support, at: [4.0, 15.0, 4.0], r: 4.0 });
    let left = supported(&q);
    assert!(left > 0.0);
    q.paint.push(PaintMark { kind: PaintKind::Support, at: [26.0, 15.0, 4.0], r: 4.0 });
    assert!(supported(&q) > left * 1.5);
}

#[test]
fn blocked_support_leaves_the_wing_free() {
    let mut q = Process::default();
    q.support = true;
    q.support_build_plate_only = false;
    let all = supported(&q);
    assert!(all > 0.0);
    q.paint.push(PaintMark { kind: PaintKind::Block, at: [5.0, 15.0, 4.0], r: 8.0 });
    let less = supported(&q);
    assert!(less < all * 0.8, "{} {}", less, all);
}

#[test]
fn disc_shrinks_away_from_the_centre() {
    let m = PaintMark { kind: PaintKind::Seam, at: [0.0, 0.0, 5.0], r: 2.0 };
    assert!((m.disc(5.0).unwrap().1 - 2.0).abs() < 1e-9);
    assert!(m.disc(6.0).unwrap().1 < 2.0);
    assert!(m.disc(7.5).is_none());
}
