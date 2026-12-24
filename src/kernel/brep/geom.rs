//! Exact geometry of the boundary representation: the curves edges lie on and the surfaces
//! faces lie on, each with its parameterisation, its derivative or normal, and the inverse
//! (point → parameters) that maps edges into a face's (u, v) domain.
//!
//! Analytic types carry their defining quantities (axis, radius, half angle …), so a face knows
//! it is a cylinder of radius 5 about an axis, not a set of facets that look like one. The
//! sampled types (`Poly`, `Revolved`, `Extruded`) take the sketch's splines, ellipses and conics
//! until they get exact NURBS forms.

use crate::kernel::math::*;
use crate::kernel::spline::{KnotVector, NurbsCurve, NurbsSurface};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// A curve in space; `t` is its parameter.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Curve {
    /// p + d·t, |d| = 1: t is the distance from p
    Line { p: V3, d: V3 },
    /// c + r·(cos t·x + sin t·y), x ⟂ y unit: t is the angle from x towards y
    Circle { c: V3, x: V3, y: V3, r: f64 },
    /// the polyline through pts; t runs 0 … n−1, one per point
    Poly { pts: Vec<V3> },
    /// c + a·cos t·x + b·sin t·y, x ⟂ y unit: t is the eccentric angle
    Ellipse { c: V3, x: V3, y: V3, a: f64, b: f64 },
    /// a rational B-spline; t is its own parameter
    Nurbs(NurbsCurve),
}

impl Curve {
    pub fn eval(&self, t: f64) -> V3 {
        match self {
            Curve::Line { p, d } => *p + *d * t,
            Curve::Circle { c, x, y, r } => *c + (*x * t.cos() + *y * t.sin()) * *r,
            Curve::Poly { pts } => poly_at(pts, t),
            Curve::Ellipse { c, x, y, a, b } => *c + *x * (a * t.cos()) + *y * (b * t.sin()),
            Curve::Nurbs(n) => n.eval(t),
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
            Curve::Ellipse { x, y, a, b, .. } => *y * (b * t.cos()) - *x * (a * t.sin()),
            Curve::Nurbs(n) => n.deriv(t),
        }
    }

    /// d²/dt².
    pub fn deriv2(&self, t: f64) -> V3 {
        match self {
            Curve::Line { .. } | Curve::Poly { .. } => V3::ZERO,
            Curve::Circle { x, y, r, .. } => -(*x * t.cos() + *y * t.sin()) * *r,
            Curve::Ellipse { x, y, a, b, .. } => -(*x * (a * t.cos()) + *y * (b * t.sin())),
            Curve::Nurbs(n) => n.derivs(t, 2)[2],
        }
    }

    /// The unit tangent in the direction of increasing t.
    pub fn tangent(&self, t: f64) -> V3 {
        safe_norm(self.deriv(t), V3::X)
    }

    /// Curvature |C' × C''| / |C'|³ (0 on straight pieces).
    pub fn curvature(&self, t: f64) -> f64 {
        match self {
            Curve::Line { .. } | Curve::Poly { .. } => 0.0,
            Curve::Circle { r, .. } => 1.0 / r,
            _ => {
                let (d1, d2) = (self.deriv(t), self.deriv2(t));
                let l = d1.length();
                if l < 1e-300 {
                    0.0
                } else {
                    d1.cross(d2).length() / (l * l * l)
                }
            }
        }
    }

