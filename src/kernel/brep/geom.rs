//! Exact geometry of the boundary representation: the curves edges lie on and the surfaces
//! faces lie on, each with its parameterisation, its derivative or normal, and the inverse
//! (point → parameters) that maps edges into a face's (u, v) domain.
//!
//! Analytic types carry their defining quantities (axis, radius, half angle …), so a face knows
//! it is a cylinder of radius 5 about an axis, not a set of facets that look like one. The
//! sampled types (`Poly`, `Revolved`, `Extruded`) take the sketch's splines, ellipses and conics
//! until they get exact NURBS forms.

use crate::kernel::math::*;
use std::f64::consts::{PI, TAU};

/// A curve in space; `t` is its parameter.
#[derive(Clone, Debug, PartialEq)]
pub enum Curve {
    /// p + d·t, |d| = 1: t is the distance from p
    Line { p: V3, d: V3 },
    /// c + r·(cos t·x + sin t·y), x ⟂ y unit: t is the angle from x towards y
    Circle { c: V3, x: V3, y: V3, r: f64 },
    /// the polyline through pts; t runs 0 … n−1, one per point
    Poly { pts: Vec<V3> },
}

impl Curve {
    pub fn eval(&self, t: f64) -> V3 {
        match self {
            Curve::Line { p, d } => *p + *d * t,
            Curve::Circle { c, x, y, r } => *c + (*x * t.cos() + *y * t.sin()) * *r,
            Curve::Poly { pts } => poly_at(pts, t),
        }
    }

    /// d/dt (not normalised).
    pub fn deriv(&self, t: f64) -> V3 {
        match self {
            Curve::Line { d, .. } => *d,
            Curve::Circle { x, y, r, .. } => (*y * t.cos() - *x * t.sin()) * *r,
            Curve::Poly { pts } => {
                let n = pts.len();
                if n < 2 {
                    return V3::ZERO;
                }
                let i = (t.floor().max(0.0) as usize).min(n - 2);
                pts[i + 1] - pts[i]
            }
        }
    }

    /// The same curve moved by a rigid motion (point map, vector map).
    pub fn mapped(&self, pt: &dyn Fn(V3) -> V3, vec: &dyn Fn(V3) -> V3) -> Curve {
        match self {
            Curve::Line { p, d } => Curve::Line { p: pt(*p), d: vec(*d) },
            Curve::Circle { c, x, y, r } => Curve::Circle { c: pt(*c), x: vec(*x), y: vec(*y), r: *r },
            Curve::Poly { pts } => Curve::Poly { pts: pts.iter().map(|p| pt(*p)).collect() },
        }
    }

    /// Parameters at which a curve piece from t0 to t1 is sampled for display and booleans:
    /// lines at their ends, circles every 1/64 turn (at least `min_arc` steps), polylines at
    /// their points. Always includes t0 and t1; runs in the direction t0 → t1.
    pub fn samples(&self, t0: f64, t1: f64, opt: &TessOptions) -> Vec<f64> {
        match self {
            Curve::Line { .. } => vec![t0, t1],
            Curve::Circle { .. } => {
                let n = arc_steps(t1 - t0, opt);
                (0..=n).map(|k| if k == n { t1 } else { t0 + (t1 - t0) * k as f64 / n as f64 }).collect()
            }
            Curve::Poly { .. } => {
                let mut out = vec![t0];
                if t1 > t0 {
                    let mut k = t0.floor() + 1.0;
                    while k < t1 - 1e-9 {
                        out.push(k);
                        k += 1.0;
                    }
                } else {
                    let mut k = t0.ceil() - 1.0;
                    while k > t1 + 1e-9 {
                        out.push(k);
                        k -= 1.0;
                    }
                }
                out.push(t1);
                out
            }
        }
    }

    pub fn length(&self, t0: f64, t1: f64) -> f64 {
        match self {
            Curve::Line { .. } => (t1 - t0).abs(),
            Curve::Circle { r, .. } => (t1 - t0).abs() * r,
            Curve::Poly { .. } => {
                let s = self.samples(t0, t1, &TessOptions::default());
                s.windows(2).map(|w| (self.eval(w[1]) - self.eval(w[0])).length()).sum()
            }
        }
    }
}

/// Tessellation settings.
#[derive(Clone, Copy, Debug)]
pub struct TessOptions {
    /// largest angle a circle or periodic surface direction turns between two samples
    pub max_angle: f64,
    /// fewest steps on any arc, however short
    pub min_arc: usize,
}

