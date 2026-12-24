//! Rational B-spline (NURBS) curves and tensor-product surfaces in model coordinates.
//!
//! Control points are kept in homogeneous form (x·w, y·w, z·w, w), so every algorithm that
//! works on non-rational splines (evaluation, knot insertion, splitting, degree elevation,
//! knot removal) works unchanged on rational ones. The algorithms follow Piegl & Tiller, "The
//! NURBS Book" (2nd ed.); the comments name the book's algorithm numbers.
//!
//! Besides the representation the module builds the exact NURBS forms of lines, circular and
//! elliptic arcs, extrusions, ruled surfaces, surfaces of revolution and skinned (lofted)
//! surfaces, and fits splines through points (global interpolation and least squares).

use super::linalg::Matrix;
use super::math::{BBox, Xform, V2, V3};
use super::quadrature::GaussRule;
use glam::DVec4;
use std::f64::consts::{FRAC_PI_2, TAU};

// =============================================================================================
// Knot vectors and basis functions
// =============================================================================================

/// A small table of rows, on the stack while it has at most N entries: splines are evaluated
/// millions of times, and fetching memory each time would take longer than the arithmetic.
pub struct Table<T, const N: usize> {
    width: usize,
    small: [T; N],
    large: Vec<T>,
}

impl<T: Copy + Default, const N: usize> Table<T, N> {
    fn new(rows: usize, width: usize) -> Self {
        let n = rows * width;
        Table { width, small: [T::default(); N], large: if n > N { vec![T::default(); n] } else { vec![] } }
    }
}

impl<T, const N: usize> std::ops::Index<usize> for Table<T, N> {
    type Output = [T];
    fn index(&self, row: usize) -> &[T] {
        let all: &[T] = if self.large.is_empty() { &self.small } else { &self.large };
        &all[row * self.width..(row + 1) * self.width]
    }
}