    /// The parameter in [t0, t1] (either order) of the point closest to p, and the distance.
    pub fn closest(&self, p: V3, t0: f64, t1: f64) -> (f64, f64) {
        let (lo, hi) = (t0.min(t1), t0.max(t1));
        let clamp = |t: f64| t.clamp(lo, hi);
        let t = match self {
            Curve::Line { p: o, d } => clamp((p - *o).dot(*d) / d.length_squared().max(1e-300)),
            Curve::Circle { c, x, y, .. } => {
                let q = p - *c;
                let a = q.dot(*y).atan2(q.dot(*x));
                // the angle in [lo, hi] nearest a (or an end)
                let a = unwrap_near(a, 0.5 * (lo + hi));
                if a >= lo && a <= hi {
                    a
                } else if (self.eval(lo) - p).length() <= (self.eval(hi) - p).length() {
                    lo
                } else {
                    hi
                }
            }
            Curve::Poly { pts } => clamp(poly_closest(pts, p)),
            Curve::Nurbs(n) => {
                let (t, _, _) = n.subcurve(lo, hi).closest(p);
                clamp(t)
            }
            Curve::Ellipse { .. } => {
                // sample, then Newton on (C − p)·C' = 0
                let n = 64;
                let mut best = (lo, f64::INFINITY);
                for k in 0..=n {
                    let t = lo + (hi - lo) * k as f64 / n as f64;
                    let d = (self.eval(t) - p).length_squared();
                    if d < best.1 {
                        best = (t, d);
                    }
                }
                let mut t = best.0;
                for _ in 0..30 {
                    let (c, d1, d2) = (self.eval(t) - p, self.deriv(t), self.deriv2(t));
                    let f = c.dot(d1);
                    let df = d1.length_squared() + c.dot(d2);
                    if df.abs() < 1e-300 {
                        break;
                    }
                    let nt = clamp(t - f / df);
                    if (nt - t).abs() < 1e-15 {
                        break;
                    }
                    t = nt;
                }
                t
            }
        };
        (t, (self.eval(t) - p).length())
    }

    /// The exact NURBS form of the piece from t0 to t1 (parameter [0, 1]).
    pub fn to_nurbs(&self, t0: f64, t1: f64) -> Option<NurbsCurve> {
        match self {
            Curve::Line { .. } => Some(NurbsCurve::line(self.eval(t0), self.eval(t1))),
            Curve::Circle { c, x, y, r } => NurbsCurve::circle_arc(*c, *x, *y, *r, t0, t1),
            Curve::Ellipse { c, x, y, a, b } => NurbsCurve::ellipse_arc(*c, *x, *y, *a, *b, t0, t1),
            Curve::Poly { .. } => {
                let pts: Vec<V3> = self.samples(t0, t1, &TessOptions::default()).into_iter().map(|t| self.eval(t)).collect();
                NurbsCurve::polyline(&pts)
            }
            Curve::Nurbs(n) => {
                let sub = if t0 <= t1 { n.subcurve(t0, t1) } else { n.subcurve(t1, t0).reverse() };
                Some(sub.reparametrized(0.0, 1.0))
            }
        }
    }

    /// Box around the piece from t0 to t1.
    pub fn bbox(&self, t0: f64, t1: f64) -> BBox {
        let mut b = BBox::default();
        let opt = TessOptions { max_angle: TAU / 256.0, ..TessOptions::default() };
        for t in self.samples(t0, t1, &opt) {
            b.add(self.eval(t));
        }
        if let Curve::Nurbs(n) = self {
            // the control polygon bounds the curve; intersect with the sampled box grown a bit
            let cb = n.subcurve(t0.min(t1), t0.max(t1)).bbox();
            let grow = b.diagonal() * 1e-3;
            b = BBox { min: (b.min - V3::splat(grow)).max(cb.min), max: (b.max + V3::splat(grow)).min(cb.max) };
        }
        b
    }

    /// The same curve moved by a rigid motion (point map, vector map).
    pub fn mapped(&self, pt: &dyn Fn(V3) -> V3, vec: &dyn Fn(V3) -> V3) -> Curve {
        match self {
            Curve::Line { p, d } => Curve::Line { p: pt(*p), d: vec(*d) },
            Curve::Circle { c, x, y, r } => Curve::Circle { c: pt(*c), x: vec(*x), y: vec(*y), r: *r },
            Curve::Poly { pts } => Curve::Poly { pts: pts.iter().map(|p| pt(*p)).collect() },
            Curve::Ellipse { c, x, y, a, b } => Curve::Ellipse { c: pt(*c), x: vec(*x), y: vec(*y), a: *a, b: *b },
            Curve::Nurbs(n) => {
                // a rigid motion maps control points like points
                let ctrl = n.controls().into_iter().map(|(p, w)| (pt(p), w)).collect();
                Curve::Nurbs(NurbsCurve::new(n.basis().clone(), ctrl).unwrap_or_else(|| n.clone()))
            }
        }
    }

