//! Rational B-spline curves and tensor-product surfaces in model coordinates.
use super::math::V3;
use glam::DVec4;

#[derive(Clone, Debug)]
pub struct KnotVector {
    degree: usize,
    knots: Vec<f64>,
    count: usize,
}

impl KnotVector {
    pub fn new(degree: usize, count: usize, knots: Vec<f64>) -> Option<Self> {
        if degree == 0
            || degree >= count
            || count.checked_add(degree)?.checked_add(1)? != knots.len()
            || knots.iter().any(|k| !k.is_finite())
            || knots.windows(2).any(|k| k[0] > k[1])
            || knots[degree] >= knots[count]
        {
            return None;
        }
        Some(Self { degree, knots, count })
    }

    pub fn bezier(degree: usize, count: usize) -> Option<Self> {
        if degree.checked_add(1)? != count {
            return None;
        }
        let knots = vec![0.; count].into_iter().chain(std::iter::repeat_n(1., count)).collect();
        Self::new(degree, count, knots)
    }

    pub fn domain(&self) -> (f64, f64) {
        (self.knots[self.degree], self.knots[self.count])
    }
    pub fn knots(&self) -> &[f64] {
        &self.knots
    }

    // Only the degree + 1 active controls contribute at a parameter.
    fn evaluate(&self, t: f64, mut control: impl FnMut(usize) -> DVec4) -> DVec4 {
        let (a, b) = self.domain();
        let t = t.clamp(a, b);
        let span = if t == b { self.knots.partition_point(|k| *k < b) - 1 } else { self.knots.partition_point(|k| *k <= t).saturating_sub(1).clamp(self.degree, self.count - 1) };
        let first = span - self.degree;
        let mut work: Vec<_> = (first..=span).map(&mut control).collect();
        for level in 1..=self.degree {
            for j in (level..=self.degree).rev() {
                let i = first + j;
                let width = self.knots[i + self.degree - level + 1] - self.knots[i];
                let alpha = if width == 0. { 0. } else { (t - self.knots[i]) / width };
                work[j] = work[j - 1] * (1. - alpha) + work[j] * alpha;
            }
        }
        work[self.degree]
    }
}

fn homogeneous((point, weight): (V3, f64)) -> Option<DVec4> {
    let p = (point * weight).extend(weight);
    (weight > 0. && p.is_finite()).then_some(p)
}

#[derive(Clone, Debug)]
pub struct NurbsCurve {
    basis: KnotVector,
    points: Vec<DVec4>,
}

impl NurbsCurve {
    pub fn new(basis: KnotVector, controls: Vec<(V3, f64)>) -> Option<Self> {
        if controls.len() != basis.count {
            return None;
        }
        Some(Self { basis, points: controls.into_iter().map(homogeneous).collect::<Option<_>>()? })
    }
    pub fn domain(&self) -> (f64, f64) {
        self.basis.domain()
    }
    pub fn knots(&self) -> &[f64] {
        self.basis.knots()
    }
    pub fn eval(&self, t: f64) -> V3 {
        let p = self.basis.evaluate(t, |i| self.points[i]);
        p.truncate() / p.w
    }
}

#[derive(Clone, Debug)]
pub struct NurbsSurface {
    u: KnotVector,
    v: KnotVector,
    points: Vec<DVec4>,
}

impl NurbsSurface {
    /// Rows run along v, successive rows advance along u.
    pub fn new(u: KnotVector, v: KnotVector, rows: Vec<Vec<(V3, f64)>>) -> Option<Self> {
        if rows.len() != u.count || rows.iter().any(|r| r.len() != v.count) {
            return None;
        }
        let points = rows.into_iter().flatten().map(homogeneous).collect::<Option<_>>()?;
        Some(Self { u, v, points })
    }
    pub fn domain(&self) -> ((f64, f64), (f64, f64)) {
        (self.u.domain(), self.v.domain())
    }
    pub fn eval(&self, u: f64, v: f64) -> V3 {
        let p = self.u.evaluate(u, |i| self.v.evaluate(v, |j| self.points[i * self.v.count + j]));
        p.truncate() / p.w
    }
}

/// Point and derivative of a Bézier curve at `u`.
pub fn bezier(cp: &[V3], u: f64) -> Option<(V3, V3)> {
    if cp.is_empty() {
        return None;
    }
    let mut pts = cp.to_vec();
    let n = pts.len() - 1;
    let mut der = V3::ZERO;
    for level in (1..=n).rev() {
        if level == 1 {
            der = (pts[1] - pts[0]) * n as f64;
        }
        for i in 0..level {
            pts[i] = pts[i] * (1.0 - u) + pts[i + 1] * u;
        }
    }
    Some((pts[0], der))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_knot_selects_the_right_segment_at_small_scales() {
        let h = 1e-18;
        let basis = KnotVector::new(1, 4, vec![0., 0., h, h, 2. * h, 2. * h]).unwrap();
        let controls = [0., 1., 3., 5.].map(|x| (V3::X * x, h));
        let curve = NurbsCurve::new(basis, controls.to_vec()).unwrap();
        for (t, x) in [(-h, 0.), (h / 2., 0.5), (h, 3.), (h * 1.5, 4.), (h * 3., 5.)] {
            assert!((curve.eval(t).x - x).abs() < 1e-12);
        }
        assert!(KnotVector::new(1, 2, vec![0., 1., 0., 1.]).is_none());
        assert!(KnotVector::bezier(2, 2).is_none());
    }
}