impl<T, const N: usize> std::ops::IndexMut<usize> for Table<T, N> {
    fn index_mut(&mut self, row: usize) -> &mut [T] {
        let all: &mut [T] = if self.large.is_empty() { &mut self.small } else { &mut self.large };
        &mut all[row * self.width..(row + 1) * self.width]
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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

    /// A clamped knot vector with evenly spaced interior knots on [0, 1].
    pub fn uniform(degree: usize, count: usize) -> Option<Self> {
        if degree == 0 || count <= degree {
            return None;
        }
        let inner = count - degree - 1;
        let mut k = vec![0.0; degree + 1];
        for i in 1..=inner {
            k.push(i as f64 / (inner + 1) as f64);
        }
        k.extend(std::iter::repeat_n(1.0, degree + 1));
        Self::new(degree, count, k)
    }

    /// The clamped knot vector for interpolation at the parameters `params` (averaging,
    /// NURBS Book eq. 9.8).
    pub fn averaged(degree: usize, params: &[f64]) -> Option<Self> {
        let n = params.len();
        if n <= degree || degree == 0 {
            return None;
        }
        let (a, b) = (params[0], params[n - 1]);
        let mut k = vec![a; degree + 1];
        for j in 1..n - degree {
            k.push(params[j..j + degree].iter().sum::<f64>() / degree as f64);
        }
        k.extend(std::iter::repeat_n(b, degree + 1));
        Self::new(degree, n, k)
    }

    pub fn degree(&self) -> usize {
        self.degree
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn domain(&self) -> (f64, f64) {
        (self.knots[self.degree], self.knots[self.count])
    }
    pub fn knots(&self) -> &[f64] {
        &self.knots
    }

    /// Whether the first and last degree + 1 knots coincide (the curve starts and ends at its
    /// end control points).
    pub fn is_clamped(&self) -> bool {
        let p = self.degree;
        let n = self.knots.len();
        self.knots[..=p].iter().all(|k| *k == self.knots[p]) && self.knots[n - p - 1..].iter().all(|k| *k == self.knots[n - p - 1])
    }

    /// How often t occurs in the knot vector.
    pub fn multiplicity(&self, t: f64) -> usize {
        self.knots.iter().filter(|k| **k == t).count()
    }

    /// The distinct knots inside the open domain with their multiplicities.
    pub fn interior(&self) -> Vec<(f64, usize)> {
        let (a, b) = self.domain();
        let mut out: Vec<(f64, usize)> = vec![];
        for &k in &self.knots {
            if k <= a || k >= b {
                continue;
            }
            match out.last_mut() {
                Some(l) if l.0 == k => l.1 += 1,
                _ => out.push((k, 1)),
            }
        }
        out
    }

    /// The parameter intervals between distinct knots inside the domain.
    pub fn spans(&self) -> Vec<(f64, f64)> {
        let (a, b) = self.domain();
        let mut cuts = vec![a];
        cuts.extend(self.interior().into_iter().map(|q| q.0));
        cuts.push(b);
        cuts.windows(2).map(|w| (w[0], w[1])).collect()
    }

    /// The knot span index i with knots[i] ≤ t < knots[i + 1] and a non-empty interval
    /// (NURBS Book A2.1); t is clamped to the domain.
    pub fn find_span(&self, t: f64) -> usize {
        let (a, b) = self.domain();
        let t = t.clamp(a, b);
        if t >= b {
            return self.knots.partition_point(|k| *k < b) - 1;
        }
        self.knots.partition_point(|k| *k <= t).saturating_sub(1).clamp(self.degree, self.count - 1)
    }

    /// The degree + 1 basis functions that are non-zero at t on span `span` (A2.2).
    pub fn basis(&self, span: usize, t: f64) -> Vec<f64> {
        let p = self.degree;
        let u = &self.knots;
        let mut n = vec![0.0; p + 1];
        let mut left = vec![0.0; p + 1];
        let mut right = vec![0.0; p + 1];
        n[0] = 1.0;
        for j in 1..=p {
            left[j] = t - u[span + 1 - j];
            right[j] = u[span + j] - t;
            let mut saved = 0.0;
            for r in 0..j {
                let den = right[r + 1] + left[j - r];
                let temp = if den == 0.0 { 0.0 } else { n[r] / den };
                n[r] = saved + right[r + 1] * temp;
                saved = left[j - r] * temp;
            }
            n[j] = saved;
        }
        n
    }

    /// The non-zero basis functions at t and their derivatives up to order `nd`:
    /// ders[k][j] is the k-th derivative of N_{span−p+j} (A2.3).
    pub fn ders_basis(&self, span: usize, t: f64, nd: usize) -> Table<f64, 24> {
        let p = self.degree;
        let u = &self.knots;
        let mut ndu = Table::<f64, 36>::new(p + 1, p + 1);
        let mut ends = Table::<f64, 12>::new(2, p + 1);
        ndu[0][0] = 1.0;
        for j in 1..=p {
            ends[0][j] = t - u[span + 1 - j];
            ends[1][j] = u[span + j] - t;
            let (left, right) = (&ends[0], &ends[1]);
            let mut saved = 0.0;
            for r in 0..j {
                ndu[j][r] = right[r + 1] + left[j - r];
                let temp = if ndu[j][r] == 0.0 { 0.0 } else { ndu[r][j - 1] / ndu[j][r] };
                ndu[r][j] = saved + right[r + 1] * temp;
                saved = left[j - r] * temp;
            }
            ndu[j][j] = saved;
        }
        let mut ders = Table::new(nd + 1, p + 1);
        for j in 0..=p {
            ders[0][j] = ndu[j][p];
        }
        let div = |a: f64, b: f64| if b == 0.0 { 0.0 } else { a / b };
        let mut a = Table::<f64, 12>::new(2, p + 1);
        for r in 0..=p {
            let (mut s1, mut s2) = (0usize, 1usize);
            a[0][0] = 1.0;
            for k in 1..=nd.min(p) {
                let mut d = 0.0;
                let rk = r as isize - k as isize;
                let pk = p - k;
                if r >= k {
                    a[s2][0] = div(a[s1][0], ndu[pk + 1][rk as usize]);
                    d = a[s2][0] * ndu[rk as usize][pk];
                }
                let j1: usize = if rk >= -1 { 1 } else { (-rk) as usize };
                let j2: usize = if (r as isize) - 1 <= pk as isize { k - 1 } else { p - r };
                for j in j1..=j2 {
                    let idx = (rk + j as isize) as usize;
                    a[s2][j] = div(a[s1][j] - a[s1][j - 1], ndu[pk + 1][idx]);
                    d += a[s2][j] * ndu[idx][pk];
                }
                if r <= pk {
                    a[s2][k] = div(-a[s1][k - 1], ndu[pk + 1][r]);
                    d += a[s2][k] * ndu[r][pk];
                }
                ders[k][r] = d;
                std::mem::swap(&mut s1, &mut s2);
            }
        }
        let mut f = p as f64;
        for k in 1..=nd.min(p) {
            for j in 0..=p {
                ders[k][j] *= f;
            }
            f *= (p - k) as f64;
        }
        ders
    }

    // Only the degree + 1 active controls contribute at a parameter.
    fn evaluate(&self, t: f64, mut control: impl FnMut(usize) -> DVec4) -> DVec4 {
        let (a, b) = self.domain();
        let t = t.clamp(a, b);
        let span = if t == b { self.knots.partition_point(|k| *k < b) - 1 } else { self.knots.partition_point(|k| *k <= t).saturating_sub(1).clamp(self.degree, self.count - 1) };
        let first = span - self.degree;
        let mut work = Table::<DVec4, 6>::new(1, self.degree + 1);
        let work = &mut work[0];
        work.iter_mut().zip(first..=span).for_each(|(w, i)| *w = control(i));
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

    /// The same knots mapped linearly onto [a, b].
    pub fn reparametrized(&self, a: f64, b: f64) -> KnotVector {
        let (a0, b0) = self.domain();
        let s = (b - a) / (b0 - a0);
        KnotVector { degree: self.degree, count: self.count, knots: self.knots.iter().map(|k| a + (k - a0) * s).collect() }
    }

    /// The knot vector of the reversed curve.
    pub fn reversed(&self) -> KnotVector {
        let (a, b) = (self.knots[0], *self.knots.last().unwrap());
        KnotVector { degree: self.degree, count: self.count, knots: self.knots.iter().rev().map(|k| a + b - k).collect() }
    }
}

fn homogeneous((point, weight): (V3, f64)) -> Option<DVec4> {
    let p = (point * weight).extend(weight);
    (weight > 0. && p.is_finite()).then_some(p)
}

#[inline]
fn project(p: DVec4) -> V3 {
    p.truncate() / p.w
}

fn binomial(n: usize, k: usize) -> f64 {
    let mut r = 1.0;
    for i in 0..k.min(n - k.min(n)) {
        r = r * (n - i) as f64 / (i + 1) as f64;
    }
    if k > n {
        0.0
    } else {
        r
    }
}

// ---------------------------------------------------------------------------------------------
// Algorithms on homogeneous control polygons (shared by curves and surface rows / columns)
// ---------------------------------------------------------------------------------------------

/// Inserts t r times (A5.1). Returns the new knots and controls; r is capped so the
/// multiplicity does not exceed the degree.
fn insert_knot_raw(kv: &KnotVector, pw: &[DVec4], t: f64, r: usize) -> (KnotVector, Vec<DVec4>) {
    let p = kv.degree;
    let u = &kv.knots;
    // the span with u[k] ≤ t < u[k + 1] over the whole knot vector (not clamped to the
    // domain: clamping inserts at the domain ends of unclamped curves)
    let s = kv.multiplicity(t).min(p);
    let k = u.partition_point(|x| *x <= t).saturating_sub(1).clamp(p, u.len() - p - 2 + s);
    let r = r.min(p - s);
    if r == 0 {
        return (kv.clone(), pw.to_vec());
    }
    let n = kv.count - 1;
    let mut uq = Vec::with_capacity(u.len() + r);
    uq.extend_from_slice(&u[..=k]);
    uq.extend(std::iter::repeat_n(t, r));
    uq.extend_from_slice(&u[k + 1..]);
    let mut qw = vec![DVec4::ZERO; kv.count + r];
    qw[..=k - p].copy_from_slice(&pw[..=k - p]);
    qw[k - s + r..=n + r].copy_from_slice(&pw[k - s..=n]);
    let mut rw: Vec<DVec4> = (0..=p - s).map(|i| pw[k - p + i]).collect();
    let mut l = 0;
    for j in 1..=r {
        l = k - p + j;
        for i in 0..=p - j - s {
            let den = u[i + k + 1] - u[l + i];
            let alpha = if den == 0.0 { 0.0 } else { (t - u[l + i]) / den };
            rw[i] = rw[i + 1] * alpha + rw[i] * (1.0 - alpha);
        }
        qw[l] = rw[0];
        qw[k + r - j - s] = rw[p - j - s];
    }
    if l + 1 < k - s {
        qw[l + 1..k - s].copy_from_slice(&rw[1..k - s - l]);
    }
    (KnotVector { degree: p, count: kv.count + r, knots: uq }, qw)
}

/// Removes the interior knot t up to `num` times while the curve moves by at most `tol`
/// (A5.8). Returns the new knots, controls and how often t was removed.
fn remove_knot_raw(kv: &KnotVector, pw: &[DVec4], t: f64, num: usize, tol: f64) -> (KnotVector, Vec<DVec4>, usize) {
    let p = kv.degree as isize;
    let mut u = kv.knots.clone();
    let mut pw = pw.to_vec();
    let s = kv.multiplicity(t) as isize;
    if s == 0 {
        return (kv.clone(), pw, 0);
    }
    // r: index of the last occurrence of t
    let r = (u.iter().rposition(|k| *k == t).unwrap()) as isize;
    let n = kv.count as isize - 1;
    let m = n + p + 1;
    let ord = p + 1;
    let fout = (2 * r - s - p) / 2;
    let mut last = r - s;
    let mut first = r - p;
    let mut temp = vec![DVec4::ZERO; (2 * p + 1) as usize];
    let dist = |a: DVec4, b: DVec4| (a - b).length();
    let mut tt: isize = 0;
    while tt < num as isize {
        let off = first - 1;
        if off < 0 || last + 1 > n {
            break;
        }
        temp[0] = pw[off as usize];
        temp[(last + 1 - off) as usize] = pw[(last + 1) as usize];
        let (mut i, mut j) = (first, last);
        let (mut ii, mut jj) = (1isize, last - off);
        let mut remflag = false;
        while j - i > tt {
            let alfi = (t - u[i as usize]) / (u[(i + ord + tt) as usize] - u[i as usize]);
            let alfj = (t - u[(j - tt) as usize]) / (u[(j + ord) as usize] - u[(j - tt) as usize]);
            temp[ii as usize] = (pw[i as usize] - temp[(ii - 1) as usize] * (1.0 - alfi)) / alfi;
            temp[jj as usize] = (pw[j as usize] - temp[(jj + 1) as usize] * alfj) / (1.0 - alfj);
            i += 1;
            ii += 1;
            j -= 1;
            jj -= 1;
        }
        if j - i < tt {
            if dist(temp[(ii - 1) as usize], temp[(jj + 1) as usize]) <= tol {
                remflag = true;
            }
        } else {
            let alfi = (t - u[i as usize]) / (u[(i + ord + tt) as usize] - u[i as usize]);
            if dist(pw[i as usize], temp[(ii + tt + 1) as usize] * alfi + temp[(ii - 1) as usize] * (1.0 - alfi)) <= tol {
                remflag = true;
            }
        }
        if !remflag {
            break;
        }
        let (mut i, mut j) = (first, last);
        while j - i > tt {
            pw[i as usize] = temp[(i - off) as usize];
            pw[j as usize] = temp[(j - off) as usize];
            i += 1;
            j -= 1;
        }
        first -= 1;
        last += 1;
        tt += 1;
    }
    if tt == 0 {
        return (kv.clone(), pw, 0);
    }
    for k in r + 1..=m {
        u[(k - tt) as usize] = u[k as usize];
    }
    u.truncate((m + 1 - tt) as usize);
    let mut j = fout;
    let mut i = j;
    for k in 1..tt {
        if k % 2 == 1 {
            i += 1;
        } else {
            j -= 1;
        }
    }
    for k in i + 1..=n {
        pw[j as usize] = pw[k as usize];
        j += 1;
    }
    pw.truncate((n + 1 - tt) as usize);
    (KnotVector { degree: kv.degree, count: kv.count - tt as usize, knots: u }, pw, tt as usize)
}

/// Splits the polygon into Bézier segments (each interior knot raised to multiplicity p).
fn bezier_segments_raw(kv: &KnotVector, pw: &[DVec4]) -> Vec<(f64, f64, Vec<DVec4>)> {
    let (kv, pw) = clamp_raw(kv, pw);
    let p = kv.degree;
    let mut cur = (kv.clone(), pw.clone());
    for (t, m) in kv.interior() {
        if m < p {
            cur = insert_knot_raw(&cur.0, &cur.1, t, p - m);
        }
    }
    let spans = cur.0.spans();
    spans.iter().enumerate().map(|(s, (a, b))| (*a, *b, cur.1[s * p..=s * p + p].to_vec())).collect()
}

/// The same curve with clamped end knots (inserting the domain ends p times).
fn clamp_raw(kv: &KnotVector, pw: &[DVec4]) -> (KnotVector, Vec<DVec4>) {
    if kv.is_clamped() {
        return (kv.clone(), pw.to_vec());
    }
    let p = kv.degree;
    let (a, b) = kv.domain();
    let (mut k, mut q) = (kv.clone(), pw.to_vec());
    let ma = k.multiplicity(a);
    if ma < p {
        (k, q) = insert_knot_raw(&k, &q, a, p - ma);
    }
    let mb = k.multiplicity(b);
    if mb < p {
        (k, q) = insert_knot_raw(&k, &q, b, p - mb);
    }
    // drop what lies before a and after b
    let below = k.knots.iter().filter(|x| **x < a).count();
    let mut knots = k.knots.clone();
    let mut ctrl = q;
    if below > 0 {
        knots.drain(..below - 1);
        knots[0] = a;
        ctrl.drain(..below - 1);
    }
    let above = knots.iter().filter(|x| **x > b).count();
    if above > 0 {
        let len = knots.len();
        knots.truncate(len - (above - 1));
        let l = knots.len();
        knots[l - 1] = b;
        let cl = ctrl.len();
        ctrl.truncate(cl - (above - 1));
    }
    let count = ctrl.len();
    (KnotVector { degree: p, count, knots }, ctrl)
}

/// Raises the degree by one (Bézier decomposition, elevation of each segment, knot removal).
fn elevate_raw(kv: &KnotVector, pw: &[DVec4]) -> (KnotVector, Vec<DVec4>) {
    let p = kv.degree;
    let interior = kv.interior();
    let segs = bezier_segments_raw(kv, pw);
    let q = p + 1;
    let mut ctrl: Vec<DVec4> = vec![];
    let mut knots: Vec<f64> = vec![];
    for (si, (a, b, seg)) in segs.iter().enumerate() {
        // elevate: Q_i = i/(p+1)·P_{i−1} + (1 − i/(p+1))·P_i
        let mut e = vec![DVec4::ZERO; q + 1];
        e[0] = seg[0];
        e[q] = seg[p];
        for i in 1..q {
            let f = i as f64 / q as f64;
            e[i] = seg[i - 1] * f + seg[i] * (1.0 - f);
        }
        if si == 0 {
            knots.extend(std::iter::repeat_n(*a, q + 1));
            ctrl.extend(e);
        } else {
            knots.extend(std::iter::repeat_n(*a, q));
            ctrl.extend(e.into_iter().skip(1));
        }
        if si + 1 == segs.len() {
            knots.extend(std::iter::repeat_n(*b, q + 1));
        }
    }
    let mut kv2 = KnotVector { degree: q, count: ctrl.len(), knots };
    let mut pts = ctrl;
    // restore the original continuity: an interior knot of multiplicity m becomes m + 1
    let scale = pts.iter().map(|x| x.length()).fold(1.0, f64::max);
    for (t, m) in interior {
        let extra = q.saturating_sub(m + 1);
        if extra > 0 {
            let (k2, p2, _) = remove_knot_raw(&kv2, &pts, t, extra, 1e-10 * scale);
            kv2 = k2;
            pts = p2;
        }
    }
    (kv2, pts)
}

/// Least-squares / interpolation solve: points (homogeneous or not) at `params` with basis
/// `kv`, returning the control points.
fn interpolate_raw(kv: &KnotVector, params: &[f64], pts: &[DVec4]) -> Option<Vec<DVec4>> {
    let n = pts.len();
    let mut a = Matrix::zeros(n, kv.count);
    for (r, &t) in params.iter().enumerate() {
        let span = kv.find_span(t);
        let b = kv.basis(span, t);
        for (j, v) in b.iter().enumerate() {
            a[(r, span - kv.degree + j)] = *v;
        }
    }
    let mut out = vec![DVec4::ZERO; kv.count];
    if n == kv.count {
        let lu = a.lu()?;
        for c in 0..4 {
            let rhs: Vec<f64> = pts.iter().map(|p| p[c]).collect();
            let x = lu.solve(&rhs);
            for i in 0..kv.count {
                out[i][c] = x[i];
            }
        }
    } else {
        let qr = a.qr();
        for c in 0..4 {
            let rhs: Vec<f64> = pts.iter().map(|p| p[c]).collect();
            let x = qr.solve(&rhs)?;
            for i in 0..kv.count {
                out[i][c] = x[i];
            }
        }
    }
    Some(out)
}

/// Chord-length (power 1) or centripetal (power ½) parameters on [0, 1].
pub fn chord_params(pts: &[V3], power: f64) -> Vec<f64> {
    let n = pts.len();
    if n < 2 {
        return vec![0.0; n];
    }
    let d: Vec<f64> = pts.windows(2).map(|w| (w[1] - w[0]).length().powf(power)).collect();
    let total: f64 = d.iter().sum();
    if total <= 0.0 {
        return (0..n).map(|i| i as f64 / (n - 1) as f64).collect();
    }
    let mut out = vec![0.0];
    let mut acc = 0.0;
    for x in &d[..n - 2] {
        acc += x;
        out.push(acc / total);
    }
    out.push(1.0);
    out
}

// =============================================================================================
// Curves
// =============================================================================================

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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

    /// A non-rational B-spline.
    pub fn bspline(basis: KnotVector, points: &[V3]) -> Option<Self> {
        Self::new(basis, points.iter().map(|p| (*p, 1.0)).collect())
    }

    fn from_raw(basis: KnotVector, points: Vec<DVec4>) -> Self {
        debug_assert_eq!(basis.count, points.len());
        Self { basis, points }
    }

    pub fn domain(&self) -> (f64, f64) {
        self.basis.domain()
    }
    pub fn knots(&self) -> &[f64] {
        self.basis.knots()
    }
    pub fn basis(&self) -> &KnotVector {
        &self.basis
    }
    pub fn degree(&self) -> usize {
        self.basis.degree
    }
    pub fn count(&self) -> usize {
        self.basis.count
    }

    /// Control points and weights.
    pub fn controls(&self) -> Vec<(V3, f64)> {
        self.points.iter().map(|p| (project(*p), p.w)).collect()
    }

    /// The control points (without weights).
    pub fn control_points(&self) -> Vec<V3> {
        self.points.iter().map(|p| project(*p)).collect()
    }

    pub fn weights(&self) -> Vec<f64> {
        self.points.iter().map(|p| p.w).collect()
    }

    pub fn is_rational(&self) -> bool {
        let w0 = self.points[0].w;
        self.points.iter().any(|p| (p.w - w0).abs() > 1e-14 * w0.abs())
    }

    pub fn eval(&self, t: f64) -> V3 {
        let p = self.basis.evaluate(t, |i| self.points[i]);
        p.truncate() / p.w
    }

    /// The point and its derivatives up to order n: ders[k] = d^k C / dt^k (A3.2 on the
    /// homogeneous curve, then the quotient rule A4.2).
    pub fn derivs(&self, t: f64, n: usize) -> Vec<V3> {
        let (a, b) = self.domain();
        let t = t.clamp(a, b);
        let p = self.degree();
        let span = self.basis.find_span(t);
        let nd = self.basis.ders_basis(span, t, n);
        let mut aw = vec![DVec4::ZERO; n + 1];
        for k in 0..=n.min(p) {
            for j in 0..=p {
                aw[k] += self.points[span - p + j] * nd[k][j];
            }
        }
        let mut ck = vec![V3::ZERO; n + 1];
        let w0 = aw[0].w;
        for k in 0..=n {
            let mut v = aw[k].truncate();
            for i in 1..=k {
                v -= ck[k - i] * (binomial(k, i) * aw[i].w);
            }
            ck[k] = v / w0;
        }
        ck
    }

    /// dC/dt.
    pub fn deriv(&self, t: f64) -> V3 {
        self.derivs(t, 1)[1]
    }

    /// The unit tangent (the next non-zero derivative where the first vanishes).
    pub fn tangent(&self, t: f64) -> V3 {
        let d = self.derivs(t, 2);
        let v = if d[1].length_squared() > 1e-28 { d[1] } else { d[2] };
        v.normalize_or_zero()
    }

    /// Curvature |C' × C''| / |C'|³.
    pub fn curvature(&self, t: f64) -> f64 {
        let d = self.derivs(t, 2);
        let l = d[1].length();
        if l < 1e-300 {
            return 0.0;
        }
        d[1].cross(d[2]).length() / (l * l * l)
    }

    /// Frenet frame (tangent, normal, binormal); the normal is undefined on straight pieces
    /// and then chosen perpendicular to the tangent.
    pub fn frenet(&self, t: f64) -> (V3, V3, V3) {
        let d = self.derivs(t, 2);
        let tg = d[1].normalize_or_zero();
        let b = d[1].cross(d[2]);
        let b = if b.length_squared() > 1e-24 * d[1].length_squared().powi(2).max(1e-300) { b.normalize() } else { tg.any_orthonormal_vector() };
        (tg, b.cross(tg), b)
    }

    /// Box around the control points (contains the curve).
    pub fn bbox(&self) -> BBox {
        let mut b = BBox::default();
        for p in &self.points {
            b.add(project(*p));
        }
        b
    }

    pub fn reverse(&self) -> NurbsCurve {
        NurbsCurve::from_raw(self.basis.reversed(), self.points.iter().rev().copied().collect())
    }

    /// The same curve on the parameter interval [a, b].
    pub fn reparametrized(&self, a: f64, b: f64) -> NurbsCurve {
        NurbsCurve::from_raw(self.basis.reparametrized(a, b), self.points.clone())
    }

    /// The curve moved by an affine map (exact: NURBS are affinely invariant).
    pub fn transformed(&self, x: &Xform) -> NurbsCurve {
        let pts = self.points.iter().map(|p| (x.point(project(*p)) * p.w).extend(p.w)).collect();
        NurbsCurve::from_raw(self.basis.clone(), pts)
    }

    /// Inserts the knot t up to r times (the shape does not change).
    pub fn insert_knot(&self, t: f64, r: usize) -> NurbsCurve {
        let (a, b) = self.domain();
        if t <= a || t >= b {
            return self.clone();
        }
        let (kv, pw) = insert_knot_raw(&self.basis, &self.points, t, r);
        NurbsCurve::from_raw(kv, pw)
    }

    /// Inserts every knot of the list (knot refinement by repeated insertion).
    pub fn refine(&self, knots: &[f64]) -> NurbsCurve {
        let mut c = self.clone();
        for &t in knots {
            let (a, b) = c.domain();
            if t > a && t < b {
                let (kv, pw) = insert_knot_raw(&c.basis, &c.points, t, 1);
                c = NurbsCurve::from_raw(kv, pw);
            }
        }
        c
    }

    /// Removes the knot t up to `num` times where the curve moves by at most `tol`.
    /// Returns the curve and the number removed.
    pub fn remove_knot(&self, t: f64, num: usize, tol: f64) -> (NurbsCurve, usize) {
        let (kv, pw, n) = remove_knot_raw(&self.basis, &self.points, t, num, tol);
        (NurbsCurve::from_raw(kv, pw), n)
    }

    /// The same curve with clamped ends.
    pub fn clamped(&self) -> NurbsCurve {
        let (kv, pw) = clamp_raw(&self.basis, &self.points);
        NurbsCurve::from_raw(kv, pw)
    }

    /// The two pieces before and after t (None when t is not inside the domain).
    pub fn split(&self, t: f64) -> Option<(NurbsCurve, NurbsCurve)> {
        let (a, b) = self.domain();
        if t <= a || t >= b {
            return None;
        }
        let c = self.clamped();
        let p = c.degree();
        let s = c.basis.multiplicity(t);
        let (kv, pw) = if s < p { insert_knot_raw(&c.basis, &c.points, t, p - s) } else { (c.basis.clone(), c.points.clone()) };
        let below = kv.knots.iter().filter(|k| **k < t).count();
        let above = kv.knots.iter().filter(|k| **k > t).count();
        let mut lk: Vec<f64> = kv.knots[..below].to_vec();
        lk.extend(std::iter::repeat_n(t, p + 1));
        let mut rk: Vec<f64> = vec![t; p + 1];
        rk.extend_from_slice(&kv.knots[kv.knots.len() - above..]);
        let left = NurbsCurve::from_raw(KnotVector { degree: p, count: below, knots: lk }, pw[..below].to_vec());
        let right = NurbsCurve::from_raw(KnotVector { degree: p, count: above, knots: rk }, pw[below - 1..].to_vec());
        Some((left, right))
    }

    /// The piece between t0 and t1 (in order of the parameter).
    pub fn subcurve(&self, t0: f64, t1: f64) -> NurbsCurve {
        let (lo, hi) = (t0.min(t1), t0.max(t1));
        let mut c = self.clamped();
        if let Some((_, r)) = c.split(lo) {
            c = r;
        }
        if let Some((l, _)) = c.split(hi) {
            c = l;
        }
        c
    }

    /// The Bézier segments of the curve: (t0, t1, control points with weights).
    pub fn bezier_segments(&self) -> Vec<(f64, f64, Vec<(V3, f64)>)> {
        bezier_segments_raw(&self.basis, &self.points).into_iter().map(|(a, b, s)| (a, b, s.into_iter().map(|p| (project(p), p.w)).collect())).collect()
    }

    /// The same curve with its degree raised by one.
    pub fn elevate_degree(&self) -> NurbsCurve {
        let (kv, pw) = elevate_raw(&self.basis, &self.points);
        NurbsCurve::from_raw(kv, pw)
    }

    /// The same curve raised to degree `q` (no change when it is already that high).
    pub fn with_degree(&self, q: usize) -> NurbsCurve {
        let mut c = self.clone();
        while c.degree() < q {
            c = c.elevate_degree();
        }
        c
    }

    /// Length of the piece from t0 to t1 (Gauss quadrature per knot span).
    pub fn length_between(&self, t0: f64, t1: f64) -> f64 {
        let (lo, hi) = (t0.min(t1), t0.max(t1));
        let g = GaussRule::cached(12);
        let mut total = 0.0;
        for (a, b) in self.basis.spans() {
            let (a, b) = (a.max(lo), b.min(hi));
            if b <= a {
                continue;
            }
            // subdivide each span a few times so strongly curved rational spans stay accurate
            let k = 4;
            for i in 0..k {
                let (x0, x1) = (a + (b - a) * i as f64 / k as f64, a + (b - a) * (i + 1) as f64 / k as f64);
                total += g.integrate(|t| self.deriv(t).length(), x0, x1);
            }
        }
        total
    }

    pub fn length(&self) -> f64 {
        let (a, b) = self.domain();
        self.length_between(a, b)
    }

    /// The parameter at arc length s from the start (Newton on the length function).
    pub fn param_at_length(&self, s: f64) -> f64 {
        let (a, b) = self.domain();
        let total = self.length();
        if s <= 0.0 {
            return a;
        }
        if s >= total {
            return b;
        }
        let mut t = a + (b - a) * s / total;
        let (mut lo, mut hi) = (a, b);
        for _ in 0..50 {
            let f = self.length_between(a, t) - s;
            if f.abs() < 1e-12 * (1.0 + total) {
                break;
            }
            if f > 0.0 {
                hi = t;
            } else {
                lo = t;
            }
            let d = self.deriv(t).length();
            let nt = if d > 1e-300 { t - f / d } else { f64::NAN };
            t = if nt.is_finite() && nt > lo && nt < hi { nt } else { 0.5 * (lo + hi) };
        }
        t
    }

    /// The parameter, point and distance of the point of the curve closest to q (sampling
    /// every span, then Newton on (C − q)·C' = 0, A6.4 style).
    pub fn closest(&self, q: V3) -> (f64, V3, f64) {
        let (a, b) = self.domain();
        let per = (self.degree() * 4).max(8);
        let mut best = (a, f64::INFINITY);
        for (s0, s1) in self.basis.spans() {
            for i in 0..=per {
                let t = s0 + (s1 - s0) * i as f64 / per as f64;
                let d = (self.eval(t) - q).length_squared();
                if d < best.1 {
                    best = (t, d);
                }
            }
        }
        let mut t = best.0;
        for _ in 0..30 {
            let d = self.derivs(t, 2);
            let r = d[0] - q;
            let f = r.dot(d[1]);
            let df = d[2].dot(r) + d[1].length_squared();
            if df.abs() < 1e-300 {
                break;
            }
            let nt = (t - f / df).clamp(a, b);
            if (nt - t).abs() < 1e-15 * (1.0 + (b - a)) {
                t = nt;
                break;
            }
            t = nt;
        }
        let p = self.eval(t);
        (t, p, (p - q).length())
    }

    /// Points along the curve no further than `tol` from it (recursive chord subdivision).
    pub fn tessellate(&self, tol: f64) -> Vec<(f64, V3)> {
        let mut out = vec![];
        let p = self.degree();
        for (a, b) in self.basis.spans() {
            let k = p.max(1) + 1;
            for i in 0..k {
                let t0 = a + (b - a) * i as f64 / k as f64;
                let t1 = a + (b - a) * (i + 1) as f64 / k as f64;
                if out.is_empty() {
                    out.push((t0, self.eval(t0)));
                }
                self.subdivide(t0, t1, self.eval(t0), self.eval(t1), tol, 0, &mut out);
            }
        }
        out
    }

    fn subdivide(&self, t0: f64, t1: f64, p0: V3, p1: V3, tol: f64, depth: usize, out: &mut Vec<(f64, V3)>) {
        let tm = 0.5 * (t0 + t1);
        let pm = self.eval(tm);
        // distance of the curve's midpoint (and quarter points) from the chord
        let chord = |p: V3| {
            let (c, _) = super::math::closest_on_segment(p, p0, p1);
            (p - c).length()
        };
        let q1 = self.eval(0.5 * (t0 + tm));
        let q3 = self.eval(0.5 * (tm + t1));
        let err = chord(pm).max(chord(q1)).max(chord(q3));
        if err <= tol || depth >= 20 {
            out.push((t1, p1));
            return;
        }
        self.subdivide(t0, tm, p0, pm, tol, depth + 1, out);
        self.subdivide(tm, t1, pm, p1, tol, depth + 1, out);
    }

    // -----------------------------------------------------------------------------------------
    // Constructors
    // -----------------------------------------------------------------------------------------

    /// The straight segment from a to b on [0, 1].
    pub fn line(a: V3, b: V3) -> NurbsCurve {
        NurbsCurve::bspline(KnotVector::bezier(1, 2).unwrap(), &[a, b]).unwrap()
    }

    /// The degree-1 curve through the points, parameterised by chord length on [0, 1].
    pub fn polyline(pts: &[V3]) -> Option<NurbsCurve> {
        if pts.len() < 2 {
            return None;
        }
        let params = chord_params(pts, 1.0);
        let mut k = vec![0.0];
        k.extend_from_slice(&params);
        k.push(1.0);
        // repeated points would give equal knots: fall back to uniform spacing
        let kv = KnotVector::new(1, pts.len(), k).or_else(|| KnotVector::uniform(1, pts.len()))?;
        NurbsCurve::bspline(kv, pts)
    }

    /// A Bézier curve on [0, 1].
    pub fn from_bezier(cp: &[V3]) -> Option<NurbsCurve> {
        if cp.len() < 2 {
            return None;
        }
        NurbsCurve::bspline(KnotVector::bezier(cp.len() - 1, cp.len())?, cp)
    }

    /// The exact elliptic arc c + cos θ·rx·x + sin θ·ry·y for θ from a0 to a1, as a rational
    /// quadratic with at most a quarter turn per segment (A7.1), on [0, 1].
    pub fn ellipse_arc(c: V3, x: V3, y: V3, rx: f64, ry: f64, a0: f64, a1: f64) -> Option<NurbsCurve> {
        let mut theta = a1 - a0;
        if theta.abs() < 1e-14 || rx <= 0.0 || ry <= 0.0 {
            return None;
        }
        if theta.abs() > TAU {
            theta = TAU * theta.signum();
        }
        let narcs = ((theta.abs() / FRAC_PI_2) - 1e-9).ceil().max(1.0) as usize;
        let dtheta = theta / narcs as f64;
        let w1 = (dtheta / 2.0).cos();
        let at = |a: f64, s: f64| c + x * (rx * s * a.cos()) + y * (ry * s * a.sin());
        let mut pts: Vec<(V3, f64)> = vec![(at(a0, 1.0), 1.0)];
        let mut angle = a0;
        for _ in 0..narcs {
            let mid = angle + dtheta / 2.0;
            angle += dtheta;
            // the middle control point lies where the end tangents meet: at 1/cos(dθ/2)
            pts.push((at(mid, 1.0 / w1), w1));
            pts.push((at(angle, 1.0), 1.0));
        }
        let mut knots = vec![0.0; 3];
        for i in 1..narcs {
            let k = i as f64 / narcs as f64;
            knots.push(k);
            knots.push(k);
        }
        knots.extend([1.0; 3]);
        NurbsCurve::new(KnotVector::new(2, pts.len(), knots)?, pts)
    }

    /// The exact circular arc c + r·(cos θ·x + sin θ·y), θ from a0 to a1, on [0, 1].
    pub fn circle_arc(c: V3, x: V3, y: V3, r: f64, a0: f64, a1: f64) -> Option<NurbsCurve> {
        Self::ellipse_arc(c, x, y, r, r, a0, a1)
    }

    /// The full circle (four rational quadratic quarter arcs).
    pub fn circle(c: V3, x: V3, y: V3, r: f64) -> Option<NurbsCurve> {
        Self::circle_arc(c, x, y, r, 0.0, TAU)
    }

    /// The rational quadratic through p0 and p2 whose tangents meet at p1, with weight w on
    /// the middle point (w < 1 ellipse, w = 1 parabola, w > 1 hyperbola).
    pub fn conic(p0: V3, p1: V3, p2: V3, w: f64) -> Option<NurbsCurve> {
        NurbsCurve::new(KnotVector::bezier(2, 3)?, vec![(p0, 1.0), (p1, w), (p2, 1.0)])
    }

    /// The spline of degree p through the points (global interpolation, A9.1) with centripetal
    /// parameters; tangents at the ends can be prescribed.
    pub fn interpolate(pts: &[V3], degree: usize) -> Option<NurbsCurve> {
        let n = pts.len();
        if n < 2 {
            return None;
        }
        let p = degree.min(n - 1).max(1);
        let params = chord_params(pts, 0.5);
        if params.windows(2).any(|w| w[1] <= w[0]) {
            return None;
        }
        let kv = KnotVector::averaged(p, &params)?;
        let hp: Vec<DVec4> = pts.iter().map(|q| q.extend(1.0)).collect();
        let ctrl = interpolate_raw(&kv, &params, &hp)?;
        Some(NurbsCurve::from_raw(kv, ctrl))
    }

    /// Interpolation with prescribed end tangents (derivatives with respect to the [0, 1]
    /// parameter; A9.2 style: two extra control points).
    pub fn interpolate_tangents(pts: &[V3], degree: usize, d0: V3, d1: V3) -> Option<NurbsCurve> {
        let n = pts.len();
        if n < 2 {
            return None;
        }
        let p = degree.max(2).min(n + 1);
        let params = chord_params(pts, 0.5);
        if params.windows(2).any(|w| w[1] <= w[0]) {
            return None;
        }
        // knots: average over the parameters padded with the end values (n + 2 controls)
        let mut padded = vec![0.0];
        padded.extend_from_slice(&params);
        padded.push(1.0);
        let m = n + 2;
        let mut k = vec![0.0; p + 1];
        for j in 1..m - p {
            let lo = j.saturating_sub(1);
            let win = &padded[lo..(lo + p).min(padded.len())];
            k.push(win.iter().sum::<f64>() / win.len() as f64);
        }
        k.extend(std::iter::repeat_n(1.0, p + 1));
        let kv = KnotVector::new(p, m, k)?;
        let mut a = Matrix::zeros(m, m);
        let mut rows: Vec<V3> = vec![];
        for (r, &t) in params.iter().enumerate() {
            let span = kv.find_span(t);
            let b = kv.basis(span, t);
            for (j, v) in b.iter().enumerate() {
                a[(r, span - p + j)] = *v;
            }
            rows.push(pts[r]);
        }
        for (r, (t, d)) in [(0.0, d0), (1.0, d1)].into_iter().enumerate() {
            let span = kv.find_span(t);
            let b = kv.ders_basis(span, t, 1);
            for j in 0..=p {
                a[(n + r, span - p + j)] = b[1][j];
            }
            rows.push(d);
        }
        let lu = a.lu()?;
        let mut ctrl = vec![V3::ZERO; m];
        for c in 0..3 {
            let rhs: Vec<f64> = rows.iter().map(|q| q[c]).collect();
            let x = lu.solve(&rhs);
            for i in 0..m {
                ctrl[i][c] = x[i];
            }
        }
        NurbsCurve::bspline(kv, &ctrl)
    }

    /// The least-squares spline of degree p with `count` control points through the points;
    /// the first and last points are met exactly (A9.7).
    pub fn approximate(pts: &[V3], degree: usize, count: usize) -> Option<NurbsCurve> {
        let m = pts.len();
        if m < 2 || count < 2 || count > m {
            return None;
        }
        if count == m {
            return Self::interpolate(pts, degree);
        }
        let p = degree.min(count - 1).max(1);
        let params = chord_params(pts, 1.0);
        // knots: eq. 9.68
        let n = count - 1;
        let d = m as f64 / (n - p + 1) as f64;
        let mut k = vec![0.0; p + 1];
        for j in 1..=n - p {
            let i = (j as f64 * d).floor() as usize;
            let alpha = j as f64 * d - i as f64;
            let i = i.min(m - 1).max(1);
            k.push((1.0 - alpha) * params[i - 1] + alpha * params[i]);
        }
        k.extend(std::iter::repeat_n(1.0, p + 1));
        let kv = KnotVector::new(p, count, k)?;
        // unknowns: the inner control points P1 … P(n−1)
        let (p0, pn) = (pts[0], pts[m - 1]);
        let inner = n - 1;
        if inner == 0 {
            return NurbsCurve::bspline(kv, &[p0, pn]);
        }
        let mut a = Matrix::zeros(m - 2, inner);
        let mut rhs: Vec<V3> = vec![];
        for (r, k) in (1..m - 1).enumerate() {
            let t = params[k];
            let span = kv.find_span(t);
            let b = kv.basis(span, t);
            let mut full = vec![0.0; count];
            for (j, v) in b.iter().enumerate() {
                full[span - p + j] = *v;
            }
            for c in 0..inner {
                a[(r, c)] = full[c + 1];
            }
            rhs.push(pts[k] - p0 * full[0] - pn * full[n]);
        }
        let qr = a.qr();
        let mut ctrl = vec![V3::ZERO; count];
        ctrl[0] = p0;
        ctrl[n] = pn;
        for c in 0..3 {
            let col: Vec<f64> = rhs.iter().map(|q| q[c]).collect();
            let x = qr.solve(&col)?;
            for i in 0..inner {
                ctrl[i + 1][c] = x[i];
            }
        }
        NurbsCurve::bspline(kv, &ctrl)
    }
}

/// Brings curves to one degree, one parameter interval [0, 1] and one knot vector, so their
/// control polygons correspond point for point (for ruled and skinned surfaces).
pub fn make_compatible(curves: &[NurbsCurve]) -> Vec<NurbsCurve> {
    if curves.is_empty() {
        return vec![];
    }
    let q = curves.iter().map(|c| c.degree()).max().unwrap();
    let mut cs: Vec<NurbsCurve> = curves.iter().map(|c| c.clamped().with_degree(q).reparametrized(0.0, 1.0)).collect();
    // the union of interior knots, each with its largest multiplicity
    let mut all: Vec<(f64, usize)> = vec![];
    for c in &cs {
        for (t, m) in c.basis.interior() {
            match all.iter_mut().find(|x| (x.0 - t).abs() < 1e-12) {
                Some(x) => x.1 = x.1.max(m),
                None => all.push((t, m)),
            }
        }
    }
    all.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    for c in &mut cs {
        for &(t, m) in &all {
            // snap to an existing knot that is numerically equal
            let have = c.basis.knots.iter().copied().find(|k| (k - t).abs() < 1e-12);
            let tt = have.unwrap_or(t);
            let cur = c.basis.multiplicity(tt);
            if cur < m {
                let (kv, pw) = insert_knot_raw(&c.basis, &c.points, tt, m - cur);
                *c = NurbsCurve::from_raw(kv, pw);
            }
        }
        // identical knot values for every curve
        for k in &mut c.basis.knots {
            if let Some(x) = all.iter().find(|x| (x.0 - *k).abs() < 1e-12) {
                *k = x.0;
            }
        }
    }
    cs
}

// =============================================================================================
// Surfaces
// =============================================================================================

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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

    fn from_raw(u: KnotVector, v: KnotVector, points: Vec<DVec4>) -> Self {
        debug_assert_eq!(points.len(), u.count * v.count);
        Self { u, v, points }
    }

    pub fn domain(&self) -> ((f64, f64), (f64, f64)) {
        (self.u.domain(), self.v.domain())
    }
    pub fn basis_u(&self) -> &KnotVector {
        &self.u
    }
    pub fn basis_v(&self) -> &KnotVector {
        &self.v
    }
    pub fn degrees(&self) -> (usize, usize) {
        (self.u.degree, self.v.degree)
    }
    pub fn counts(&self) -> (usize, usize) {
        (self.u.count, self.v.count)
    }

    pub fn control(&self, i: usize, j: usize) -> (V3, f64) {
        let p = self.points[i * self.v.count + j];
        (project(p), p.w)
    }

    pub fn rows(&self) -> Vec<Vec<(V3, f64)>> {
        (0..self.u.count).map(|i| (0..self.v.count).map(|j| self.control(i, j)).collect()).collect()
    }

    pub fn eval(&self, u: f64, v: f64) -> V3 {
        let p = self.u.evaluate(u, |i| self.v.evaluate(v, |j| self.points[i * self.v.count + j]));
        p.truncate() / p.w
    }

    /// Partial derivatives: skl[k][l] = ∂^(k+l) S / ∂u^k ∂v^l for k + l ≤ d, d at most 2
    /// (A3.6, A4.4).
    pub fn derivs(&self, u: f64, v: f64, d: usize) -> [[V3; 3]; 3] {
        assert!(d <= 2);
        let ((u0, u1), (v0, v1)) = self.domain();
        let (u, v) = (u.clamp(u0, u1), v.clamp(v0, v1));
        let (p, q) = (self.u.degree, self.v.degree);
        let su = self.u.find_span(u);
        let sv = self.v.find_span(v);
        let nu = self.u.ders_basis(su, u, d);
        let nv = self.v.ders_basis(sv, v, d);
        let mut aw = [[DVec4::ZERO; 3]; 3];
        for k in 0..=d.min(p) {
            let mut temp = Table::<DVec4, 6>::new(1, q + 1);
            let temp = &mut temp[0];
            for s in 0..=q {
                for r in 0..=p {
                    temp[s] += self.points[(su - p + r) * self.v.count + sv - q + s] * nu[k][r];
                }
            }
            for l in 0..=(d - k).min(q) {
                for s in 0..=q {
                    aw[k][l] += temp[s] * nv[l][s];
                }
            }
        }
        let w = aw[0][0].w;
        let mut skl = [[V3::ZERO; 3]; 3];
        for k in 0..=d {
            for l in 0..=d - k {
                let mut val = aw[k][l].truncate();
                for j in 1..=l {
                    val -= skl[k][l - j] * (binomial(l, j) * aw[0][j].w);
                }
                for i in 1..=k {
                    val -= skl[k - i][l] * (binomial(k, i) * aw[i][0].w);
                    let mut v2 = V3::ZERO;
                    for j in 1..=l {
                        v2 += skl[k - i][l - j] * (binomial(l, j) * aw[i][j].w);
                    }
                    val -= v2 * binomial(k, i);
                }
                skl[k][l] = val / w;
            }
        }
        skl
    }

    /// Unit normal along Su × Sv (from second derivatives where that vanishes, as at a pole).
    pub fn normal(&self, u: f64, v: f64) -> V3 {
        let d = self.derivs(u, v, 1);
        let n = d[1][0].cross(d[0][1]);
        if n.length_squared() > 1e-24 * (d[1][0].length_squared() * d[0][1].length_squared()).max(1e-300) {
            return n.normalize();
        }
        // degenerate: nudge towards the domain centre
        let ((u0, u1), (v0, v1)) = self.domain();
        let (uc, vc) = (0.5 * (u0 + u1), 0.5 * (v0 + v1));
        let e = 1e-6;
        let (u2, v2) = (u + (uc - u).signum() * e * (u1 - u0), v + (vc - v).signum() * e * (v1 - v0));
        let d = self.derivs(u2, v2, 1);
        d[1][0].cross(d[0][1]).normalize_or_zero()
    }

    /// Gaussian and mean curvature at (u, v) from the fundamental forms.
    pub fn curvatures(&self, u: f64, v: f64) -> (f64, f64) {
        let d = self.derivs(u, v, 2);
        let (su, sv) = (d[1][0], d[0][1]);
        let n = su.cross(sv).normalize_or_zero();
        let (e, f, g) = (su.dot(su), su.dot(sv), sv.dot(sv));
        let (l, m, nn) = (d[2][0].dot(n), d[1][1].dot(n), d[0][2].dot(n));
        let den = e * g - f * f;
        if den.abs() < 1e-300 {
            return (0.0, 0.0);
        }
        ((l * nn - m * m) / den, (e * nn - 2.0 * f * m + g * l) / (2.0 * den))
    }

    /// The curve of constant u (running along v).
    pub fn iso_u(&self, u: f64) -> NurbsCurve {
        let vc = self.v.count;
        let pts = (0..vc).map(|j| self.u.evaluate(u, |i| self.points[i * vc + j])).collect();
        NurbsCurve::from_raw(self.v.clone(), pts)
    }

    /// The curve of constant v (running along u).
    pub fn iso_v(&self, v: f64) -> NurbsCurve {
        let vc = self.v.count;
        let pts = (0..self.u.count).map(|i| self.v.evaluate(v, |j| self.points[i * vc + j])).collect();
        NurbsCurve::from_raw(self.u.clone(), pts)
    }

    /// The same surface with u and v exchanged.
    pub fn swapped(&self) -> NurbsSurface {
        let (uc, vc) = (self.u.count, self.v.count);
        let pts = (0..vc).flat_map(|j| (0..uc).map(move |i| (i, j))).map(|(i, j)| self.points[i * vc + j]).collect();
        NurbsSurface::from_raw(self.v.clone(), self.u.clone(), pts)
    }

    /// The point the surface runs together in at the start and at the end of v, where it does
    /// (as at the tip of a cone): u means nothing there.
    pub fn poles_v(&self) -> [Option<V3>; 2] {
        let (uc, vc) = (self.u.count, self.v.count);
        let at = |j: usize| {
            let p = project(self.points[j]);
            (1..uc).all(|i| project(self.points[i * vc + j]).distance(p) <= 1e-9 * (1.0 + p.length())).then_some(p)
        };
        if self.v.is_clamped() { [at(0), at(vc - 1)] } else { [None, None] }
    }

    /// Whether the surface runs together at an end of u and at none of v: it has to be swapped
    /// to have its poles where those of the other surfaces are.
    pub fn has_pole_in_u(&self) -> bool {
        self.poles_v() == [None, None] && self.swapped().poles_v() != [None, None]
    }

    /// The same surface over [0, 1]² with a pole at an end of v rather than of u. Files give
    /// any parameters (a fillet of 0.7 mm over 0.0007 of u), and steps and tolerances in the
    /// parameters need to know their size. The normal turns over when `has_pole_in_u`.
    pub fn conditioned(&self) -> NurbsSurface {
        let s = if self.has_pole_in_u() { self.swapped() } else { self.clone() };
        NurbsSurface { u: s.u.reparametrized(0.0, 1.0), v: s.v.reparametrized(0.0, 1.0), points: s.points }
    }

    /// The surface with u reversed (flips the normal).
    pub fn reversed_u(&self) -> NurbsSurface {
        let (uc, vc) = (self.u.count, self.v.count);
        let pts = (0..uc).rev().flat_map(|i| (0..vc).map(move |j| (i, j))).map(|(i, j)| self.points[i * vc + j]).collect();
        NurbsSurface::from_raw(self.u.reversed(), self.v.clone(), pts)
    }

    pub fn transformed(&self, x: &Xform) -> NurbsSurface {
        let pts = self.points.iter().map(|p| (x.point(project(*p)) * p.w).extend(p.w)).collect();
        NurbsSurface::from_raw(self.u.clone(), self.v.clone(), pts)
    }

    pub fn bbox(&self) -> BBox {
        let mut b = BBox::default();
        for p in &self.points {
            b.add(project(*p));
        }
        b
    }

    /// Inserts u-knot t r times.
    pub fn insert_knot_u(&self, t: f64, r: usize) -> NurbsSurface {
        let ((a, b), _) = self.domain();
        if t <= a || t >= b {
            return self.clone();
        }
        let vc = self.v.count;
        let mut new_u = None;
        let mut cols: Vec<Vec<DVec4>> = vec![];
        for j in 0..vc {
            let col: Vec<DVec4> = (0..self.u.count).map(|i| self.points[i * vc + j]).collect();
            let (kv, pw) = insert_knot_raw(&self.u, &col, t, r);
            new_u = Some(kv);
            cols.push(pw);
        }
        let ku = new_u.unwrap();
        let pts = (0..ku.count).flat_map(|i| cols.iter().map(move |c| c[i])).collect();
        NurbsSurface::from_raw(ku, self.v.clone(), pts)
    }

    /// Inserts v-knot t r times.
    pub fn insert_knot_v(&self, t: f64, r: usize) -> NurbsSurface {
        self.swapped().insert_knot_u(t, r).swapped()
    }

    /// The patch over [u0, u1] × [v0, v1] (in parameter order), clamped, keeping the
    /// original parameters.
    pub fn subpatch(&self, u0: f64, u1: f64, v0: f64, v1: f64) -> NurbsSurface {
        let along_u = |s: &NurbsSurface, a: f64, b: f64| -> NurbsSurface {
            let vc = s.v.count;
            let mut ku = None;
            let mut cols = vec![];
            for j in 0..vc {
                let col: Vec<DVec4> = (0..s.u.count).map(|i| s.points[i * vc + j]).collect();
                let c = NurbsCurve::from_raw(s.u.clone(), col).subcurve(a, b);
                ku = Some(c.basis.clone());
                cols.push(c.points);
            }
            let ku = ku.unwrap();
            let pts = (0..ku.count).flat_map(|i| cols.iter().map(move |c| c[i])).collect();
            NurbsSurface::from_raw(ku, s.v.clone(), pts)
        };
        let s = along_u(self, u0, u1);
        along_u(&s.swapped(), v0, v1).swapped()
    }

    /// The parameters, point and distance of the point of the surface closest to q (grid
    /// sampling, then Newton on (S − q)·Su = (S − q)·Sv = 0, A6.5 style).
    pub fn closest(&self, q: V3) -> (f64, f64, V3, f64) {
        self.closest_among(q, &self.start_points())
    }

    /// Points spread over the surface to start the search for the closest one from; worth
    /// keeping when many points are projected.
    pub fn start_points(&self) -> Vec<(V2, V3)> {
        let su = self.u.spans();
        let sv = self.v.spans();
        let per = 6;
        let mut out = vec![];
        for (n, (a, b)) in su.iter().enumerate() {
            for i in (n > 0) as usize..=per {
                let u = a + (b - a) * i as f64 / per as f64;
                for (m, (c, d)) in sv.iter().enumerate() {
                    for j in (m > 0) as usize..=per {
                        let v = c + (d - c) * j as f64 / per as f64;
                        out.push((V2::new(u, v), self.eval(u, v)));
                    }
                }
            }
        }
        out
    }

    /// `closest` from the nearest of the surface's `start_points`.
    pub fn closest_among(&self, q: V3, starts: &[(V2, V3)]) -> (f64, f64, V3, f64) {
        let mut best = (V2::new(self.domain().0 .0, self.domain().1 .0), f64::INFINITY);
        for (uv, p) in starts {
            let d = (*p - q).length_squared();
            if d < best.1 {
                best = (*uv, d);
            }
        }
        self.closest_from(q, best.0)
    }

    /// The point near (u, v) where the surface is closest to q, by Newton steps from there.
    pub fn closest_from(&self, q: V3, start: V2) -> (f64, f64, V3, f64) {
        let ((u0, u1), (v0, v1)) = self.domain();
        let (mut u, mut v) = (start.x.clamp(u0, u1), start.y.clamp(v0, v1));
        for _ in 0..40 {
            let d = self.derivs(u, v, 2);
            let r = d[0][0] - q;
            let (su, sv) = (d[1][0], d[0][1]);
            let f = r.dot(su);
            let g = r.dot(sv);
            let j00 = su.length_squared() + r.dot(d[2][0]);
            let j01 = su.dot(sv) + r.dot(d[1][1]);
            let j11 = sv.length_squared() + r.dot(d[0][2]);
            let det = j00 * j11 - j01 * j01;
            if det.abs() < 1e-300 {
                break;
            }
            let du = (f * j11 - g * j01) / det;
            let dv = (j00 * g - j01 * f) / det;
            let nu = (u - du).clamp(u0, u1);
            let nv = (v - dv).clamp(v0, v1);
            let moved = (nu - u).abs() + (nv - v).abs();
            u = nu;
            v = nv;
            if moved < 1e-15 * (1.0 + (u1 - u0) + (v1 - v0)) {
                break;
            }
        }
        let p = self.eval(u, v);
        (u, v, p, (p - q).length())
    }

    /// Surface area by Gauss quadrature over every knot span.
    pub fn area(&self) -> f64 {
        let g = GaussRule::cached(8);
        let mut total = 0.0;
        for (a, b) in self.u.spans() {
            for (c, d) in self.v.spans() {
                for (u, wu) in g.mapped(a, b) {
                    for (v, wv) in g.mapped(c, d) {
                        let dd = self.derivs(u, v, 1);
                        total += wu * wv * dd[1][0].cross(dd[0][1]).length();
                    }
                }
            }
        }
        total
    }

    /// A grid of points and normals: nu × nv samples per knot span, rows along v.
    pub fn grid(&self, nu: usize, nv: usize) -> (Vec<f64>, Vec<f64>, Vec<Vec<(V3, V3)>>) {
        let ps = |kv: &KnotVector, n: usize| -> Vec<f64> {
            let mut out = vec![];
            for (a, b) in kv.spans() {
                for i in 0..n.max(1) {
                    out.push(a + (b - a) * i as f64 / n.max(1) as f64);
                }
            }
            out.push(kv.domain().1);
            out
        };
        let us = ps(&self.u, nu);
        let vs = ps(&self.v, nv);
        let rows = us.iter().map(|&u| vs.iter().map(|&v| (self.eval(u, v), self.normal(u, v))).collect()).collect();
        (us, vs, rows)
    }

    // -----------------------------------------------------------------------------------------
    // Constructors
    // -----------------------------------------------------------------------------------------

    /// The bilinear patch through four corners: S(0,0) = p00, S(1,0) = p10, S(0,1) = p01.
    pub fn bilinear(p00: V3, p10: V3, p01: V3, p11: V3) -> NurbsSurface {
        let k = KnotVector::bezier(1, 2).unwrap();
        NurbsSurface::new(k.clone(), k, vec![vec![(p00, 1.0), (p01, 1.0)], vec![(p10, 1.0), (p11, 1.0)]]).unwrap()
    }

    /// The curve swept straight along d: S(u, v) = C(v) + u·d, u ∈ [0, 1].
    pub fn extrusion(c: &NurbsCurve, d: V3) -> NurbsSurface {
        let k = KnotVector::bezier(1, 2).unwrap();
        let a = c.points.clone();
        let b: Vec<DVec4> = c.points.iter().map(|p| *p + (d * p.w).extend(0.0)).collect();
        let pts = a.into_iter().chain(b).collect();
        NurbsSurface::from_raw(k, c.basis.clone(), pts)
    }

    /// The ruled surface between two curves: S(u, v) = (1 − u)·A(v) + u·B(v).
    pub fn ruled(a: &NurbsCurve, b: &NurbsCurve) -> NurbsSurface {
        let cs = make_compatible(&[a.clone(), b.clone()]);
        let k = KnotVector::bezier(1, 2).unwrap();
        let pts = cs[0].points.iter().chain(cs[1].points.iter()).copied().collect();
        NurbsSurface::from_raw(k, cs[0].basis.clone(), pts)
    }

    /// The surface swept by turning the profile about the axis (point o, unit direction z)
    /// through `angle` (A8.1): u runs around the axis on [0, 1], v along the profile.
    pub fn revolution(profile: &NurbsCurve, o: V3, z: V3, angle: f64) -> Option<NurbsSurface> {
        let z = z.normalize_or_zero();
        if z == V3::ZERO {
            return None;
        }
        let theta = angle.clamp(-TAU, TAU);
        let narcs = ((theta.abs() / FRAC_PI_2) - 1e-9).ceil().max(1.0) as usize;
        let dtheta = theta / narcs as f64;
        let wm = (dtheta / 2.0).cos();
        let mut uk = vec![0.0; 3];
        for i in 1..narcs {
            let k = i as f64 / narcs as f64;
            uk.push(k);
            uk.push(k);
        }
        uk.extend([1.0; 3]);
        let ucount = 2 * narcs + 1;
        let ku = KnotVector::new(2, ucount, uk)?;
        let vc = profile.count();
        let mut pts = vec![DVec4::ZERO; ucount * vc];
        for (j, (p, w)) in profile.controls().into_iter().enumerate() {
            let c = o + z * (p - o).dot(z);
            let xv = p - c;
            let r = xv.length();
            let (x, y) = if r > 1e-14 {
                let x = xv / r;
                (x, z.cross(x))
            } else {
                (z.any_orthonormal_vector(), z.cross(z.any_orthonormal_vector()))
            };
            let at = |a: f64, s: f64| c + (x * a.cos() + y * a.sin()) * (r * s);
            let mut angle = 0.0;
            pts[j] = (at(0.0, 1.0) * w).extend(w);
            for k in 0..narcs {
                let mid = angle + dtheta / 2.0;
                angle += dtheta;
                let wmid = w * wm;
                pts[(2 * k + 1) * vc + j] = (at(mid, 1.0 / wm) * wmid).extend(wmid);
                pts[(2 * k + 2) * vc + j] = (at(angle, 1.0) * w).extend(w);
            }
        }
        Some(NurbsSurface::from_raw(ku, profile.basis.clone(), pts))
    }

    /// The surface through the section curves (skinning): the sections become iso-curves of
    /// constant u, interpolated across with degree `degree_u` (A10.3 style).
    pub fn loft(sections: &[NurbsCurve], degree_u: usize) -> Option<NurbsSurface> {
        let k = sections.len();
        if k < 2 {
            return None;
        }
        let cs = make_compatible(sections);
        let vc = cs[0].count();
        let p = degree_u.min(k - 1).max(1);
        // u parameters: average of the chord-length parameters of every control column
        let mut params = vec![0.0; k];
        let mut used = 0;
        for j in 0..vc {
            let col: Vec<V3> = cs.iter().map(|c| project(c.points[j])).collect();
            let total: f64 = col.windows(2).map(|w| (w[1] - w[0]).length()).sum();
            if total <= 0.0 {
                continue;
            }
            used += 1;
            let mut acc = 0.0;
            for i in 1..k {
                acc += (col[i] - col[i - 1]).length();
                params[i] += acc / total;
            }
        }
        if used == 0 {
            return None;
        }
        for x in &mut params {
            *x /= used as f64;
        }
        params[k - 1] = 1.0;
        if params.windows(2).any(|w| w[1] <= w[0]) {
            return None;
        }
        let ku = KnotVector::averaged(p, &params)?;
        let mut pts = vec![DVec4::ZERO; k * vc];
        for j in 0..vc {
            let col: Vec<DVec4> = cs.iter().map(|c| c.points[j]).collect();
            let ctrl = interpolate_raw(&ku, &params, &col)?;
            for (i, q) in ctrl.into_iter().enumerate() {
                pts[i * vc + j] = q;
            }
        }
        // weights must stay positive for the projection to make sense
        if pts.iter().any(|p| p.w <= 0.0) {
            return None;
        }
        Some(NurbsSurface::from_raw(ku, cs[0].basis.clone(), pts))
    }

    /// The surface interpolating a grid of points (rows along v): degree p in u, q in v.
    pub fn interpolate_grid(rows: &[Vec<V3>], p: usize, q: usize) -> Option<NurbsSurface> {
        let nu = rows.len();
        let nv = rows.first()?.len();
        if nu < 2 || nv < 2 || rows.iter().any(|r| r.len() != nv) {
            return None;
        }
        let (p, q) = (p.min(nu - 1).max(1), q.min(nv - 1).max(1));
        let avg = |lines: Vec<Vec<V3>>| -> Vec<f64> {
            let n = lines[0].len();
            let mut acc = vec![0.0; n];
            for l in &lines {
                for (i, x) in chord_params(l, 0.5).into_iter().enumerate() {
                    acc[i] += x;
                }
            }
            acc.into_iter().map(|x| x / lines.len() as f64).collect()
        };
        let pv = avg(rows.to_vec());
        let pu = avg((0..nv).map(|j| rows.iter().map(|r| r[j]).collect()).collect());
        let kv = KnotVector::averaged(q, &pv)?;
        let ku = KnotVector::averaged(p, &pu)?;
        // interpolate each row along v, then each resulting column along u
        let mut tmp = vec![vec![DVec4::ZERO; nv]; nu];
        for (i, r) in rows.iter().enumerate() {
            let h: Vec<DVec4> = r.iter().map(|x| x.extend(1.0)).collect();
            tmp[i] = interpolate_raw(&kv, &pv, &h)?;
        }
        let mut pts = vec![DVec4::ZERO; nu * nv];
        for j in 0..nv {
            let col: Vec<DVec4> = (0..nu).map(|i| tmp[i][j]).collect();
            let c = interpolate_raw(&ku, &pu, &col)?;
            for i in 0..nu {
                pts[i * nv + j] = c[i];
            }
        }
        Some(NurbsSurface::from_raw(ku, kv, pts))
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
    use std::f64::consts::PI;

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

    fn wavy() -> NurbsCurve {
        let kv = KnotVector::new(3, 7, vec![0.0, 0.0, 0.0, 0.0, 0.3, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0]).unwrap();
        let pts = vec![
            (V3::new(0.0, 0.0, 0.0), 1.0),
            (V3::new(1.0, 2.0, 0.0), 0.7),
            (V3::new(2.0, -1.0, 1.0), 1.3),
            (V3::new(3.0, 1.0, 0.5), 1.0),
            (V3::new(4.0, 3.0, -1.0), 2.0),
            (V3::new(5.0, 0.0, 0.0), 0.9),
            (V3::new(6.0, 1.0, 2.0), 1.0),
        ];
        NurbsCurve::new(kv, pts).unwrap()
    }

    fn same_curve(a: &NurbsCurve, b: &NurbsCurve, tol: f64) {
        let (t0, t1) = a.domain();
        for i in 0..=50 {
            let t = t0 + (t1 - t0) * i as f64 / 50.0;
            let d = (a.eval(t) - b.eval(t)).length();
            assert!(d < tol, "t={} d={}", t, d);
        }
    }

    #[test]
    fn basis_functions_partition_unity_and_derivatives_match() {
        let kv = KnotVector::new(3, 7, vec![0.0, 0.0, 0.0, 0.0, 0.3, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0]).unwrap();
        for i in 0..=40 {
            let t = i as f64 / 40.0;
            let s = kv.find_span(t);
            let b = kv.basis(s, t);
            assert!((b.iter().sum::<f64>() - 1.0).abs() < 1e-14);
            let d = kv.ders_basis(s, t, 2);
            for j in 0..4 {
                assert!((d[0][j] - b[j]).abs() < 1e-14);
            }
            assert!(d[1].iter().sum::<f64>().abs() < 1e-11);
            assert!(d[2].iter().sum::<f64>().abs() < 1e-9);
        }
    }

    #[test]
    fn derivatives_match_finite_differences() {
        let c = wavy();
        for &t in &[0.05, 0.2, 0.31, 0.45, 0.7, 0.95] {
            let d = c.derivs(t, 2);
            assert!((d[0] - c.eval(t)).length() < 1e-12);
            let h = 1e-6;
            let fd1 = (c.eval(t + h) - c.eval(t - h)) / (2.0 * h);
            let fd2 = (c.eval(t + h) - 2.0 * c.eval(t) + c.eval(t - h)) / (h * h);
            assert!((d[1] - fd1).length() < 1e-5 * (1.0 + fd1.length()), "{} {:?} {:?}", t, d[1], fd1);
            assert!((d[2] - fd2).length() < 1e-2 * (1.0 + fd2.length()), "{} {:?} {:?}", t, d[2], fd2);
        }
    }

    #[test]
    fn knot_insertion_and_removal_keep_the_shape() {
        let c = wavy();
        let d = c.insert_knot(0.4, 2);
        assert_eq!(d.count(), c.count() + 2);
        same_curve(&c, &d, 1e-12);
        let (e, n) = d.remove_knot(0.4, 2, 1e-9);
        assert_eq!(n, 2);
        assert_eq!(e.count(), c.count());
        same_curve(&c, &e, 1e-9);
        // a knot that carries shape cannot be removed
        let (_, n) = c.remove_knot(0.3, 1, 1e-9);
        assert_eq!(n, 0);
        let r = c.refine(&[0.1, 0.2, 0.8]);
        same_curve(&c, &r, 1e-12);
    }

    #[test]
    fn splitting_and_segments() {
        let c = wavy();
        let (a, b) = c.split(0.37).unwrap();
        assert!((a.eval(0.37) - c.eval(0.37)).length() < 1e-12);
        assert!((b.eval(0.37) - c.eval(0.37)).length() < 1e-12);
        for &t in &[0.1, 0.2, 0.3] {
            assert!((a.eval(t) - c.eval(t)).length() < 1e-12);
        }
        for &t in &[0.5, 0.8, 1.0] {
            assert!((b.eval(t) - c.eval(t)).length() < 1e-12);
        }
        let segs = c.bezier_segments();
        assert_eq!(segs.len(), 3);
        for (t0, t1, s) in &segs {
            let pts: Vec<V3> = s.iter().map(|q| q.0).collect();
            let ws: Vec<f64> = s.iter().map(|q| q.1).collect();
            let seg = NurbsCurve::new(KnotVector::bezier(3, 4).unwrap().reparametrized(*t0, *t1), pts.into_iter().zip(ws).collect()).unwrap();
            let tm = 0.5 * (t0 + t1);
            assert!((seg.eval(tm) - c.eval(tm)).length() < 1e-12);
        }
        let sub = c.subcurve(0.2, 0.6);
        assert_eq!(sub.domain(), (0.2, 0.6));
        assert!((sub.eval(0.45) - c.eval(0.45)).length() < 1e-12);
        let rev = c.reverse();
        assert!((rev.eval(0.25) - c.eval(0.75)).length() < 1e-12);
    }

    #[test]
    fn degree_elevation_keeps_the_shape() {
        let c = wavy();
        let e = c.elevate_degree();
        assert_eq!(e.degree(), 4);
        same_curve(&c, &e, 1e-9);
        // interior knot 0.3 (mult 1) → 2, 0.5 (mult 2) → 3: 7 + 1 (per span: 3) + 2 = ...
        assert_eq!(e.basis().multiplicity(0.3), 2);
        assert_eq!(e.basis().multiplicity(0.5), 3);
        let e2 = c.with_degree(6);
        assert_eq!(e2.degree(), 6);
        same_curve(&c, &e2, 1e-8);
    }

    #[test]
    fn exact_circles_and_conics() {
        let c = NurbsCurve::circle(V3::new(1.0, 2.0, 3.0), V3::X, V3::Y, 5.0).unwrap();
        assert!(c.is_rational());
        for i in 0..=100 {
            let p = c.eval(i as f64 / 100.0);
            assert!(((p - V3::new(1.0, 2.0, 3.0)).length() - 5.0).abs() < 1e-12);
            assert!((c.curvature(i as f64 / 100.0) - 0.2).abs() < 1e-9);
        }
        assert!((c.length() - TAU * 5.0).abs() < 1e-8, "{}", c.length());
        let arc = NurbsCurve::circle_arc(V3::ZERO, V3::X, V3::Y, 2.0, 0.0, PI / 3.0).unwrap();
        assert!((arc.eval(1.0) - V3::new(1.0, 3f64.sqrt(), 0.0)).length() < 1e-12);
        assert!((arc.length() - 2.0 * PI / 3.0).abs() < 1e-10);
        let e = NurbsCurve::ellipse_arc(V3::ZERO, V3::X, V3::Y, 3.0, 1.0, 0.0, TAU).unwrap();
        for i in 0..=40 {
            let p = e.eval(i as f64 / 40.0);
            assert!(((p.x / 3.0).powi(2) + p.y * p.y - 1.0).abs() < 1e-12);
        }
        let parab = NurbsCurve::conic(V3::new(-1.0, 1.0, 0.0), V3::new(0.0, -1.0, 0.0), V3::new(1.0, 1.0, 0.0), 1.0).unwrap();
        for i in 0..=10 {
            let p = parab.eval(i as f64 / 10.0);
            assert!((p.y - p.x * p.x).abs() < 1e-12);
        }
    }

    #[test]
    fn length_and_arc_length_parameters() {
        let l = NurbsCurve::line(V3::ZERO, V3::new(3.0, 4.0, 0.0));
        assert!((l.length() - 5.0).abs() < 1e-14);
        let c = wavy();
        let total = c.length();
        let t = c.param_at_length(total * 0.3);
        assert!((c.length_between(0.0, t) - total * 0.3).abs() < 1e-9 * total);
    }

    #[test]
    fn closest_points() {
        let c = NurbsCurve::circle(V3::ZERO, V3::X, V3::Y, 2.0).unwrap();
        let (_, p, d) = c.closest(V3::new(3.0, 3.0, 1.0));
        assert!((p - V3::new(2f64.sqrt(), 2f64.sqrt(), 0.0)).length() < 1e-9);
        assert!((d - (((3.0 * 2f64.sqrt() - 2.0).powi(2)) + 1.0).sqrt()).abs() < 1e-9);
        let w = wavy();
        let q = w.eval(0.42) + w.frenet(0.42).1 * 0.01;
        let (t, _, d) = w.closest(q);
        assert!((t - 0.42).abs() < 1e-4 && d <= 0.01 + 1e-9, "{} {}", t, d);
    }

    #[test]
    fn interpolation_and_approximation() {
        let pts: Vec<V3> = (0..12).map(|i| {
            let a = i as f64 * 0.5;
            V3::new(a, a.sin(), (0.5 * a).cos())
        }).collect();
        for p in 1..=4 {
            let c = NurbsCurve::interpolate(&pts, p).unwrap();
            let params = chord_params(&pts, 0.5);
            for (q, t) in pts.iter().zip(&params) {
                assert!((c.eval(*t) - *q).length() < 1e-10, "degree {}", p);
            }
        }
        let c = NurbsCurve::interpolate_tangents(&pts, 3, V3::new(1.0, 1.0, 0.0) * 6.0, V3::X * 6.0).unwrap();
        assert!((c.eval(0.0) - pts[0]).length() < 1e-10 && (c.eval(1.0) - pts[11]).length() < 1e-10);
        assert!((c.deriv(0.0) - V3::new(6.0, 6.0, 0.0)).length() < 1e-8);
        let dense: Vec<V3> = (0..200).map(|i| {
            let a = i as f64 / 199.0 * 2.0 * PI;
            V3::new(a, a.sin(), 0.0)
        }).collect();
        let ap = NurbsCurve::approximate(&dense, 3, 12).unwrap();
        assert_eq!(ap.count(), 12);
        assert!((ap.eval(0.0) - dense[0]).length() < 1e-12 && (ap.eval(1.0) - dense[199]).length() < 1e-12);
        let worst = dense.iter().map(|p| ap.closest(*p).2).fold(0.0, f64::max);
        assert!(worst < 1e-2, "{}", worst);
    }

    #[test]
    fn tessellation_respects_tolerance() {
        let c = NurbsCurve::circle(V3::ZERO, V3::X, V3::Y, 10.0).unwrap();
        let pts = c.tessellate(0.01);
        assert!(pts.len() > 40 && pts.len() < 200, "{}", pts.len());
        for w in pts.windows(2) {
            let m = (w[0].1 + w[1].1) * 0.5;
            assert!(10.0 - m.length() < 0.0101);
        }
    }

    #[test]
    fn surfaces_evaluate_and_differentiate() {
        let s = NurbsSurface::bilinear(V3::ZERO, V3::X, V3::Y, V3::new(1.0, 1.0, 1.0));
        assert!((s.eval(0.5, 0.5) - V3::new(0.5, 0.5, 0.25)).length() < 1e-14);
        let d = s.derivs(0.3, 0.6, 2);
        assert!((d[1][0] - V3::new(1.0, 0.0, 0.6)).length() < 1e-12);
        assert!((d[0][1] - V3::new(0.0, 1.0, 0.3)).length() < 1e-12);
        assert!((d[1][1] - V3::new(0.0, 0.0, 1.0)).length() < 1e-12);
        let prof = NurbsCurve::line(V3::new(2.0, 0.0, 0.0), V3::new(2.0, 0.0, 5.0));
        let cyl = NurbsSurface::revolution(&prof, V3::ZERO, V3::Z, TAU).unwrap();
        for i in 0..=8 {
            for j in 0..=4 {
                let (u, v) = (i as f64 / 8.0, j as f64 / 4.0);
                let p = cyl.eval(u, v);
                assert!(((p.x * p.x + p.y * p.y).sqrt() - 2.0).abs() < 1e-12);
                assert!((p.z - 5.0 * v).abs() < 1e-12);
                let n = cyl.normal(u, v);
                let radial = V3::new(p.x, p.y, 0.0).normalize();
                assert!(n.dot(radial).abs() > 1.0 - 1e-9);
                let (k, h) = cyl.curvatures(u, v);
                assert!(k.abs() < 1e-8 && (h.abs() - 0.25).abs() < 1e-8, "{} {}", k, h);
            }
        }
        assert!((cyl.area() - TAU * 2.0 * 5.0).abs() < 1e-8);
        // a sphere by revolving a half circle
        let half = NurbsCurve::circle_arc(V3::ZERO, V3::Z, V3::X, 3.0, -PI, 0.0).unwrap();
        let half = half.reverse();
        let sph = NurbsSurface::revolution(&half, V3::ZERO, V3::Z, TAU).unwrap();
        for i in 0..=6 {
            for j in 0..=6 {
                let p = sph.eval(i as f64 / 6.0, j as f64 / 6.0);
                assert!((p.length() - 3.0).abs() < 1e-12);
            }
        }
        assert!((sph.area() - 4.0 * PI * 9.0).abs() < 1e-6, "{}", sph.area());
        let (k, _) = sph.curvatures(0.3, 0.4);
        assert!((k - 1.0 / 9.0).abs() < 1e-8);
    }

    #[test]
    fn surface_operations() {
        let half = NurbsCurve::circle_arc(V3::ZERO, V3::X, V3::Z, 3.0, 0.0, PI / 2.0).unwrap();
        let s = NurbsSurface::revolution(&half, V3::ZERO, V3::Z, PI).unwrap();
        let s2 = s.insert_knot_u(0.37, 1).insert_knot_v(0.6, 2);
        for i in 0..=5 {
            for j in 0..=5 {
                let (u, v) = (i as f64 / 5.0, j as f64 / 5.0);
                assert!((s.eval(u, v) - s2.eval(u, v)).length() < 1e-12);
            }
        }
        let iso = s.iso_u(0.3);
        assert!((iso.eval(0.7) - s.eval(0.3, 0.7)).length() < 1e-12);
        let iso = s.iso_v(0.2);
        assert!((iso.eval(0.9) - s.eval(0.9, 0.2)).length() < 1e-12);
        let sw = s.swapped();
        assert!((sw.eval(0.2, 0.9) - s.eval(0.9, 0.2)).length() < 1e-12);
        let q = V3::new(4.0, 1.0, 2.0);
        let (_, _, p, d) = s.closest(q);
        assert!((p.length() - 3.0).abs() < 1e-9);
        assert!((d - (q.length() - 3.0)).abs() < 1e-8, "{}", d);
    }

    #[test]
    fn ruled_extruded_and_lofted() {
        let a = NurbsCurve::line(V3::ZERO, V3::X * 4.0);
        let b = NurbsCurve::circle_arc(V3::new(2.0, 0.0, 3.0), V3::X, V3::Y, 2.0, PI, TAU).unwrap();
        let r = NurbsSurface::ruled(&a, &b);
        assert!((r.eval(0.0, 0.0) - V3::ZERO).length() < 1e-12);
        assert!((r.eval(1.0, 1.0) - V3::new(4.0, 0.0, 3.0)).length() < 1e-12);
        let e = NurbsSurface::extrusion(&b, V3::Z * 2.0);
        assert!((e.eval(1.0, 0.5) - (b.eval(0.5) + V3::Z * 2.0)).length() < 1e-12);
        let sections: Vec<NurbsCurve> = (0..4).map(|k| NurbsCurve::circle(V3::Z * k as f64, V3::X, V3::Y, 1.0 + 0.2 * k as f64).unwrap()).collect();
        let l = NurbsSurface::loft(&sections, 3).unwrap();
        // the sections are iso-curves; find the u of each by projecting a point
        for (k, s) in sections.iter().enumerate() {
            let p = s.eval(0.3);
            let (_, _, q, d) = l.closest(p);
            assert!(d < 1e-8, "section {} {:?} {:?}", k, p, q);
        }
        let grid: Vec<Vec<V3>> = (0..5).map(|i| (0..6).map(|j| V3::new(i as f64, j as f64, ((i * j) as f64 * 0.3).sin())).collect()).collect();
        let g = NurbsSurface::interpolate_grid(&grid, 3, 3).unwrap();
        for row in &grid {
            for p in row {
                assert!(g.closest(*p).3 < 1e-8);
            }
        }
    }

    #[test]
    fn compatible_curves_share_knots() {
        let a = NurbsCurve::line(V3::ZERO, V3::X);
        let b = wavy();
        let c = NurbsCurve::circle(V3::ZERO, V3::X, V3::Y, 1.0).unwrap();
        let cs = make_compatible(&[a.clone(), b.clone(), c.clone()]);
        assert!(cs.iter().all(|x| x.degree() == 3));
        assert!(cs.windows(2).all(|w| w[0].knots() == w[1].knots()));
        for (orig, comp) in [a, b, c].iter().zip(&cs) {
            let (t0, t1) = orig.domain();
            for i in 0..=20 {
                let s = i as f64 / 20.0;
                let t = t0 + (t1 - t0) * s;
                assert!((orig.eval(t) - comp.eval(s)).length() < 1e-8);
            }
        }
    }

    #[test]
    fn unclamped_curves_clamp() {
        let kv = KnotVector::new(2, 5, vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]).unwrap();
        let pts: Vec<V3> = (0..5).map(|i| V3::new(i as f64, (i * i) as f64 * 0.3, 0.0)).collect();
        let c = NurbsCurve::bspline(kv, &pts).unwrap();
        assert!(!c.basis().is_clamped());
        let cl = c.clamped();
        assert!(cl.basis().is_clamped());
        assert_eq!(cl.domain(), c.domain());
        same_curve(&c, &cl, 1e-12);
        let e = c.elevate_degree();
        same_curve(&c, &e, 1e-9);
    }
}