impl Default for TessOptions {
    fn default() -> Self {
        TessOptions { max_angle: TAU / 64.0, min_arc: 12 }
    }
}

/// Number of steps for an arc turning `sweep` radians.
pub fn arc_steps(sweep: f64, opt: &TessOptions) -> usize {
    let a = sweep.abs();
    if a < 1e-12 {
        return 1;
    }
    (((a / opt.max_angle) - 1e-9).ceil() as usize).max(opt.min_arc)
}

fn poly_at(pts: &[V3], t: f64) -> V3 {
    let n = pts.len();
    if n == 0 {
        return V3::ZERO;
    }
    if n == 1 {
        return pts[0];
    }
    let i = (t.floor().max(0.0) as usize).min(n - 2);
    let f = (t - i as f64).clamp(0.0, 1.0);
    pts[i] + (pts[i + 1] - pts[i]) * f
}

fn poly2_at(pts: &[V2], t: f64) -> (V2, V2) {
    let n = pts.len();
    if n < 2 {
        return (pts.first().copied().unwrap_or(V2::ZERO), V2::ZERO);
    }
    let i = (t.floor().max(0.0) as usize).min(n - 2);
    let f = (t - i as f64).clamp(0.0, 1.0);
    (pts[i] + (pts[i + 1] - pts[i]) * f, pts[i + 1] - pts[i])
}

/// Parameter of the point of a polyline closest to q.
fn poly_closest(pts: &[V3], q: V3) -> f64 {
    let mut best = (f64::INFINITY, 0.0);
    for i in 0..pts.len().saturating_sub(1) {
        let (c, f) = closest_on_segment(q, pts[i], pts[i + 1]);
        let d = (c - q).length_squared();
        if d < best.0 {
            best = (d, i as f64 + f);
        }
    }
    best.1
}