    /// Parameters at which a curve piece from t0 to t1 is sampled for display and booleans:
    /// lines at their ends, circles every 1/64 turn (at least `min_arc` steps), polylines at
    /// their points. Always includes t0 and t1; runs in the direction t0 → t1.
    pub fn samples(&self, t0: f64, t1: f64, opt: &TessOptions) -> Vec<f64> {
        match self {
            Curve::Line { .. } => vec![t0, t1],
            Curve::Circle { r, .. } => {
                let n = arc_steps_r(t1 - t0, *r, opt);
                (0..=n).map(|k| if k == n { t1 } else { t0 + (t1 - t0) * k as f64 / n as f64 }).collect()
            }
            Curve::Ellipse { a, b, .. } => {
                let n = arc_steps_r(t1 - t0, a.max(*b), opt);
                (0..=n).map(|k| if k == n { t1 } else { t0 + (t1 - t0) * k as f64 / n as f64 }).collect()
            }
            Curve::Nurbs(nc) => {
                // every knot span inside [t0, t1], each split by the turning of its tangent
                let (lo, hi) = (t0.min(t1), t0.max(t1));
                let mut cuts = vec![lo];
                for (a, b) in nc.basis().spans() {
                    for k in [a, b] {
                        if k > lo && k < hi {
                            cuts.push(k);
                        }
                    }
                }
                cuts.push(hi);
                cuts.dedup();
                let mut out = vec![lo];
                for w in cuts.windows(2) {
                    let (a, b) = (w[0], w[1]);
                    let turn = nc.tangent(a).angle_between(nc.tangent(0.5 * (a + b))) + nc.tangent(0.5 * (a + b)).angle_between(nc.tangent(b));
                    let n = (((turn / opt.max_angle) - 1e-9).ceil() as usize).max(nc.degree()).max(1);
                    for k in 1..=n {
                        out.push(if k == n { b } else { a + (b - a) * k as f64 / n as f64 });
                    }
                }
                if t1 < t0 {
                    out.reverse();
                }
                *out.first_mut().unwrap() = t0;
                *out.last_mut().unwrap() = t1;
                out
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
            Curve::Ellipse { .. } => crate::kernel::quadrature::gauss_adaptive(|t| self.deriv(t).length(), t0.min(t1), t0.max(t1), 1e-12),
            Curve::Nurbs(n) => n.length_between(t0, t1),
        }
    }

    /// Whether the curve ends where it starts over [t0, t1].
    pub fn closes(&self, t0: f64, t1: f64) -> bool {
        let (a, b) = (self.eval(t0), self.eval(t1));
        (a - b).length() <= 1e-9 * (1.0 + a.length())
    }
}

/// Tessellation settings.
#[derive(Clone, Copy, Debug)]
pub struct TessOptions {
    /// largest angle a circle or periodic surface direction turns between two samples
    pub max_angle: f64,
    /// fewest steps on any arc, however short
    pub min_arc: usize,
    /// largest distance between a chord and its arc (0: angle only); large radii then get
    /// more steps than `max_angle` alone would give
    pub chord_tol: f64,
    /// most steps on any one arc (keeps a tiny chord tolerance from exploding the mesh)
    pub max_arc: usize,
}

impl Default for TessOptions {
    fn default() -> Self {
        TessOptions { max_angle: TAU / 64.0, min_arc: 12, chord_tol: 0.0, max_arc: 4096 }
    }
}

impl TessOptions {
    /// Settings for a chord tolerance (sagitta) and an angle limit.
    pub fn with_chord(chord_tol: f64, max_angle: f64) -> TessOptions {
        TessOptions { max_angle, chord_tol, ..TessOptions::default() }
    }

    /// The largest angle step on a circle of radius r under these settings.
    pub fn angle_for_radius(&self, r: f64) -> f64 {
        let mut a = self.max_angle;
        if self.chord_tol > 0.0 && r > self.chord_tol {
            // sagitta s = r (1 − cos(θ/2))  →  θ = 2 acos(1 − s/r)
            a = a.min(2.0 * (1.0 - self.chord_tol / r).clamp(-1.0, 1.0).acos());
        }
        a.max(1e-6)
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

/// Number of steps for an arc of radius r turning `sweep` radians: the angle limit and, when
/// set, the chord tolerance.
pub fn arc_steps_r(sweep: f64, r: f64, opt: &TessOptions) -> usize {
    let a = sweep.abs();
    if a < 1e-12 {
        return 1;
    }
    (((a / opt.angle_for_radius(r)) - 1e-9).ceil() as usize).max(opt.min_arc).min(opt.max_arc.max(opt.min_arc))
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
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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
    /// a rational B-spline surface in its own (u, v)
    Nurbs(NurbsSurface),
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
            Surface::Nurbs(_) => "Freiformfläche",
        }
    }