fn poly2_closest(pts: &[V2], q: V2) -> f64 {
    let mut best = (f64::INFINITY, 0.0);
    for i in 0..pts.len().saturating_sub(1) {
        let (a, b) = (pts[i], pts[i + 1]);
        let ab = b - a;
        let l2 = ab.length_squared();
        let f = if l2 > 0.0 { ((q - a).dot(ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
        let d = (a + ab * f - q).length_squared();
        if d < best.0 {
            best = (d, i as f64 + f);
        }
    }
    best.1
}

/// A surface; (u, v) are its parameters. The axis-symmetric types turn about `z` through `o`,
/// with u the angle from `x` towards `y`.
#[derive(Clone, Debug, PartialEq)]
pub enum Surface {
    /// o + u·x + v·y
    Plane { o: V3, x: V3, y: V3 },
    /// o + r·(cos u·x + sin u·y) + v·z
    Cylinder { o: V3, x: V3, y: V3, z: V3, r: f64 },
    /// o + (r0 + k·v)·(cos u·x + sin u·y) + v·z: the radius grows by k per unit along z
    Cone { o: V3, x: V3, y: V3, z: V3, r0: f64, k: f64 },
    /// o + r·(cos v·(cos u·x + sin u·y) + sin v·z): v is the latitude
    Sphere { o: V3, x: V3, y: V3, z: V3, r: f64 },
    /// o + (major + minor·cos v)·(cos u·x + sin u·y) + minor·sin v·z
    Torus { o: V3, x: V3, y: V3, z: V3, major: f64, minor: f64 },
    /// o + ρ(v)·(cos u·x + sin u·y) + h(v)·z, (ρ, h) the polyline `prof`, v = 0 … n−1
    Revolved { o: V3, x: V3, y: V3, z: V3, prof: Vec<V2> },
    /// base(u) + v·d: a polyline swept straight along d
    Extruded { base: Vec<V3>, d: V3 },
}

/// The point of a projection on a surface and whether u is undetermined there (on the axis
/// of a surface of revolution, at a pole or apex).
#[derive(Clone, Copy, Debug)]
pub struct Proj {
    pub uv: V2,
    pub u_free: bool,
}

impl Surface {
    pub fn name(&self) -> &'static str {
        match self {
            Surface::Plane { .. } => "Ebene",
            Surface::Cylinder { .. } => "Zylinder",
            Surface::Cone { .. } => "Kegel",
            Surface::Sphere { .. } => "Kugel",
            Surface::Torus { .. } => "Torus",
            Surface::Revolved { .. } => "Rotationsfläche",
            Surface::Extruded { .. } => "Extrusionsfläche",
        }
    }

    pub fn is_planar(&self) -> bool {
        matches!(self, Surface::Plane { .. })
    }

    /// u is an angle (repeats every 2π).
    pub fn periodic_u(&self) -> bool {
        !matches!(self, Surface::Plane { .. } | Surface::Extruded { .. })
    }

    /// v is an angle (repeats every 2π).
    pub fn periodic_v(&self) -> bool {
        matches!(self, Surface::Torus { .. })
    }

    /// The surface curves along u / along v (straight iso-lines need no inner samples).
    pub fn curved_u(&self) -> bool {
        !matches!(self, Surface::Plane { .. })
    }
    pub fn curved_v(&self) -> bool {
        matches!(self, Surface::Sphere { .. } | Surface::Torus { .. } | Surface::Revolved { .. })
    }

    pub fn eval(&self, u: f64, v: f64) -> V3 {
        let ring = |x: &V3, y: &V3| *x * u.cos() + *y * u.sin();
        match self {
            Surface::Plane { o, x, y } => *o + *x * u + *y * v,
            Surface::Cylinder { o, x, y, z, r } => *o + ring(x, y) * *r + *z * v,
            Surface::Cone { o, x, y, z, r0, k } => *o + ring(x, y) * (r0 + k * v) + *z * v,
            Surface::Sphere { o, x, y, z, r } => *o + (ring(x, y) * v.cos() + *z * v.sin()) * *r,
            Surface::Torus { o, x, y, z, major, minor } => *o + ring(x, y) * (major + minor * v.cos()) + *z * (minor * v.sin()),
            Surface::Revolved { o, x, y, z, prof } => {
                let (q, _) = poly2_at(prof, v);
                *o + ring(x, y) * q.x + *z * q.y
            }
            Surface::Extruded { base, d } => poly_at(base, u) + *d * v,
        }
    }

    /// Unit normal along ∂S/∂u × ∂S/∂v (analytic, so it stays defined at poles and apexes).
    pub fn normal(&self, u: f64, v: f64) -> V3 {
        let ring = |x: &V3, y: &V3| *x * u.cos() + *y * u.sin();
        match self {
            Surface::Plane { x, y, .. } => safe_norm(x.cross(*y), V3::Z),
            Surface::Cylinder { x, y, .. } => ring(x, y),
            Surface::Cone { x, y, z, k, .. } => safe_norm(ring(x, y) - *z * *k, V3::Z),
            Surface::Sphere { x, y, z, .. } => ring(x, y) * v.cos() + *z * v.sin(),
            Surface::Torus { x, y, z, .. } => ring(x, y) * v.cos() + *z * v.sin(),
            Surface::Revolved { x, y, z, prof, .. } => {
                // ∂S/∂u ∝ ρ·t (t = ring tangent), ∂S/∂v = ρ'·ring + h'·z: normal ∝ h'·ring − ρ'·z
                let (_, d) = poly2_at(prof, v);
                safe_norm(ring(x, y) * d.y - *z * d.x, ring(x, y))
            }
            Surface::Extruded { base, d } => {
                let n = base.len();
                if n < 2 {
                    return V3::Z;
                }
                let i = (u.floor().max(0.0) as usize).min(n - 2);
                safe_norm((base[i + 1] - base[i]).cross(*d), V3::Z)
            }
        }
    }

    /// Parameters of the point of the surface closest to p (p is expected on the surface).
    pub fn project(&self, p: V3) -> Proj {
        let polar = |o: &V3, x: &V3, y: &V3, z: &V3| {
            let d = p - *o;
            let h = d.dot(*z);
            let (a, b) = (d.dot(*x), d.dot(*y));
            let rho = (a * a + b * b).sqrt();
            let u = if rho > 1e-12 { b.atan2(a) } else { 0.0 };
            (u, rho, h)
        };
        let tiny = |rho: f64, scale: f64| rho <= 1e-9 * (1.0 + scale);
        match self {
            Surface::Plane { o, x, y } => Proj { uv: V2::new((p - *o).dot(*x), (p - *o).dot(*y)), u_free: false },
            Surface::Cylinder { o, x, y, z, .. } => {
                let (u, _, h) = polar(o, x, y, z);
                Proj { uv: V2::new(u, h), u_free: false }
            }
            Surface::Cone { o, x, y, z, r0, k } => {
                let (u, rho, h) = polar(o, x, y, z);
                Proj { uv: V2::new(u, h), u_free: tiny(rho, (r0 + k * h).abs()) }
            }
            Surface::Sphere { o, x, y, z, r } => {
                let (u, rho, h) = polar(o, x, y, z);
                Proj { uv: V2::new(u, (h / r).clamp(-1.0, 1.0).asin()), u_free: tiny(rho, *r) }
            }
            Surface::Torus { o, x, y, z, major, minor } => {
                let (u, rho, h) = polar(o, x, y, z);
                Proj { uv: V2::new(u, h.atan2(rho - major)), u_free: tiny(rho, major + minor) }
            }
            Surface::Revolved { o, x, y, z, prof } => {
                let (u, rho, h) = polar(o, x, y, z);
                let scale = prof.iter().map(|q| q.x.abs()).fold(0.0, f64::max);
                Proj { uv: V2::new(u, poly2_closest(prof, V2::new(rho, h))), u_free: tiny(rho, scale) }
            }
            Surface::Extruded { base, d } => {
                let o = base.first().copied().unwrap_or(V3::ZERO);
                let v = (p - o).dot(*d) / d.length_squared().max(1e-300);
                Proj { uv: V2::new(poly_closest(base, p - *d * v), v), u_free: false }
            }
        }
    }

    /// The axis of an axis-symmetric surface (point, direction), the normal line of a plane.
    pub fn axis(&self) -> Option<(V3, V3)> {
        match self {
            Surface::Plane { .. } | Surface::Extruded { .. } => None,
            Surface::Cylinder { o, z, .. } | Surface::Cone { o, z, .. } | Surface::Sphere { o, z, .. } | Surface::Torus { o, z, .. } | Surface::Revolved { o, z, .. } => Some((*o, *z)),
        }
    }

    /// Radius of a cylinder or sphere.
    pub fn radius(&self) -> Option<f64> {
        match self {
            Surface::Cylinder { r, .. } | Surface::Sphere { r, .. } => Some(*r),
            _ => None,
        }
    }
}

/// Brings angle a into the turn nearest `near`.
pub fn unwrap_near(a: f64, near: f64) -> f64 {
    a + ((near - a) / TAU).round() * TAU
}

/// Half a turn: no face spans more than this along a periodic direction, so its parameters
/// never wrap.
pub const MAX_SPAN: f64 = PI;

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> (V3, V3, V3, V3) {
        (V3::new(1.0, 2.0, 3.0), V3::X, V3::Y, V3::Z)
    }

    #[test]
    fn surfaces_project_back_to_their_parameters() {
        let (o, x, y, z) = frame();
        let surfs = [
            Surface::Plane { o, x, y },
            Surface::Cylinder { o, x, y, z, r: 4.0 },
            Surface::Cone { o, x, y, z, r0: 4.0, k: 0.3 },
            Surface::Sphere { o, x, y, z, r: 4.0 },
            Surface::Torus { o, x, y, z, major: 10.0, minor: 3.0 },
            Surface::Revolved { o, x, y, z, prof: vec![V2::new(2.0, 0.0), V2::new(3.0, 1.0), V2::new(3.5, 3.0)] },
            Surface::Extruded { base: vec![o, o + x * 2.0, o + x * 3.0 + y], d: z },
        ];
        for s in &surfs {
            for &(u, v) in &[(0.3, 0.2), (1.2, 0.7), (1.7, 1.4)] {
                let p = s.eval(u, v);
                let q = s.project(p).uv;
                let back = s.eval(q.x, q.y);
                assert!((back - p).length() < 1e-9, "{} {:?} {:?}", s.name(), (u, v), q);
                // the normal is perpendicular to both parameter directions
                let n = s.normal(u, v);
                let su = (s.eval(u + 1e-6, v) - s.eval(u - 1e-6, v)) / 2e-6;
                let sv = (s.eval(u, v + 1e-6) - s.eval(u, v - 1e-6)) / 2e-6;
                assert!(n.dot(su).abs() < 1e-5 * su.length().max(1.0) && n.dot(sv).abs() < 1e-5 * sv.length().max(1.0), "{}", s.name());
                assert!(n.dot(su.cross(sv)) > 0.0, "{} normal along Su × Sv", s.name());
            }
        }
    }

    #[test]
    fn circles_sample_evenly() {
        let c = Curve::Circle { c: V3::ZERO, x: V3::X, y: V3::Y, r: 5.0 };
        let s = c.samples(0.0, PI, &TessOptions::default());
        assert_eq!(s.len(), 33);
        assert_eq!(*s.last().unwrap(), PI);
        let s = c.samples(1.0, 0.5, &TessOptions::default());
        assert!(s.len() >= 13 && s[0] == 1.0 && *s.last().unwrap() == 0.5);
    }
}