    pub fn is_planar(&self) -> bool {
        matches!(self, Surface::Plane { .. })
    }

    /// u is an angle (repeats every 2π).
    pub fn periodic_u(&self) -> bool {
        !matches!(self, Surface::Plane { .. } | Surface::Extruded { .. } | Surface::Nurbs(_))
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
        matches!(self, Surface::Sphere { .. } | Surface::Torus { .. } | Surface::Revolved { .. } | Surface::Nurbs(_))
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
            Surface::Nurbs(n) => n.eval(u, v),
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
            Surface::Nurbs(n) => n.normal(u, v),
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
                // atan2 stays accurate at the poles, where asin(h/r) loses half the digits
                Proj { uv: V2::new(u, h.atan2(rho)), u_free: tiny(rho, *r) }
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
            Surface::Nurbs(n) => {
                let (u, v, _, _) = n.closest(p);
                Proj { uv: V2::new(u, v), u_free: at_pole(n, v, p) }
            }
        }
    }

    /// Like `project` for a point of a run along the surface: a spline surface is searched from
    /// `near`, the point before, as long as that leads onto the surface.
    pub fn project_near(&self, p: V3, near: V2) -> Proj {
        if let Surface::Nurbs(n) = self {
            let (u, v, _, d) = n.closest_from(p, near);
            if d <= 1e-6 {
                return Proj { uv: V2::new(u, v), u_free: at_pole(n, v, p) };
            }
        }
        self.project(p)
    }

    /// The axis of an axis-symmetric surface (point, direction), the normal line of a plane.
    pub fn axis(&self) -> Option<(V3, V3)> {
        match self {
            Surface::Plane { .. } | Surface::Extruded { .. } | Surface::Nurbs(_) => None,
            Surface::Cylinder { o, z, .. } | Surface::Cone { o, z, .. } | Surface::Sphere { o, z, .. } | Surface::Torus { o, z, .. } | Surface::Revolved { o, z, .. } => Some((*o, *z)),
        }
    }

    /// The surface moved by a rigid motion or mirror (patterned and mirrored copies); None for
    /// kinds that carry no frame to move. Lengths are kept, so the transform must not scale.
    pub fn transformed(&self, x: &crate::kernel::math::Xform) -> Option<Surface> {
        if (x.m.determinant().abs() - 1.0).abs() > 1e-9 {
            return None;
        }
        let (p, v) = (|q: &V3| x.point(*q), |q: &V3| x.vector(*q));
        Some(match self {
            Surface::Plane { o, x: a, y: b } => Surface::Plane { o: p(o), x: v(a), y: v(b) },
            Surface::Cylinder { o, x: a, y: b, z, r } => Surface::Cylinder { o: p(o), x: v(a), y: v(b), z: v(z), r: *r },
            Surface::Cone { o, x: a, y: b, z, r0, k } => Surface::Cone { o: p(o), x: v(a), y: v(b), z: v(z), r0: *r0, k: *k },
            Surface::Sphere { o, x: a, y: b, z, r } => Surface::Sphere { o: p(o), x: v(a), y: v(b), z: v(z), r: *r },
            Surface::Torus { o, x: a, y: b, z, major, minor } => Surface::Torus { o: p(o), x: v(a), y: v(b), z: v(z), major: *major, minor: *minor },
            // a mirror would turn its normal round
            Surface::Nurbs(n) if x.m.determinant() > 0.0 => Surface::Nurbs(n.transformed(x)),
            _ => return None,
        })
    }

    /// The surface at distance `d` along its normal (negative: against it). None when the
    /// offset degenerates (a radius reaches zero, a tube reaches its own axis) or the type has
    /// no exact offset of its own kind.
    pub fn offset(&self, d: f64) -> Option<Surface> {
        let mut s = self.clone();
        match &mut s {
            Surface::Plane { o, x, y } => *o += safe_norm(x.cross(*y), V3::Z) * d,
            Surface::Cylinder { r, .. } | Surface::Sphere { r, .. } => {
                *r += d;
                if *r <= 1e-9 {
                    return None;
                }
            }
            // the generator ρ = r0 + k·h moves by d along (1, −k)/√(1 + k²)
            Surface::Cone { r0, k, .. } => *r0 += d * (1.0 + *k * *k).sqrt(),
            Surface::Torus { major, minor, .. } => {
                let ring = *minor < *major;
                *minor += d;
                if *minor <= 1e-9 || (ring && *minor >= *major) {
                    return None;
                }
            }
            Surface::Revolved { .. } | Surface::Extruded { .. } | Surface::Nurbs(_) => return None,
        }
        Some(s)
    }

    /// Radius of a cylinder or sphere.
    pub fn radius(&self) -> Option<f64> {
        match self {
            Surface::Cylinder { r, .. } | Surface::Sphere { r, .. } => Some(*r),
            _ => None,
        }
    }
}

impl Surface {
    /// First partial derivatives (Su, Sv).
    pub fn derivs(&self, u: f64, v: f64) -> (V3, V3) {
        let ring = |x: &V3, y: &V3| *x * u.cos() + *y * u.sin();
        let dring = |x: &V3, y: &V3| *y * u.cos() - *x * u.sin();
        match self {
            Surface::Plane { x, y, .. } => (*x, *y),
            Surface::Cylinder { x, y, z, r, .. } => (dring(x, y) * *r, *z),
            Surface::Cone { x, y, z, r0, k, .. } => (dring(x, y) * (r0 + k * v), ring(x, y) * *k + *z),
            Surface::Sphere { x, y, z, r, .. } => (dring(x, y) * (r * v.cos()), (ring(x, y) * -v.sin() + *z * v.cos()) * *r),
            Surface::Torus { x, y, z, major, minor, .. } => (dring(x, y) * (major + minor * v.cos()), (ring(x, y) * -v.sin() + *z * v.cos()) * *minor),
            Surface::Nurbs(n) => {
                let d = n.derivs(u, v, 1);
                (d[1][0], d[0][1])
            }
            _ => {
                let h = 1e-6;
                ((self.eval(u + h, v) - self.eval(u - h, v)) / (2.0 * h), (self.eval(u, v + h) - self.eval(u, v - h)) / (2.0 * h))
            }
        }
    }

    /// Gaussian and mean curvature at (u, v), signed so a convex surface seen along its
    /// normal has positive mean curvature (a sphere of radius r: 1/r², 1/r).
    pub fn curvatures(&self, u: f64, v: f64) -> (f64, f64) {
        match self {
            Surface::Plane { .. } | Surface::Extruded { .. } => (0.0, 0.0),
            Surface::Cylinder { r, .. } => (0.0, 0.5 / r),
            Surface::Sphere { r, .. } => (1.0 / (r * r), 1.0 / r),
            Surface::Torus { major, minor, .. } => {
                let rho = major + minor * v.cos();
                let k1 = 1.0 / minor;
                let k2 = v.cos() / rho;
                (k1 * k2, 0.5 * (k1 + k2))
            }
            Surface::Nurbs(n) => {
                let (k, h) = n.curvatures(u, v);
                // NURBS normal is Su × Sv; express against the outward convention of normal()
                (k, -h)
            }
            _ => {
                // second fundamental form from central differences
                let h = 1e-4;
                let (su, sv) = self.derivs(u, v);
                let n = self.normal(u, v);
                let suu = (self.eval(u + h, v) - self.eval(u, v) * 2.0 + self.eval(u - h, v)) / (h * h);
                let svv = (self.eval(u, v + h) - self.eval(u, v) * 2.0 + self.eval(u, v - h)) / (h * h);
                let suv = (self.eval(u + h, v + h) - self.eval(u + h, v - h) - self.eval(u - h, v + h) + self.eval(u - h, v - h)) / (4.0 * h * h);
                let (e, f, g) = (su.dot(su), su.dot(sv), sv.dot(sv));
                let (l, m, nn) = (suu.dot(n), suv.dot(n), svv.dot(n));
                let den = e * g - f * f;
                if den.abs() < 1e-300 {
                    return (0.0, 0.0);
                }
                ((l * nn - m * m) / den, -(e * nn - 2.0 * f * m + g * l) / (2.0 * den))
            }
        }
    }

    /// Distance from p to the (untrimmed) surface.
    pub fn distance(&self, p: V3) -> f64 {
        match self {
            Surface::Plane { o, x, y } => (p - *o).dot(safe_norm(x.cross(*y), V3::Z)).abs(),
            Surface::Cylinder { o, z, r, .. } => {
                let d = p - *o;
                ((d - *z * d.dot(*z)).length() - r).abs()
            }
            Surface::Sphere { o, r, .. } => ((p - *o).length() - r).abs(),
            Surface::Torus { o, z, major, minor, .. } => {
                let d = p - *o;
                let h = d.dot(*z);
                let rho = (d - *z * h).length();
                (((rho - major).powi(2) + h * h).sqrt() - minor).abs()
            }
            _ => {
                let q = self.project(p).uv;
                (self.eval(q.x, q.y) - p).length()
            }
        }
    }

    /// The exact NURBS form of the patch [u0, u1] × [v0, v1] (parameters mapped to [0, 1]²);
    /// None for sampled types without an exact form.
    pub fn to_nurbs(&self, u0: f64, u1: f64, v0: f64, v1: f64) -> Option<NurbsSurface> {
        let line = |a: V3, b: V3| NurbsCurve::line(a, b);
        match self {
            Surface::Plane { .. } => Some(NurbsSurface::bilinear(self.eval(u0, v0), self.eval(u1, v0), self.eval(u0, v1), self.eval(u1, v1))),
            Surface::Cylinder { .. } | Surface::Cone { .. } => {
                // revolve the straight generator at u0 through u1 − u0
                let (o, z) = self.axis()?;
                let prof = line(self.eval(u0, v0), self.eval(u0, v1));
                NurbsSurface::revolution(&prof, o, z, u1 - u0)
            }
            Surface::Sphere { o, x, y, z, r } | Surface::Torus { o, x, y, z, minor: r, .. } => {
                // the meridian arc at u0 from v0 to v1, as an exact circle arc in the plane (ring(u0), z)
                let ring = *x * u0.cos() + *y * u0.sin();
                let centre = match self {
                    Surface::Torus { major, .. } => *o + ring * *major,
                    _ => *o,
                };
                let _ = y;
                let prof = NurbsCurve::circle_arc(centre, ring, *z, *r, v0, v1)?;
                NurbsSurface::revolution(&prof, *o, *z, u1 - u0)
            }
            Surface::Extruded { base, d } => {
                let opt = TessOptions::default();
                let pts: Vec<V3> = Curve::Poly { pts: base.clone() }.samples(u0, u1, &opt).into_iter().map(|u| poly_at(base, u) + *d * v0).collect();
                let c = NurbsCurve::polyline(&pts)?;
                Some(NurbsSurface::extrusion(&c, *d * (v1 - v0)).swapped())
            }
            Surface::Revolved { o, z, .. } => {
                // the profile's own corners between v0 and v1: the polyline is exact
                let (lo, hi) = (v0.min(v1), v0.max(v1));
                let mut vs = vec![lo];
                vs.extend((lo.floor() as i64 + 1..=hi.ceil() as i64 - 1).map(|k| k as f64).filter(|k| *k > lo && *k < hi));
                vs.push(hi);
                if v1 < v0 {
                    vs.reverse();
                }
                let pts: Vec<V3> = vs.iter().map(|v| self.eval(u0, *v)).collect();
                let prof = NurbsCurve::polyline(&pts)?;
                NurbsSurface::revolution(&prof, *o, *z, u1 - u0)
            }
            Surface::Nurbs(n) => {
                let ((a, b), (c, d)) = n.domain();
                if (u0, u1, v0, v1) == (a, b, c, d) {
                    return Some(n.clone());
                }
                Some(n.subpatch(u0.max(a), u1.min(b), v0.max(c), v1.min(d)))
            }
        }
    }
}

/// Whether p, projected to v, is a point where the whole of u runs together.
fn at_pole(n: &NurbsSurface, v: f64, p: V3) -> bool {
    let (a, b) = n.domain().1;
    let near = |e: f64| (v - e).abs() <= 1e-3 * (b - a);
    if !near(a) && !near(b) {
        return false;
    }
    n.poles_v().iter().flatten().any(|q| q.distance(p) <= 1e-7 * (1.0 + p.length()))
}

/// A knot vector of degree 1 on [0, 1] with two controls (used for straight directions).
pub fn linear_knots() -> KnotVector {
    KnotVector::bezier(1, 2).unwrap()
}

/// Brings angle a into the turn nearest `near`.
pub fn unwrap_near(a: f64, near: f64) -> f64 {
    a + ((near - a) / TAU).round() * TAU
}

/// Half a turn: no face spans more than this along a periodic direction, so its parameters
/// never wrap.
pub const MAX_SPAN: f64 = PI;

/// A quarter turn: the largest span of one rational quadratic arc segment.
pub const QUARTER: f64 = FRAC_PI_2;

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

    #[test]
    fn ellipse_evaluates_measures_and_converts_exactly() {
        let e = Curve::Ellipse { c: V3::new(1.0, 0.0, 0.0), x: V3::X, y: V3::Y, a: 3.0, b: 2.0 };
        assert!((e.eval(0.0) - V3::new(4.0, 0.0, 0.0)).length() < 1e-12);
        assert!((e.eval(FRAC_PI_2) - V3::new(1.0, 2.0, 0.0)).length() < 1e-12);
        // circumference by Ramanujan II, accurate far below 1e-6 here
        let (a, b) = (3.0f64, 2.0f64);
        let h = ((a - b) / (a + b)).powi(2);
        let ram = PI * (a + b) * (1.0 + 3.0 * h / (10.0 + (4.0 - 3.0 * h).sqrt()));
        assert!((e.length(0.0, TAU) - ram).abs() < 1e-6);
        // curvature at the end of the major axis is a/b²
        assert!((e.curvature(0.0) - 3.0 / 4.0).abs() < 1e-9);
        let n = e.to_nurbs(0.3, 2.9).unwrap();
        for k in 0..=20 {
            let p = n.eval(k as f64 / 20.0);
            let q = p - V3::new(1.0, 0.0, 0.0);
            assert!(((q.x / a).powi(2) + (q.y / b).powi(2) - 1.0).abs() < 1e-9);
        }
        let (t, d) = e.closest(V3::new(1.0, 5.0, 0.0), 0.0, PI);
        assert!((t - FRAC_PI_2).abs() < 1e-7 && (d - 3.0).abs() < 1e-9);
    }

    #[test]
    fn circle_closest_and_chord_tolerance() {
        let c = Curve::Circle { c: V3::ZERO, x: V3::X, y: V3::Y, r: 100.0 };
        let (t, d) = c.closest(V3::new(0.0, 50.0, 0.0), 0.0, PI);
        assert!((t - FRAC_PI_2).abs() < 1e-12 && (d - 50.0).abs() < 1e-12);
        // outside the range: an end wins
        let (t, _) = c.closest(V3::new(0.0, -50.0, 0.0), 0.0, 1.0);
        assert!(t == 0.0 || t == 1.0);
        let opt = TessOptions::with_chord(0.01, TAU / 64.0);
        let s = c.samples(0.0, TAU, &opt);
        let step = TAU / (s.len() - 1) as f64;
        assert!(100.0 * (1.0 - (0.5 * step).cos()) <= 0.01 + 1e-12);
        assert!(s.len() > TessOptions::default().min_arc * 10);
        // default settings keep the old behaviour
        assert_eq!(c.samples(0.0, TAU, &TessOptions::default()).len(), 65);
    }

    #[test]
    fn nurbs_curve_variant_follows_its_spline() {
        let sp = NurbsCurve::interpolate(&[V3::ZERO, V3::new(1.0, 1.0, 0.0), V3::new(2.0, 0.0, 0.0), V3::new(3.0, 1.0, 1.0)], 3).unwrap();
        let (a, b) = sp.domain();
        let c = Curve::Nurbs(sp.clone());
        let s = c.samples(a, b, &TessOptions::default());
        assert_eq!((s[0], *s.last().unwrap()), (a, b));
        assert!(s.windows(2).all(|w| w[1] > w[0]));
        assert!((c.length(a, b) - sp.length()).abs() < 1e-9);
        let p = sp.eval(0.4 * a + 0.6 * b);
        let (t, d) = c.closest(p + V3::new(0.0, 0.0, 1e-4), a, b);
        assert!(d < 2e-4 && (c.eval(t) - p).length() < 1e-3);
        let moved = c.mapped(&|p| p + V3::X, &|v| v);
        assert!((moved.eval(a) - c.eval(a) - V3::X).length() < 1e-12);
        let bb = c.bbox(a, b);
        for t in s {
            let p = c.eval(t);
            assert!(p.cmpge(bb.min - V3::splat(1e-9)).all() && p.cmple(bb.max + V3::splat(1e-9)).all());
        }
    }

    #[test]
    fn analytic_surfaces_convert_to_exact_nurbs() {
        let (o, x, y, z) = frame();
        let surfs = [
            (Surface::Plane { o, x, y }, (0.0, 2.0, -1.0, 1.0)),
            (Surface::Cylinder { o, x, y, z, r: 4.0 }, (0.2, 2.5, -1.0, 3.0)),
            (Surface::Cone { o, x, y, z, r0: 2.0, k: 0.5 }, (0.0, 4.0, 0.0, 2.0)),
            (Surface::Sphere { o, x, y, z, r: 3.0 }, (0.5, 3.0, -1.0, 1.2)),
            (Surface::Torus { o, x, y, z, major: 5.0, minor: 1.5 }, (0.0, 1.5, -2.0, 2.0)),
            (Surface::Revolved { o, x, y, z, prof: vec![V2::new(2.0, 0.0), V2::new(3.0, 1.0), V2::new(3.5, 3.0)] }, (0.0, 2.0, 0.25, 1.75)),
        ];
        for (s, (u0, u1, v0, v1)) in surfs {
            let n = s.to_nurbs(u0, u1, v0, v1).unwrap_or_else(|| panic!("{}", s.name()));
            // the corners land where the surface says
            let ((a, b), (c, d)) = n.domain();
            for (nu, nv, su, sv) in [(a, c, u0, v0), (b, c, u1, v0), (a, d, u0, v1), (b, d, u1, v1)] {
                assert!((n.eval(nu, nv) - s.eval(su, sv)).length() < 1e-9, "{} corner", s.name());
            }
            // and every point lies on the surface
            for i in 0..=6 {
                for j in 0..=6 {
                    let p = n.eval(a + (b - a) * i as f64 / 6.0, c + (d - c) * j as f64 / 6.0);
                    assert!(s.distance(p) < 1e-7, "{} off by {}", s.name(), s.distance(p));
                }
            }
        }
    }

    #[test]
    fn surface_curvatures_and_derivatives() {
        let (o, x, y, z) = frame();
        let sph = Surface::Sphere { o, x, y, z, r: 2.0 };
        let (k, h) = sph.curvatures(0.3, 0.4);
        assert!((k - 0.25).abs() < 1e-12 && (h - 0.5).abs() < 1e-12);
        let cyl = Surface::Cylinder { o, x, y, z, r: 4.0 };
        let (su, sv) = cyl.derivs(0.7, 1.0);
        let h = 1e-6;
        assert!(((cyl.eval(0.7 + h, 1.0) - cyl.eval(0.7 - h, 1.0)) / (2.0 * h) - su).length() < 1e-6);
        assert!((sv - z).length() < 1e-12);
        // a revolved polyline is flat along its generator; the numeric path agrees with that
        let cone = Surface::Cone { o, x, y, z, r0: 2.0, k: 0.5 };
        let (kc, _) = cone.curvatures(0.4, 1.0);
        assert!(kc.abs() < 1e-4);
        // the NURBS form of a sphere patch has the sphere's curvature
        let n = Surface::Nurbs(sph.to_nurbs(0.2, 1.4, -0.5, 0.7).unwrap());
        let (kn, hn) = n.curvatures(0.5, 0.5);
        assert!((kn - 0.25).abs() < 1e-6, "{kn}");
        assert!((hn.abs() - 0.5).abs() < 1e-6, "{hn}");
        let q = o + V3::new(0.0, 0.0, 10.0);
        assert!((n.distance(q) - sph.distance(q)).abs() < 1e-3 || n.distance(q) >= sph.distance(q));
    }

    #[test]
    fn nurbs_subpatch_keeps_the_geometry() {
        let rows: Vec<Vec<V3>> = (0..5).map(|i| (0..4).map(|j| V3::new(i as f64, j as f64, ((i * j) as f64 * 0.3).sin())).collect()).collect();
        let s = NurbsSurface::interpolate_grid(&rows, 3, 2).unwrap();
        let ((a, b), (c, d)) = s.domain();
        let (u0, u1, v0, v1) = (a + 0.2 * (b - a), a + 0.7 * (b - a), c + 0.1 * (d - c), c + 0.9 * (d - c));
        let p = s.subpatch(u0, u1, v0, v1);
        assert_eq!(p.domain(), ((u0, u1), (v0, v1)));
        for i in 0..=5 {
            for j in 0..=5 {
                let (u, v) = (u0 + (u1 - u0) * i as f64 / 5.0, v0 + (v1 - v0) * j as f64 / 5.0);
                assert!((p.eval(u, v) - s.eval(u, v)).length() < 1e-10);
            }
        }
    }
}
