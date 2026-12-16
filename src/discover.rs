//! Discovery tools for the dense Mandelbrot view.
//!
//! * Minibrot finder: seeds a grid over the view, estimates each seed's period from its atom
//!   domain, refines the periodic nucleus with Newton's method and estimates the size of the
//!   miniature copy (the Mandelbrot set found inside itself).
//! * Julia likeness: for points near the boundary, measures how closely the set around c
//!   resembles the Julia set J_c around c (Tan Lei's theorem predicts asymptotic similarity at
//!   Misiurewicz points), maximised over scale and rotation. A score is numerical evidence of
//!   visual similarity, not a proof of anything.
//!
//! Both run in f64 and are refused below span 1e-11, where f64 Newton steps lose meaning.
use super::*;
use crate::theme;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Minibrots,
    JuliaLikeness,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Finding {
    pub re: f64,
    pub im: f64,
    /// Deep searches: exact nucleus as decimal strings (re/im are only approximate there).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact: Option<[String; 2]>,
    /// Deep searches: offset from the search centre in units of the view span (for markers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<[f64; 2]>,
    /// Deep searches: log10 of the size (the size itself can underflow f64).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_log10: Option<f64>,
    /// Minibrots: period. Julia likeness: unused (0).
    pub period: usize,
    /// Minibrots: estimated size (≈ distance from nucleus to cusp). Julia: best relative scale.
    pub size: f64,
    /// Minibrots: orientation angle. Julia: best rotation.
    pub angle: f64,
    /// Julia likeness correlation in [−1, 1]; minibrots: Newton residual.
    pub score: f64,
}
pub struct State {
    pub zoom_full_brot: bool,
    pub zoom_end: usize,
    pub zoom_status: String,
    pub open: bool,
    pub mode: Mode,
    pub max_period: usize,
    pub grid: usize,
    pub candidates: usize,
    pub panel: usize,
    pub results: Vec<Finding>,
    pub status: String,
    pub show_markers: bool,
    rx: Option<mpsc::Receiver<Result<Vec<Finding>, String>>>,
    cancel: Arc<AtomicBool>,
    pub progress: Arc<AtomicUsize>,
    pub total: usize,
    started: Option<std::time::Instant>,
    elapsed: f64,
    pub status_error: bool,
    pub search_area: String,
}
impl Default for State {
    fn default() -> Self {
        Self {
            zoom_full_brot: true,
            zoom_end: 120,
            zoom_status: String::new(),
            open: false,
            mode: Mode::Minibrots,
            max_period: 200,
            grid: 24,
            candidates: 16,
            panel: 0,
            results: vec![],
            status: String::new(),
            show_markers: true,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(AtomicUsize::new(0)),
            total: 0,
            started: None,
            elapsed: 0.,
            status_error: false,
            search_area: String::new(),
        }
    }
}

type C = num_complex::Complex64;

/// Period suggested by the atom domain: the iteration where |zₙ| reaches a new minimum last
/// before escape (or before `max_period`).
pub fn atom_period(c: C, max_period: usize) -> usize {
    let mut z = C::new(0., 0.);
    let mut best = f64::INFINITY;
    let mut period = 1;
    for n in 1..=max_period {
        z = z * z + c;
        let m = z.norm_sqr();
        if m > 4. {
            break;
        }
        if m < best {
            best = m;
            period = n;
        }
    }
    period
}
/// Newton's method for a root of z_p(c) = 0 starting at `c`.
pub fn nucleus(mut c: C, period: usize, tolerance: f64) -> Option<(C, f64)> {
    for _ in 0..64 {
        let (mut z, mut dz) = (C::new(0., 0.), C::new(0., 0.));
        for _ in 0..period {
            dz = 2. * z * dz + 1.;
            z = z * z + c;
        }
        if !(z.norm().is_finite() && dz.norm() > 0.) {
            return None;
        }
        let step = z / dz;
        c -= step;
        if step.norm() <= tolerance {
            let mut z = C::new(0., 0.);
            for _ in 0..period {
                z = z * z + c;
            }
            return Some((c, z.norm()));
        }
    }
    None
}
/// Smallest period p' dividing `period` at which the orbit of `c` returns to ≈0 (true period).
fn true_period(c: C, period: usize, tolerance: f64) -> usize {
    let mut z = C::new(0., 0.);
    for n in 1..=period {
        z = z * z + c;
        if period % n == 0 && z.norm() < tolerance {
            return n;
        }
    }
    period
}
/// Size estimate of the minibrot with nucleus `c` and period `p` (Heiland-Allen):
/// size = 1 / |β λ²| with λ = Π 2zᵢ, β = Σ 1/λᵢ over i = 1…p−1. Also returns the angle.
pub fn minibrot_size(c: C, p: usize) -> (f64, f64) {
    let (mut z, mut l, mut b) = (C::new(0., 0.), C::new(1., 0.), C::new(1., 0.));
    for _ in 1..p {
        z = z * z + c;
        l = 2. * z * l;
        b += 1. / l;
    }
    let s = 1. / (b * l * l);
    (s.norm(), -s.arg())
}
pub fn find_minibrots(center: C, span: f64, aspect: f64, grid: usize, max_period: usize, cancel: &AtomicBool, progress: &AtomicUsize) -> Vec<Finding> {
    let mut out: Vec<Finding> = vec![];
    let tol = (span * 1e-10).max(1e-15);
    for gy in 0..grid {
        for gx in 0..grid {
            if cancel.load(Ordering::Relaxed) {
                return out;
            }
            progress.fetch_add(1, Ordering::Relaxed);
            let seed = center + C::new(((gx as f64 + 0.5) / grid as f64 - 0.5) * span, ((gy as f64 + 0.5) / grid as f64 - 0.5) * span * aspect);
            let p = atom_period(seed, max_period);
            let Some((c, residual)) = nucleus(seed, p, tol) else { continue };
            let p = true_period(c, p, tol.sqrt().max(1e-9));
            let inside = ((c.re - center.re) / span).abs() < 0.55 && ((c.im - center.im) / (span * aspect)).abs() < 0.55;
            if !inside || out.iter().any(|f| (C::new(f.re, f.im) - c).norm() < (span * 1e-6).max(f.size * 0.2)) {
                continue;
            }
            let (size, angle) = minibrot_size(c, p);
            if !(size.is_finite() && size > 0.) {
                continue;
            }
            out.push(Finding { re: c.re, im: c.im, period: p, size, angle, score: residual, ..Default::default() });
        }
    }
    out.sort_by(|a, b| b.size.total_cmp(&a.size));
    out
}
/// Smoothed escape value in [0, 1] (interior = 1) for correlation.
fn feature(z0: C, c: C, iterations: usize) -> f64 {
    let mut z = z0;
    for n in 0..iterations {
        if z.norm_sqr() > 1e6 {
            let nu = n as f64 + 1. - (z.norm().ln()).log2();
            return (nu.max(0.).ln_1p() / (iterations as f64).ln_1p()).clamp(0., 1.);
        }
        z = z * z + c;
    }
    1.
}
fn correlate(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut sab, mut saa, mut sbb) = (0., 0., 0.);
    for (x, y) in a.iter().zip(b) {
        sab += (x - ma) * (y - mb);
        saa += (x - ma).powi(2);
        sbb += (y - mb).powi(2);
    }
    if saa < 1e-12 || sbb < 1e-12 { 0. } else { sab / (saa * sbb).sqrt() }
}
/// How much the Mandelbrot set around `c` (window `width`) resembles J_c around c, maximised
/// over relative scale and rotation. Returns (correlation, scale, angle).
pub fn julia_likeness(c: C, width: f64, res: usize, iterations: usize, cancel: &AtomicBool) -> (f64, f64, f64) {
    let grid = |f: &dyn Fn(C) -> f64, scale: f64, angle: f64| -> Vec<f64> {
        let rot = C::from_polar(1., angle);
        let mut v = Vec::with_capacity(res * res);
        for y in 0..res {
            for x in 0..res {
                let o = C::new((x as f64 + 0.5) / res as f64 - 0.5, (y as f64 + 0.5) / res as f64 - 0.5) * width * scale * rot;
                v.push(f(c + o));
            }
        }
        v
    };
    let m = grid(&|p| feature(C::new(0., 0.), p, iterations), 1., 0.);
    let mut best = (f64::NEG_INFINITY, 1., 0.);
    for &scale in &[0.25, 0.5, 1., 2., 4.] {
        for k in 0..8 {
            if cancel.load(Ordering::Relaxed) {
                return best;
            }
            let angle = k as f64 * std::f64::consts::TAU / 8.;
            let j = grid(&|z| feature(z, c, iterations), scale, angle);
            let r = correlate(&m, &j);
            if r > best.0 {
                best = (r, scale, angle);
            }
        }
    }
    best
}
pub fn scan_julia(center: C, span: f64, aspect: f64, grid: usize, candidates: usize, iterations: usize, cancel: &AtomicBool, progress: &AtomicUsize) -> Vec<Finding> {
    // Candidates: grid points closest to the boundary (smallest distance estimate).
    let mut pts: Vec<(f64, C)> = vec![];
    for gy in 0..grid {
        for gx in 0..grid {
            let c = center + C::new(((gx as f64 + 0.5) / grid as f64 - 0.5) * span, ((gy as f64 + 0.5) / grid as f64 - 0.5) * span * aspect);
            let (mut z, mut dz) = (C::new(0., 0.), C::new(0., 0.));
            for _ in 0..iterations {
                if z.norm_sqr() > 1e6 {
                    break;
                }
                dz = 2. * z * dz + 1.;
                z = z * z + c;
            }
            if z.norm_sqr() > 1e6 {
                let de = z.norm() * z.norm().ln() / dz.norm();
                if de.is_finite() {
                    pts.push((de, c));
                }
            }
        }
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.truncate(candidates);
    let mut out = vec![];
    for (_, c) in pts {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let (score, scale, angle) = julia_likeness(c, span / 8., 40, iterations, cancel);
        progress.fetch_add(1, Ordering::Relaxed);
        out.push(Finding { re: c.re, im: c.im, period: 0, size: scale, angle, score, ..Default::default() });
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out
}

/// Complex number with an extra binary exponent, for products that leave f64's range.
#[derive(Clone, Copy)]
struct Fe(C, i64);
impl Fe {
    fn norm(mut self) -> Self {
        let m = self.0.re.abs().max(self.0.im.abs());
        if m > 0. && m.is_finite() {
            let e = m.log2().floor() as i64;
            self.0 /= 2f64.powi(e as i32);
            self.1 += e;
        }
        self
    }
    fn mul(self, o: Fe) -> Fe {
        Fe(self.0 * o.0, self.1 + o.1).norm()
    }
    fn inv(self) -> Fe {
        Fe(1. / self.0, -self.1).norm()
    }
    fn add(self, o: Fe) -> Fe {
        let e = self.1.max(o.1);
        let s = |x: Fe| x.0 * crate::big::ldexp(1., x.1 - e);
        Fe(s(self) + s(o), e).norm()
    }
    fn to_c(self) -> C {
        self.0 * crate::big::ldexp(1., self.1)
    }
}
fn big_c(re: &crate::big::Big, im: &crate::big::Big) -> C {
    C::new(re.to_f64(), im.to_f64())
}
/// Find a minibrot near `seed` at arbitrary precision: the atom-domain period (via
/// high-precision iteration), the nucleus (Newton's method, steps computed with an extended
/// exponent) and its size. Returns (nucleus as decimal strings, period, size).
pub fn deep_nucleus(seed: &[String; 2], span: f64, max_period: usize, cancel: &AtomicBool) -> Result<([String; 2], usize, f64), String> {
    deep_nucleus_above(seed, span, 0, max_period, cancel)
}
/// As `deep_nucleus`, considering only periods above `min_period` (to find smaller minibrots
/// next to a larger one). The size underflows to 0 below f64's range; use `deep_nucleus_log`.
pub fn deep_nucleus_above(seed: &[String; 2], span: f64, min_period: usize, max_period: usize, cancel: &AtomicBool) -> Result<([String; 2], usize, f64), String> {
    let (c, p, l) = deep_nucleus_log(seed, span, min_period, max_period, cancel)?;
    Ok((c, p, 10f64.powf(l)))
}
/// As `deep_nucleus_above`, returning log10 of the size (valid far below f64's range).
pub fn deep_nucleus_log(seed: &[String; 2], span: f64, min_period: usize, max_period: usize, cancel: &AtomicBool) -> Result<([String; 2], usize, f64), String> {
    deep_nucleus_log10(seed, span.max(1e-300).log10(), min_period, max_period, cancel)
}
/// As `deep_nucleus_log`, for a view width given as log10 (any depth).
pub fn deep_nucleus_log10(seed: &[String; 2], log10_span: f64, min_period: usize, max_period: usize, cancel: &AtomicBool) -> Result<([String; 2], usize, f64), String> {
    use crate::big::{Big, digits_for_span};
    let n = crate::big::limbs_for_log10(log10_span - 6.);
    let (mut cr, mut ci) = (Big::parse(&seed[0], n)?, Big::parse(&seed[1], n)?);
    // Period: iteration with the smallest |z| before escape.
    let (mut zr, mut zi) = (Big::zero(), Big::zero());
    let (mut best, mut period) = (f64::INFINITY, 1);
    for k in 1..=max_period {
        if k % 1024 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        // Two products: zr² − zi² = (zr + zi)(zr − zi).
        let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
        let ri = zr.mul(&zi, n);
        zr = sq.add(&cr, n);
        zi = ri.add(&ri, n).add(&ci, n);
        let m = big_c(&zr, &zi).norm();
        if m > 2. {
            break;
        }
        if k > min_period && m < best {
            best = m;
            period = k;
        }
    }
    if period <= min_period {
        return Err("No higher-period atom domain found near the seed".into());
    }
    let _ = digits_for_span;
    let mut n = n;
    // Newton to the working precision, then estimate the size; if the minibrot is smaller
    // than that precision resolves (deep minibrots far below f64's range), raise the precision
    // and refine again.
    for _pass in 0..4 {
        nucleus_newton(&mut cr, &mut ci, period, n, cancel)?;
        let size_log10 = nucleus_size_log2(&cr, &ci, period, n) * std::f64::consts::LOG10_2;
        let need = crate::big::limbs_for_log10(size_log10 - 6.);
        if need <= n {
            let digits = crate::big::digits_for_log10(size_log10 - 3.);
            return Ok(([cr.decimal(digits), ci.decimal(digits)], period, size_log10));
        }
        n = need;
    }
    Err("The nucleus needs more precision than supported".into())
}
/// Newton's method c ← c − z_p(c)/z_p′(c) until the step is below the working precision.
fn nucleus_newton(cr: &mut crate::big::Big, ci: &mut crate::big::Big, period: usize, n: usize, cancel: &AtomicBool) -> Result<(), String> {
    use crate::big::Big;
    // Stop a little above the precision floor of n limbs (relative to |c| ≈ 1).
    let floor = -((n as f64) * 64. - 64.);
    for _ in 0..80 {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let (mut zr, mut zi) = (Big::zero(), Big::zero());
        let mut dz = Fe(C::new(0., 0.), 0);
        for _ in 0..period {
            let z = big_c(&zr, &zi);
            dz = Fe(2. * z, 0).norm().mul(dz).add(Fe(C::new(1., 0.), 0));
            // Two products: zr² − zi² = (zr + zi)(zr − zi).
            let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
            let ri = zr.mul(&zi, n);
            zr = sq.add(cr, n);
            zi = ri.add(&ri, n).add(ci, n);
        }
        if zr.is_zero() && zi.is_zero() {
            return Ok(());
        }
        let (fr, er) = zr.to_floatexp();
        let (fi, ei) = zi.to_floatexp();
        let z = Fe(C::new(fr, 0.), er).norm().add(Fe(C::new(0., fi), ei));
        let step = z.mul(dz.inv());
        if !(step.0.re.is_finite() && step.0.im.is_finite()) {
            return Err("Newton's method diverged; try another seed".into());
        }
        *cr = cr.sub(&Big::from_f64(step.0.re, n).mul_pow2(step.1, n), n);
        *ci = ci.sub(&Big::from_f64(step.0.im, n).mul_pow2(step.1, n), n);
        let s = step.0.norm().log2() + step.1 as f64;
        if s < floor {
            return Ok(());
        }
        if s > 2. {
            return Err("Newton's method left the neighbourhood; try another seed".into());
        }
    }
    Err("Newton's method did not converge".into())
}
/// log2 of the minibrot size estimate 1/|βλ²|, with λ and β tracked in extended range.
fn nucleus_size_log2(cr: &crate::big::Big, ci: &crate::big::Big, period: usize, n: usize) -> f64 {
    use crate::big::Big;
    let (mut zr, mut zi) = (Big::zero(), Big::zero());
    let (mut l, mut b) = (Fe(C::new(1., 0.), 0), Fe(C::new(1., 0.), 0));
    for _ in 1..period {
        // Two products: zr² − zi² = (zr + zi)(zr − zi).
        let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
        let ri = zr.mul(&zi, n);
        zr = sq.add(cr, n);
        zi = ri.add(&ri, n).add(ci, n);
        l = Fe(2. * big_c(&zr, &zi), 0).norm().mul(l);
        b = b.add(l.inv());
    }
    let s = b.mul(l).mul(l).inv();
    s.0.norm().log2() + s.1 as f64
}

/// A Misiurewicz (preperiodic) point: zₖ₊ₚ(c) = zₖ(c) with k ≥ 1 the preperiod and p the
/// period of the repelling cycle the critical orbit lands on.
#[derive(Clone, Debug)]
pub struct Misiurewicz {
    pub c: [String; 2],
    pub preperiod: usize,
    pub period: usize,
    /// Cycle multiplier λ = Π 2zⱼ over the cycle: the local picture repeats when scaled by
    /// 1/|λ| and rotated by −arg λ, so a dive costs about p iterations per factor |λ|.
    pub multiplier: C,
}
/// Detect (k, p) for a seed: the smallest type (by k + p, then p) whose f64 Newton iteration
/// converges within `radius` of the seed to a genuine point of that type (not of a lower
/// preperiod and not of a divisor period).
pub fn misiurewicz_type(seed: C, max_pre: usize, max_period: usize, radius: f64) -> Option<(usize, usize)> {
    let z = |c: C, m: usize| (0..m).fold(C::new(0., 0.), |z, _| z * z + c);
    let newton = |k: usize, p: usize| -> Option<C> {
        let mut c = seed;
        for _ in 0..60 {
            let (mut w, mut d) = (C::new(0., 0.), C::new(0., 0.));
            let (mut wk, mut dk) = (w, d);
            for j in 0..k + p {
                if j == k {
                    (wk, dk) = (w, d);
                }
                d = 2. * w * d + 1.;
                w = w * w + c;
            }
            let step = (w - wk) / (d - dk);
            if !(step.re.is_finite() && step.im.is_finite()) {
                return None;
            }
            c -= step;
            if step.norm() < 1e-15 * c.norm().max(1.) {
                return ((c - seed).norm() <= radius).then_some(c);
            }
        }
        None
    };
    for total in 2..=max_pre + max_period {
        for p in 1..total {
            let k = total - p;
            if k > max_pre || p > max_period {
                continue;
            }
            let Some(c) = newton(k, p) else { continue };
            let close = |a: C, b: C| (a - b).norm() < 1e-9;
            let lower_pre = close(z(c, k - 1 + p), z(c, k - 1));
            let lower_period = (1..p).any(|q| p % q == 0 && close(z(c, k + q), z(c, k)));
            // Periodic (not preperiodic) centres also satisfy the equation; reject them.
            let periodic = (1..=k + p).any(|q| z(c, q).norm() < 1e-9);
            if !lower_pre && !lower_period && !periodic {
                return Some((k, p));
            }
        }
    }
    None
}
/// Refine a Misiurewicz point near `seed` at arbitrary precision (Newton on
/// g(c) = zₖ₊ₚ(c) − zₖ(c), steps in extended range). `kind` forces (preperiod, period);
/// otherwise it is detected. `digits` sets the coordinate precision of the result.
pub fn deep_misiurewicz(seed: &[String; 2], kind: Option<(usize, usize)>, digits: usize, cancel: &AtomicBool) -> Result<Misiurewicz, String> {
    deep_misiurewicz_near(seed, kind, digits, 0.05, cancel)
}
/// As `deep_misiurewicz`, detecting the type within `radius` of the seed.
pub fn deep_misiurewicz_near(seed: &[String; 2], kind: Option<(usize, usize)>, digits: usize, radius: f64, cancel: &AtomicBool) -> Result<Misiurewicz, String> {
    use crate::big::Big;
    let n = ((digits as f64 * std::f64::consts::LOG2_10 + 128.) / 64.).ceil() as usize;
    let (mut cr, mut ci) = (Big::parse(&seed[0], n)?, Big::parse(&seed[1], n)?);
    let (k, p) = match kind {
        Some(x) => x,
        None => misiurewicz_type(big_c(&cr, &ci), 24, 24, radius).ok_or("No Misiurewicz point of preperiod ≤ 24 and period ≤ 24 within the search radius of the seed")?,
    };
    if k == 0 || p == 0 {
        return Err("Preperiod and period must be at least 1".into());
    }
    // Convergence in log2 terms: steps far below f64's range are compared by exponent.
    let tolerance = -(digits as f64 * std::f64::consts::LOG2_10) + 4.;
    let mut converged = false;
    for _ in 0..200 {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let (mut zr, mut zi) = (Big::zero(), Big::zero());
        let mut dz = Fe(C::new(0., 0.), 0);
        let (mut zk, mut dk) = ((Big::zero(), Big::zero()), dz);
        for j in 0..k + p {
            if j == k {
                zk = (zr.clone(), zi.clone());
                dk = dz;
            }
            let z = big_c(&zr, &zi);
            dz = Fe(2. * z, 0).norm().mul(dz).add(Fe(C::new(1., 0.), 0));
            // Two products: zr² − zi² = (zr + zi)(zr − zi).
            let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
            let ri = zr.mul(&zi, n);
            zr = sq.add(&cr, n);
            zi = ri.add(&ri, n).add(&ci, n);
        }
        let (gr, gi) = (zr.sub(&zk.0, n), zi.sub(&zk.1, n));
        let (fr, er) = gr.to_floatexp();
        let (fi, ei) = gi.to_floatexp();
        let g = Fe(C::new(fr, 0.), er).norm().add(Fe(C::new(0., fi), ei));
        if gr.is_zero() && gi.is_zero() {
            converged = true;
            break;
        }
        let dg = dz.add(Fe(-dk.0, dk.1));
        if dg.0.norm() == 0. {
            return Err("The derivative vanished: the seed may be a different (preperiod, period) type".into());
        }
        let step = g.mul(dg.inv());
        let s = step.0.norm().log2() + step.1 as f64;
        if !(step.0.re.is_finite() && step.0.im.is_finite()) {
            return Err("Newton's method diverged; try another seed".into());
        }
        let sr = Big::from_f64(step.0.re, n).mul_pow2(step.1, n);
        let si = Big::from_f64(step.0.im, n).mul_pow2(step.1, n);
        cr = cr.sub(&sr, n);
        ci = ci.sub(&si, n);
        if s < tolerance {
            converged = true;
            break;
        }
        if s > 0. {
            return Err("Newton's method left the neighbourhood; try a seed closer to a spiral centre".into());
        }
    }
    if !converged {
        return Err("Newton's method did not converge".into());
    }
    // Reject lower types: the point must not already satisfy a smaller preperiod.
    let z = |c: C, m: usize| (0..m).fold(C::new(0., 0.), |z, _| z * z + c);
    let c64 = big_c(&cr, &ci);
    if k > 1 && (z(c64, k - 1 + p) - z(c64, k - 1)).norm() < 1e-9 {
        return Err(format!("Converged to a point of lower preperiod than {k}; try --preperiod {}", k - 1));
    }
    // Multiplier over the cycle.
    let mut zz = z(c64, k);
    let mut lambda = C::new(1., 0.);
    for _ in 0..p {
        lambda *= 2. * zz;
        zz = zz * zz + c64;
    }
    Ok(Misiurewicz { c: [cr.decimal(digits), ci.decimal(digits)], preperiod: k, period: p, multiplier: lambda })
}

/// Complex scale of the minibrot with nucleus `c` (period `p`): the copy is ≈ c + s·w for
/// main-set coordinates w (s = 1/(βλ²)); |s| is the size estimate, arg s its rotation.
pub fn deep_scale(c: &[String; 2], p: usize, span: f64) -> Result<C, String> {
    use crate::big::{Big, limbs_for_span};
    let n = limbs_for_span(span * 1e-6);
    let (cr, ci) = (Big::parse(&c[0], n)?, Big::parse(&c[1], n)?);
    let (mut zr, mut zi) = (Big::zero(), Big::zero());
    let (mut l, mut b) = (Fe(C::new(1., 0.), 0), Fe(C::new(1., 0.), 0));
    for _ in 1..p {
        // Two products: zr² − zi² = (zr + zi)(zr − zi).
        let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
        let ri = zr.mul(&zi, n);
        zr = sq.add(&cr, n);
        zi = ri.add(&ri, n).add(&ci, n);
        l = Fe(2. * big_c(&zr, &zi), 0).norm().mul(l);
        b = b.add(l.inv());
    }
    Ok(b.mul(l).mul(l).inv().to_c())
}
/// Minibrot search at any depth (down to ~1e-300): one arbitrary-precision reference orbit at
/// the view centre, a grid of seeds iterated by perturbation (with rebasing) to find each
/// seed's atom-domain period (where |z| is smallest), then the strongest candidate per period
/// refined by `deep_nucleus_log`. Results carry exact decimal coordinates and offsets.
#[allow(clippy::too_many_arguments)]
pub fn find_minibrots_deep(center: &[String; 2], log10_span: f64, aspect: f64, grid: usize, max_period: usize, candidates: usize, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<Vec<Finding>, String> {
    use crate::big::Big;
    let span = 10f64.powf(log10_span);
    let zref = crate::detail::reference_orbit_log(center, log10_span, max_period + 1, cancel)?;
    let last = zref.len() - 1;
    // (min |z|², period, offset) per seed.
    let mut seeds: Vec<(f64, usize, [f64; 2])> = Vec::with_capacity(grid * grid);
    for gy in 0..grid {
        for gx in 0..grid {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let off = [(gx as f64 + 0.5) / grid as f64 - 0.5, ((gy as f64 + 0.5) / grid as f64 - 0.5) * aspect];
            let dc = C::new(off[0] * span, off[1] * span);
            let (mut dz, mut m) = (C::new(0., 0.), 0usize);
            let (mut best, mut period) = (f64::INFINITY, 0usize);
            for n in 1..=max_period {
                // z_n = Z_m + δ after the step from n−1.
                let zm = C::new(zref[m][0], zref[m][1]);
                dz = (2. * zm + dz) * dz + dc;
                m += 1;
                if m > last {
                    m = 0;
                    dz += C::new(zref[last][0], zref[last][1]);
                }
                let z = C::new(zref[m][0], zref[m][1]) + dz;
                let r = z.norm_sqr();
                if r > 4. {
                    break;
                }
                if r < best {
                    best = r;
                    period = n;
                }
                if r < dz.norm_sqr() {
                    dz = z;
                    m = 0;
                }
            }
            if period > 0 {
                seeds.push((best, period, off));
            }
            progress.fetch_add(1, Ordering::Relaxed);
        }
    }
    // Strongest seed per period, strongest periods first.
    seeds.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut chosen: Vec<(usize, [f64; 2])> = vec![];
    for (_, p, off) in seeds {
        if !chosen.iter().any(|(q, _)| *q == p) {
            chosen.push((p, off));
        }
        if chosen.len() >= candidates.max(1) {
            break;
        }
    }
    let n = crate::big::limbs_for_log10(log10_span - 6.);
    let (cr, ci) = (Big::parse(&center[0], n)?, Big::parse(&center[1], n)?);
    let mut out = vec![];
    for (p, off) in chosen {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let seed = [cr.add(&Big::from_f64(off[0] * span, n), n).decimal(crate::big::digits_for_log10(log10_span - 6.)), ci.add(&Big::from_f64(off[1] * span, n), n).decimal(crate::big::digits_for_log10(log10_span - 6.))];
        let Ok((c, period, size_log10)) = deep_nucleus_log(&seed, span, p.saturating_sub(1), max_period, cancel) else { continue };
        // Keep nuclei near the view (within one span of its centre).
        let nb = crate::big::limbs_for_log10(size_log10.min(log10_span) - 6.);
        let dx = Big::parse(&c[0], nb)?.sub(&Big::parse(&center[0], nb)?, nb).mul_pow10(-(log10_span.floor() as i64), nb).to_f64() / 10f64.powf(log10_span - log10_span.floor());
        let dy = Big::parse(&c[1], nb)?.sub(&Big::parse(&center[1], nb)?, nb).mul_pow10(-(log10_span.floor() as i64), nb).to_f64() / 10f64.powf(log10_span - log10_span.floor());
        if !(dx.abs() < 1. && dy.abs() < 1.) || out.iter().any(|f: &Finding| f.period == period) {
            continue;
        }
        out.push(Finding {
            re: c[0].parse().unwrap_or(0.),
            im: c[1].parse().unwrap_or(0.),
            exact: Some(c),
            offset: Some([dx, dy]),
            size_log10: Some(size_log10),
            period,
            size: 10f64.powf(size_log10),
            ..Default::default()
        });
    }
    out.sort_by_key(|f| f.period);
    Ok(out)
}
/// Exact reference orbit (stored as f64) from z₀ with fixed c, both decimal strings, using
/// `n` limbs; stops after escape (radius 1e3).
fn reference_from(z0: &[String; 2], c: &[String; 2], n: usize, limit: usize, cancel: &AtomicBool) -> Result<Vec<C>, String> {
    use crate::big::Big;
    let (cr, ci) = (Big::parse(&c[0], n)?, Big::parse(&c[1], n)?);
    let (mut zr, mut zi) = (Big::parse(&z0[0], n)?, Big::parse(&z0[1], n)?);
    let mut out = Vec::with_capacity(limit + 1);
    for k in 0..=limit {
        if k % 1024 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let z = C::new(zr.to_f64(), zi.to_f64());
        out.push(z);
        if z.norm_sqr() > 1e6 {
            break;
        }
        let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
        let ri = zr.mul(&zi, n);
        zr = sq.add(&cr, n);
        zi = ri.add(&ri, n).add(&ci, n);
    }
    Ok(out)
}
/// Perturbation orbit around `zref` (which starts at `zref[0]`): start offset `dz0`, parameter
/// offset `dc`. Returns (escape iteration or limit, |z| at escape, scaled derivative |dz|·unit
/// tracking for distance estimates when `der_unit` > 0).
fn perturb_escape(zref: &[C], dz0: C, dc: C, limit: usize, der_unit: f64) -> (usize, f64, f64) {
    let last = zref.len() - 1;
    let start = zref[0];
    let (mut dz, mut m, mut der) = (dz0, 0usize, if der_unit > 0. && dc == C::new(0., 0.) { C::new(der_unit, 0.) } else { C::new(0., 0.) });
    for n in 0..limit {
        let z = zref[m] + dz;
        let r = z.norm_sqr();
        if r > 1e6 {
            return (n, r.sqrt(), der.norm());
        }
        let from_start = (zref[m] - start) + dz;
        if m == last || from_start.norm_sqr() < dz.norm_sqr() {
            dz = from_start;
            m = 0;
        }
        if der_unit > 0. {
            der = 2. * z * der + if dc != C::new(0., 0.) || dz0 == C::new(0., 0.) { C::new(der_unit, 0.) } else { C::new(0., 0.) };
        }
        dz = (2. * zref[m] + dz) * dz + dc;
        m += 1;
    }
    (limit, 0., der.norm())
}
fn feature_from(n: usize, r: f64, iterations: usize) -> f64 {
    if r <= 0. {
        return 1.;
    }
    let nu = n as f64 + 1. - r.ln().log2();
    (nu.max(0.).ln_1p() / (iterations as f64).ln_1p()).clamp(0., 1.)
}
/// Julia-likeness search at depth (spans 1e-11 … 1e-300): candidates are the grid points nearest
/// the boundary (distance estimate by perturbation around the view's exact centre); each is
/// compared with its Julia set J_c, whose exact reference orbit starts at z₀ = c, both sampled by
/// perturbation. Results carry exact coordinates.
#[allow(clippy::too_many_arguments)]
pub fn scan_julia_deep(center: &[String; 2], log10_span: f64, aspect: f64, grid: usize, candidates: usize, iterations: usize, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<Vec<Finding>, String> {
    use crate::big::Big;
    let span = 10f64.powf(log10_span);
    let mref = crate::detail::reference_orbit_log(center, log10_span, iterations, cancel)?;
    let mref: Vec<C> = mref.iter().map(|z| C::new(z[0], z[1])).collect();
    // Candidates by distance estimate (derivative scaled by the span to stay in range).
    let mut pts: Vec<(f64, [f64; 2])> = vec![];
    for gy in 0..grid {
        for gx in 0..grid {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let off = [(gx as f64 + 0.5) / grid as f64 - 0.5, ((gy as f64 + 0.5) / grid as f64 - 0.5) * aspect];
            let (n, r, der) = perturb_escape(&mref, C::new(0., 0.), C::new(off[0] * span, off[1] * span), iterations, span);
            if n < iterations && der > 0. {
                // DE in units of the span: |z| ln|z| / |dz/dc · span|.
                pts.push((r * r.ln() / der, off));
            }
        }
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.truncate(candidates);
    let n = crate::big::limbs_for_log10(log10_span - 8.);
    let digits = crate::big::digits_for_log10(log10_span - 8.);
    let (cr, ci) = (Big::parse(&center[0], n)?, Big::parse(&center[1], n)?);
    let res = 40usize;
    let width = span / 8.;
    let mut out = vec![];
    for (_, off) in pts {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let c = [cr.add(&Big::from_f64(off[0] * span, n), n).decimal(digits), ci.add(&Big::from_f64(off[1] * span, n), n).decimal(digits)];
        let dc0 = C::new(off[0] * span, off[1] * span);
        // Mandelbrot window around c (perturbation in c around the view reference).
        let mut m = Vec::with_capacity(res * res);
        for y in 0..res {
            for x in 0..res {
                let o = C::new((x as f64 + 0.5) / res as f64 - 0.5, (y as f64 + 0.5) / res as f64 - 0.5) * width;
                let (k, r, _) = perturb_escape(&mref, C::new(0., 0.), dc0 + o, iterations, 0.);
                m.push(feature_from(k, r, iterations));
            }
        }
        // Julia window around z = c (perturbation in z₀ around the orbit of c under z² + c).
        let jref = reference_from(&c, &c, n, iterations, cancel)?;
        let mut best = (f64::NEG_INFINITY, 1., 0.);
        for &scale in &[0.25, 0.5, 1., 2., 4.] {
            for k in 0..8 {
                let angle = k as f64 * std::f64::consts::TAU / 8.;
                let rot = C::from_polar(1., angle);
                let mut j = Vec::with_capacity(res * res);
                for y in 0..res {
                    for x in 0..res {
                        let o = C::new((x as f64 + 0.5) / res as f64 - 0.5, (y as f64 + 0.5) / res as f64 - 0.5) * width * scale * rot;
                        let (kk, r, _) = perturb_escape(&jref, o, C::new(0., 0.), iterations, 0.);
                        j.push(feature_from(kk, r, iterations));
                    }
                }
                let r = correlate(&m, &j);
                if r > best.0 {
                    best = (r, scale, angle);
                }
            }
        }
        progress.fetch_add(1, Ordering::Relaxed);
        out.push(Finding { re: c[0].parse().unwrap_or(0.), im: c[1].parse().unwrap_or(0.), exact: Some(c), offset: Some(off), size: best.1, angle: best.2, score: best.0, ..Default::default() });
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(out)
}
/// Minibrot candidates at any depth (also below 1e-300): a small grid of seeds, each with its
/// own exact orbit (arbitrary precision); each record minimum of |z_k| along a seed's orbit is
/// one of its nested atom domains (period k), refined by Newton in full precision. Smaller
/// periods (larger minibrots) first; only nuclei inside the view are kept.
#[allow(clippy::too_many_arguments)]
pub fn find_minibrots_any_depth(center: &[String; 2], log10_span: f64, aspect: f64, grid: usize, max_period: usize, candidates: usize, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<Vec<Finding>, String> {
    use crate::big::Big;
    let n = crate::big::limbs_for_log10(log10_span - 6.);
    let digits = crate::big::digits_for_log10(log10_span - 6.);
    let (cr, ci) = (Big::parse(&center[0], n)?, Big::parse(&center[1], n)?);
    // Offset u·10^log10_span exactly: u as f64 times 10^floor, then the fractional power.
    let lf = log10_span.floor() as i64;
    let frac = 10f64.powf(log10_span - log10_span.floor());
    let off_big = |u: f64| Big::from_f64(u * frac, n).mul_pow10(lf, n);
    // (period, record depth, seed) for every record minimum of |z_k| along each seed's orbit:
    // successive records are the seed's nested atom domains, larger minibrots first.
    let mut seeds: Vec<(usize, f64, [String; 2])> = vec![];
    for gy in 0..grid {
        for gx in 0..grid {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let off = [(gx as f64 + 0.5) / grid as f64 - 0.5, ((gy as f64 + 0.5) / grid as f64 - 0.5) * aspect];
            let (sr, si) = (cr.add(&off_big(off[0]), n), ci.add(&off_big(off[1]), n));
            let (mut zr, mut zi) = (Big::zero(), Big::zero());
            let mut best = f64::INFINITY;
            let mut records = vec![];
            // dz/dc in extended range: the nucleus of period k lies about |z_k|/|dz_k/dc| away.
            let mut der = Fe(C::new(0., 0.), 0);
            for k in 1..=max_period {
                let zc = C::new(zr.to_f64(), zi.to_f64());
                der = Fe(2. * zc, 0).norm().mul(der).add(Fe(C::new(1., 0.), 0));
                let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
                let ri = zr.mul(&zi, n);
                zr = sq.add(&sr, n);
                zi = ri.add(&ri, n).add(&si, n);
                let (a, b) = (zr.to_floatexp(), zi.to_floatexp());
                let l = crate::detail::fx_log2(crate::detail::Fx::from_parts(a, b));
                if l > 1. {
                    break;
                }
                if l < best {
                    best = l;
                    // Skip domains whose nucleus would land well outside the view.
                    let dist_log2 = l - (der.0.norm().log2() + der.1 as f64);
                    if dist_log2 < log10_span * std::f64::consts::LOG2_10 + 2. {
                        records.push((k, l));
                    }
                }
            }
            let seed = [sr.decimal(digits), si.decimal(digits)];
            for (k, l) in records {
                seeds.push((k, l, seed.clone()));
            }
            progress.fetch_add(1, Ordering::Relaxed);
        }
    }
    // Smallest periods first (largest minibrots); for each period the seed with the closest return.
    seeds.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    seeds.dedup_by_key(|s| s.0);
    let mut out = vec![];
    let mut tried = 0;
    for (p, _, seed) in seeds {
        tried += 1;
        if tried > 400 {
            break;
        }
        if out.len() >= candidates || out.iter().any(|f: &Finding| f.period == p) {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        // Stay in this record's atom domain (period p), not the deepest return.
        let Ok((c, period, size_log10)) = deep_nucleus_log(&seed, 10f64.powf(log10_span.max(-300.)), p.saturating_sub(1), p, cancel) else { continue };
        let nb = crate::big::limbs_for_log10(size_log10.min(log10_span) - 6.);
        let rel = |k: usize| -> Result<f64, String> {
            Ok(Big::parse(&c[k], nb)?.sub(&Big::parse(&center[k], nb)?, nb).mul_pow10(-(log10_span.floor() as i64), nb).to_f64() / 10f64.powf(log10_span - log10_span.floor()))
        };
        let (dx, dy) = (rel(0)?, rel(1)?);
        // Inside the view. (Sizes are not filtered: near Misiurewicz points minibrots are far
        // smaller than the view, roughly span², and still worth zooming to.)
        if !(dx.abs() < 1. && dy.abs() < 1.) || out.iter().any(|f: &Finding| f.period == period) {
            continue;
        }
        out.push(Finding { re: c[0].parse().unwrap_or(0.), im: c[1].parse().unwrap_or(0.), exact: Some(c), offset: Some([dx, dy]), size_log10: Some(size_log10), period, size: 10f64.powf(size_log10), ..Default::default() });
    }
    out.sort_by_key(|f| f.period);
    Ok(out)
}
impl App {
    fn discovery_region(&self) -> Result<(C, f64, f64), String> {
        let i = self.active;
        let v = &self.experiment.views[i];
        if v.settings.source != Source::Mandelbrot {
            return Err("Discovery works on a Mandelbrot panel (dense pixel image or points)".into());
        }
        let (center, span) = if v.detail.enabled {
            (C::new(dd::Dd::parse(&v.detail.center[0])?.value(), dd::Dd::parse(&v.detail.center[1])?.value()), v.detail.span)
        } else {
            let b = v.settings.bounds;
            (C::new((b[0] + b[1]) / 2., (b[2] + b[3]) / 2.), b[1] - b[0])
        };
        // Minibrots: any depth. Julia likeness: to 1e-300 (perturbation with f64 deltas).
        let deep_ok = v.detail.enabled && (self.discover.mode == Mode::Minibrots || v.detail.log10_span() >= -300.);
        if ((v.detail.enabled && v.detail.log10_span() < -11.) || span < 1e-11) && !deep_ok {
            return Err(format!("Julia-likeness search reaches span 1e-300 (now {}); minibrot search works at any depth.", v.detail.span_label()));
        }
        let [w, h] = self.panels[i].canvas;
        let aspect = h as f64 / w.max(1) as f64;
        Ok((center,span,aspect))
    }
    pub fn start_discovery(&mut self) -> Result<(), String> {
        if self.discover.rx.is_some() { return Err("A discovery run is already in progress".into()); }
        let (center,span,aspect) = match self.discovery_region() {
            Ok(region) => region,
            Err(error) => { self.discover.status = error.clone(); self.discover.status_error = true; return Err(error); }
        };
        let i = self.active;
        let v = &self.experiment.views[i];
        let d = &mut self.discover;
        let iterations = v.detail.iterations.clamp(100, 5000);
        let (mode, grid, maxp, cands) = (d.mode, d.grid.clamp(4, 64), d.max_period.clamp(2, 5000), d.candidates.clamp(1, 64));
        d.panel = i;
        d.cancel = Arc::new(AtomicBool::new(false));
        d.progress = Arc::new(AtomicUsize::new(0));
        d.total = if mode == Mode::Minibrots { grid * grid } else { cands };
        let (cancel, progress) = (d.cancel.clone(), d.progress.clone());
        let (tx, rx) = mpsc::channel();
        d.rx = Some(rx);
        d.results.clear();
        d.status_error = false;
        d.started = Some(std::time::Instant::now());
        d.elapsed = 0.;
        d.search_area = format!("Panel {} · centre {:.15} {:+.15}i · span {:.3e} · {}×{} seeds · max period {}",i+1,center.re,center.im,span,grid,grid,maxp);
        d.status = "Searching…".into();
        // Below f64's comfortable range, search by perturbation around the exact centre.
        let deep = v.detail.enabled && v.detail.log10_span() < -11.;
        let (exact, log10) = (v.detail.center.clone(), v.detail.log10_span());
        if deep {
            d.search_area = format!("Panel {} · deep search · span {} · {}×{} seeds · max period {}", i + 1, v.detail.span_label(), grid, grid, maxp);
        }
        std::thread::spawn(move || {
            // Cheapest correct method for the depth: f64 grid ≥ 1e-11, perturbation grid to
            // 1e-300, and below that candidates from the exact centre orbit's returns to 0.
            let r = match mode {
                Mode::Minibrots if deep && log10 < -295. => find_minibrots_any_depth(&exact, log10, aspect, grid.min(12), maxp, cands.max(8), &cancel, &progress),
                Mode::Minibrots if deep => find_minibrots_deep(&exact, log10, aspect, grid, maxp, cands.max(8), &cancel, &progress),
                Mode::Minibrots => Ok(find_minibrots(center, span, aspect, grid, maxp, &cancel, &progress)),
                Mode::JuliaLikeness if deep => scan_julia_deep(&exact, log10, aspect, grid, cands, iterations, &cancel, &progress),
                Mode::JuliaLikeness => Ok(scan_julia(center, span, aspect, grid, cands, iterations, &cancel, &progress)),
            };
            let _ = tx.send(r);
        });
        Ok(())
    }
    pub fn poll_discovery(&mut self, ctx: &egui::Context) {
        let d = &mut self.discover;
        let Some(rx) = &d.rx else { return };
        match rx.try_recv() {
            Ok(Ok(r)) => {
                d.elapsed = d.started.take().map_or(0.,|t|t.elapsed().as_secs_f64());
                d.status = format!("{}: {} result(s), {} / {} checked in {:.2}s",if d.cancel.load(Ordering::Relaxed) {"Cancelled (partial results)"} else {"Search complete"},r.len(),d.progress.load(Ordering::Relaxed),d.total,d.elapsed);
                d.results = r;
                d.rx = None;
            }
            Ok(Err(e)) => {
                d.status = e;
                d.status_error = true;
                d.started = None;
                d.rx = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => { d.status = "Search worker stopped unexpectedly; retry the search".into(); d.status_error = true; d.started = None; d.rx = None; },
            Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
        }
    }
    pub(crate) fn create_discovery_zoom(&mut self, full: bool, end: usize) -> Result<(), String> {
        if !(1..=1200).contains(&end) { return Err("End frame must be 1..1200".into()); }
        let i = self.discover.panel.min(self.panel_count() - 1);
        let mut start = self.experiment.views.clone();
        if start[i].settings.source != Source::Mandelbrot || !start[i].detail.enabled {
            return Err("Choose a Mandelbrot pixel-image panel first".into());
        }
        if full {
            let canvas = self.panels[i].canvas;
            start[i].detail.reset_full_view(canvas[0] as f64 / canvas[1].max(1) as f64, false);
        }
        let mut finish = start.clone();
        finish[i].detail.center = start[i].detail.target.clone();
        finish[i].detail.span = start[i].detail.target_span;
        finish[i].detail.span_decades = 0;
        if start[i].detail.flight_auto_iterations {
            finish[i].detail.iterations = (start[i].detail.iterations + ((start[i].detail.log10_span() - finish[i].detail.log10_span()).max(0.) * 400.) as usize).min(50_000);
        }
        control::validate_view(&finish[i])?;
        self.timeline_runtime.playing = false;
        self.panels[i].detail.pilot_running = false;
        self.active = i;
        let t = &mut self.experiment.timeline;
        t.keys.clear(); t.end = end; t.frame = 0; t.interpolate = true;
        t.set_key(0, &start); t.set_key(end, &finish);
        self.experiment.views = start;
        self.prefs.timeline_open = true;
        timeline::apply(self, 0);
        timeline::start_cache(self)?;
        self.discover.zoom_status = format!("Zoom created: frame 0 → {end}. Caching {} frames; close Discover and press Play when caching finishes.", end + 1);
        self.toast(self.discover.zoom_status.clone());
        Ok(())
    }
    pub(crate) fn go_to_finding(&mut self, f: &Finding, as_target: bool) {
        let i = self.discover.panel.min(self.panel_count() - 1);
        let v = &mut self.experiment.views[i];
        let coord = f.exact.clone().unwrap_or([format!("{:.17}", f.re), format!("{:.17}", f.im)]);
        let span = if self.discover.mode == Mode::Minibrots { (f.size * 6.).clamp(1e-11, 4.) } else { (v.detail.span / 8.).max(1e-11) };
        // Deep results: minibrots zoom to 6× their size; Julia matches zoom in 8× from the view.
        let deep_log10 = match (self.discover.mode, f.size_log10, f.exact.is_some()) {
            (Mode::Minibrots, Some(l), _) => Some(l + 6f64.log10()),
            (Mode::JuliaLikeness, _, true) => Some(v.detail.log10_span() - 8f64.log10()),
            _ => None,
        };
        if as_target {
            v.detail.target = coord;
            v.detail.target_span = span;
            self.discover.zoom_status = format!("Target set to ({}, {}), span {:.3e}.", v.detail.target[0], v.detail.target[1], span);
            self.toast("Set as the zoom-flight target (Render › Video › Zoom flight)");
        } else {
            v.settings.source = Source::Mandelbrot;
            v.detail.enabled = true;
            v.detail.center = coord;
            match deep_log10 {
                Some(l) => v.detail.set_log10_span(l),
                None => {
                    v.detail.span = span;
                    v.detail.span_decades = 0;
                }
            }
            self.timeline_runtime.playing = false;
            self.panels[i].detail.pilot_running = false;
            if self.discover.mode == Mode::Minibrots {
                v.detail.iterations = v.detail.iterations.max((f.period * 20).min(50_000));
            }
            self.panels[i].detail.force = true;
            self.active = i;
        }
    }
    pub fn discovery_status(&self) -> serde_json::Value {
        let d = &self.discover;
        serde_json::json!({"busy":d.rx.is_some(),"detached":self.prefs.discover_detached,"panel":d.panel,"status":d.status,"error":d.status_error,"checked":d.progress.load(Ordering::Relaxed),"total":d.total,"elapsed_seconds":d.started.as_ref().map_or(d.elapsed,|s|s.elapsed().as_secs_f64()),"search_area":d.search_area,"results":d.results,"available":self.discovery_region().is_ok(),"blocked_reason":self.discovery_region().err()})
    }
    pub fn discovery_example(&mut self) -> Result<(),String> {
        if self.discover.rx.is_some() { return Err("Cancel the current search first".into()); }
        let v = &mut self.experiment.views[self.active];
        v.settings.source = Source::Mandelbrot;
        v.detail.enabled = true;
        v.detail.center = ["-1.76".into(),"0".into()];
        v.detail.span = 0.12;
        v.detail.span_decades = 0;
        v.detail.iterations = 1200;
        self.timeline_runtime.playing = false;
        self.panels[self.active].detail.pilot_running = false;
        self.panels[self.active].detail.force = true;
        self.discover.mode = Mode::Minibrots;
        self.discover.grid = 24;
        self.discover.max_period = 64;
        self.discover.open = true;
        self.start_discovery()
    }
    pub fn cancel_discovery(&self) { self.discover.cancel.store(true,Ordering::Relaxed); }
    fn open_julia(&mut self, f: &Finding) {
        let mut view = presets::templates()[3].1.clone();
        view.settings.c = [f.re, f.im];
        match self.add_panel(view, format!("J({:.4}, {:.4})", f.re, f.im), None) {
            Ok(k) => {
                self.place_new_panel(k);
                self.panels[k].detail.force = true;
            }
            Err(e) => self.toast_error(e),
        }
    }
    /// Draw result markers over the dense image of panel `i`.
    pub fn discovery_markers(&self, i: usize, painter: &egui::Painter, rect: egui::Rect) {
        let d = &self.discover;
        if !d.show_markers || d.panel != i || d.results.is_empty() {
            return;
        }
        let v = &self.experiment.views[i];
        if !v.detail.enabled {
            return;
        }
        let (Ok(cx), Ok(cy)) = (dd::Dd::parse(&v.detail.center[0]), dd::Dd::parse(&v.detail.center[1])) else { return };
        let span = v.detail.span;
        let hspan = span * rect.height() as f64 / rect.width() as f64;
        for (k, f) in d.results.iter().enumerate().take(40) {
            let (x, y) = match f.offset {
                // Deep results: offset from the search centre in span units.
                Some(o) => (rect.center().x + (o[0] * rect.width() as f64) as f32, rect.center().y - (o[1] * rect.width() as f64) as f32),
                None => (
                    rect.left() + ((((dd::Dd::from(f.re) - cx).value()) / span + 0.5) * rect.width() as f64) as f32,
                    rect.top() + ((0.5 - ((dd::Dd::from(f.im) - cy).value()) / hspan) * rect.height() as f64) as f32,
                ),
            };
            let p = Pos2::new(x, y);
            if !rect.contains(p) {
                continue;
            }
            let rel = match f.size_log10 {
                Some(l) => 10f64.powf(l - v.detail.log10_span()),
                None => f.size / span,
            };
            let r = if d.mode == Mode::Minibrots { (rel as f32 * rect.width()).clamp(5., 60.) } else { 6. };
            let col = if k == 0 { theme::KEY } else { Color32::from_rgb(120, 220, 255) };
            painter.circle_stroke(p, r, egui::Stroke::new(1.5, col));
            painter.text(p + Vec2::new(r + 3., -r), egui::Align2::LEFT_BOTTOM, if d.mode == Mode::Minibrots { format!("p{}", f.period) } else { format!("{:.2}", f.score) }, egui::FontId::proportional(11.), col);
        }
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.discover.open { return; }
    let mut open = true;
    let mut action = None;
    if app.prefs.discover_detached {
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("discover-native"),
            egui::ViewportBuilder::default().with_title("Discover - Dynamics Laboratory").with_icon(theme::app_icon()).with_inner_size([760.,620.]).with_min_inner_size([500.,320.]),
            |ui, _class| {
                if ui.ctx().input(|i| i.viewport().close_requested()) { open = false; return; }
                discovery_header(app, ui, &mut open);
                ui.separator();
                action = discovery_ui(app,ui);
            },
        );
    } else {
        egui::Window::new("Discover").id(egui::Id::new("discover")).title_bar(false).default_width(740.).default_height(600.).show(ctx, |ui| {
            discovery_header(app, ui, &mut open);
            ui.separator();
            action = discovery_ui(app,ui);
        });
    }
    app.discover.open = open;
    discovery_action(app,action);
}
fn discovery_header(app: &mut App, ui: &mut egui::Ui, open: &mut bool) {
    ui.horizontal(|ui| {
        ui.strong("Discover");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Close").clicked() { *open = false; }
            let detached = app.prefs.discover_detached;
            if ui.small_button(if detached { "Dock" } else { "Pop out" })
                .on_hover_text(if detached { "Return Discover inside the editor" } else { "Open a separate window you can move to another monitor" }).clicked() {
                app.prefs.discover_detached = !detached;
            }
        });
    });
}
fn discovery_ui(app: &mut App, ui: &mut egui::Ui) -> Option<(usize,&'static str)> {
    let blocked = app.discovery_region().err();
    let mut action = None;
        let d = &mut app.discover;
        let busy = d.rx.is_some();
        let old_mode = d.mode;
        ui.add_enabled_ui(!busy, |ui| {
        theme::segmented(ui, &mut d.mode, &[
            (Mode::Minibrots, "Minibrot finder", "Find miniature copies of the Mandelbrot set inside the view: period, location and size."),
            (Mode::JuliaLikeness, "Julia likeness", "Score how closely the set near each boundary point c resembles the Julia set J_c (Tan Lei)."),
        ]);
        theme::note(ui, match d.mode {
            Mode::Minibrots => "Seeds a grid over the active Mandelbrot panel, estimates each seed's period from its atom domain, refines the nucleus with Newton's method and estimates the minibrot size. Results are numerical (f64).",
            Mode::JuliaLikeness => "Picks the grid points nearest the boundary, then compares the local set with J_c around c over 5 scales × 8 rotations. Correlation near 1 means strong visual similarity — evidence, not proof.",
        });
        ui.horizontal(|ui| {
            ui.label("Seed grid");
            ui.add(egui::DragValue::new(&mut d.grid).range(4..=64));
            match d.mode {
                Mode::Minibrots => {
                    ui.label("max period");
                    ui.add(egui::DragValue::new(&mut d.max_period).range(2..=5000));
                }
                Mode::JuliaLikeness => {
                    ui.label("candidates");
                    ui.add(egui::DragValue::new(&mut d.candidates).range(1..=64));
                }
            }
            ui.checkbox(&mut d.show_markers, "Show on image");
        });
        });
        if old_mode != d.mode { d.results.clear(); d.status.clear(); d.status_error = false; d.total = 0; d.search_area.clear(); }
        if let Some(reason) = &blocked { theme::warn(ui,reason); }
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy && blocked.is_none(), egui::Button::new("Search the active panel").fill(theme::ACCENT_DIM)).clicked() { action = Some((0,"run")); }
            if ui.add_enabled(!busy,egui::Button::new("Run known minibrot check")).on_hover_text("Moves this panel near the known period-3 minibrot at -1.754877666 and searches it. Timeline keys are kept.").clicked() { action = Some((0,"example")); }
        });
        if blocked.is_some() && !busy && ui.button("Zoom out here to searchable depth").on_hover_text("Keeps the centre and sets span to 1e-10. Timeline keys are kept.").clicked() { action = Some((0,"out")); }
        if !d.search_area.is_empty() { theme::note(ui,&d.search_area); }
        if busy {
            ui.horizontal(|ui| {
                let done = d.progress.load(Ordering::Relaxed);
                let fraction = done as f32 / d.total.max(1) as f32;
                ui.spinner();
                ui.add(egui::ProgressBar::new(fraction).desired_width(280.).text(format!("{} / {} checked ({:.0}%)",done,d.total,100.*fraction)).animate(true));
                ui.label(format!("{:.1}s",d.started.as_ref().map_or(0.,|t|t.elapsed().as_secs_f64())));
                if ui.button("Cancel").clicked() { d.cancel.store(true, Ordering::Relaxed); }
            });
        } else if !d.status.is_empty() {
            if d.status_error { theme::warn(ui,&d.status); } else { ui.label(egui::RichText::new(&d.status).strong()); }
        }
        if !d.results.is_empty() && ui.button("Export CSV").clicked() { action = Some((0,"csv")); }
        if d.results.is_empty() && !busy {
            theme::note(ui,if d.total == 0 { "No search results yet. Run a search, or use the known minibrot check to test the finder." } else { "No candidates found in this run. Try a larger view, more seeds or a higher period limit. This does not prove there are no minibrots here." });
        }
        ui.separator();
        ui.strong("Create timeline zoom");
        ui.horizontal_wrapped(|ui| {
            ui.label("Start at frame 0 from:");
            ui.selectable_value(&mut d.zoom_full_brot, false, "Current view");
            ui.selectable_value(&mut d.zoom_full_brot, true, "Full Mandelbrot");
            ui.label("End frame");
            ui.add(egui::DragValue::new(&mut d.zoom_end).range(1..=1200));
        });
        ui.label(format!("Replaces timeline keys; other panels stay still. {:.2} seconds at {} fps.", d.zoom_end as f64 / app.experiment.timeline.fps as f64, app.experiment.timeline.fps));
        if ui.add_enabled(!busy, egui::Button::new("Create timeline zoom and cache preview")).clicked() { action = Some((0,"timeline")); }
        if !d.zoom_status.is_empty() { ui.add(egui::Label::new(&d.zoom_status).wrap()); }
        ui.separator();
        egui::ScrollArea::both().auto_shrink([false, false]).max_height(ui.available_height().max(80.)).show(ui, |ui| {
            let row_width = ui.available_width().max(560.);
            egui::Grid::new("discover-results").striped(true).num_columns(4).show(ui, |ui| {
                let minis = d.mode == Mode::Minibrots;
                ui.label(egui::RichText::new("#").color(theme::MUTED));
                ui.label(egui::RichText::new("c").color(theme::MUTED));
                ui.label(egui::RichText::new(if minis { "period / size" } else { "likeness" }).color(theme::MUTED));
                ui.label("");
                ui.end_row();
                for (k, f) in d.results.iter().enumerate() {
                    ui.label(format!("{}", k + 1));
                    ui.label(egui::RichText::new(format!("{:.10} {:+.10}i", f.re, f.im)).monospace().small());
                    if minis {
                        ui.label(format!("p{} · {:.2e}", f.period, f.size));
                    } else {
                        ui.label(format!("{:.3} (×{} ∠{:.0}°)", f.score, f.size, f.angle.to_degrees()));
                    }
                    // Let the action cell absorb the spare width, with its buttons on the right.
                    let actions_width = (row_width - (ui.cursor().left() - ui.max_rect().left())).max(130.);
                    ui.allocate_ui_with_layout(egui::vec2(actions_width, 24.), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if minis {
                        if ui.small_button("Zoom target").on_hover_text("Set the destination for Create timeline zoom").clicked() { action = Some((k, "target")); }
                    } else if ui.small_button("Open J_c").on_hover_text("Open the Julia set for this c in a new panel").clicked() { action = Some((k, "julia")); }
                    if ui.small_button("Go").on_hover_text("Show this location in the panel").clicked() {
                        action = Some((k, "go"));
                    }
                    });
                    ui.end_row();
                }
            });
        });
    action
}
fn discovery_action(app: &mut App, action: Option<(usize,&str)>) {
    if let Some((k, a)) = action {
        match a {
            "timeline" => { if let Err(e) = app.create_discovery_zoom(app.discover.zoom_full_brot, app.discover.zoom_end) { app.discover.zoom_status = format!("Could not finish creating/caching zoom: {e}"); } },
            "example" => { if let Err(e) = app.discovery_example() { app.discover.status = e; app.discover.status_error = true; } },
            "out" => {
                let v = &mut app.experiment.views[app.active];
                if v.settings.source == Source::Mandelbrot && v.detail.enabled {
                    v.detail.set_log10_span(-10.);
                    app.timeline_runtime.playing = false;
                    app.panels[app.active].detail.pilot_running = false;
                    app.panels[app.active].detail.force = true;
                    app.discover.status = "View zoomed out to span 1e-10. Press Search to inspect this area.".into(); app.discover.status_error = false;
                } else { app.discover.status = "Choose a Mandelbrot pixel-image panel first".into(); app.discover.status_error = true; }
            }
            "run" => {
                if let Err(e) = app.start_discovery() {
                    app.discover.status = e;
                    app.discover.status_error = true;
                }
            }
            "csv" => {
                let mut s = String::from("rank,re,im,period,size_or_scale,angle,score\n");
                for (k, f) in app.discover.results.iter().enumerate() {
                    s += &format!("{},{:.17},{:.17},{},{:e},{},{}\n", k + 1, f.re, f.im, f.period, f.size, f.angle, f.score);
                }
                let path = root().join("discoveries.csv");
                match fs::write(&path, s) {
                    Ok(()) => app.toast(format!("Saved {}", path.display())),
                    Err(e) => app.toast_error(e.to_string()),
                }
            }
            _ => {
                let f = app.discover.results[k].clone();
                match a {
                    "go" => app.go_to_finding(&f, false),
                    "target" => app.go_to_finding(&f, true),
                    _ => app.open_julia(&f),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn finish_search(app: &mut App) {
        let ctx = egui::Context::default();
        let started = std::time::Instant::now();
        while app.discover.rx.is_some() {
            app.poll_discovery(&ctx);
            assert!(started.elapsed().as_secs() < 10,"search did not finish");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    #[test]
    fn discovery_zoom_keys_start_end_and_builds_preview() {
        for full in [false, true] {
            let mut app = App::default();
            app.panels[0].canvas = [160,120];
            let d = &mut app.experiment.views[0].detail;
            d.enabled = true; d.center = ["-1.7".into(), "0".into()]; d.span = 0.3;
            d.target = ["-1.754877666246693".into(), "0".into()]; d.target_span = 0.02;
            d.preview_width = 160; d.supersample = 1; d.iterations = 100;
            let original = d.center.clone();
            app.create_discovery_zoom(full, 2).unwrap();
            let t = &app.experiment.timeline;
            assert_eq!((t.frame,t.end,t.keys.len()), (0,2,2));
            let first = t.sample(0,&app.experiment.views).unwrap();
            let last = t.sample(2,&app.experiment.views).unwrap();
            assert_eq!(first[0].detail.center, if full { ["-0.5".into(),"0".into()] } else { original });
            assert_eq!(last[0].detail.center,first[0].detail.target);
            assert_eq!(last[0].detail.span,0.02);
            let mid = t.sample(1,&app.experiment.views).unwrap();
            assert!(mid[0].detail.span > 0.02 && mid[0].detail.span < first[0].detail.span);
            let rx = app.timeline_runtime.cache_rx.take().unwrap();
            for _ in 0..3 { assert!(rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap().is_ok()); }
            assert!(app.create_discovery_zoom(full,0).is_err());
        }
    }
    #[test]
    fn discover_ui_pipeline_finds_known_period_three_and_go_clears_deep_zoom() {
        let mut app = App::default(); app.panels[0].canvas = [1280,720];
        app.control_call("discover",&serde_json::json!({"action":"example"})).unwrap();
        finish_search(&mut app);
        assert_eq!(app.discover.progress.load(Ordering::Relaxed),576);
        assert!(app.discover.status.starts_with("Search complete"));
        let (index,found) = app.discover.results.iter().enumerate().find(|(_,f)| f.period == 3 && (f.re + 1.7548776662466927).abs() < 1e-12).unwrap();
        let c = C::new(found.re,found.im);
        // Independent period-3 nucleus polynomial, with smaller periods excluded.
        assert!((c*c*c + 2.*c*c + c + 1.).norm() < 1e-12);
        assert!(c.norm() > 1. && (c*c+c).norm() > 1.);
        let index = index;
        app.experiment.views[0].detail.set_log10_span(-250012.);
        app.control_call("discover",&serde_json::json!({"action":"go","index":index})).unwrap();
        assert_eq!(app.experiment.views[0].detail.span_decades,0);
        assert!(app.experiment.views[0].detail.span > 0.01);
        let ctx = egui::Context::default(); theme::apply(&ctx);
        let output = ctx.run_ui(Default::default(), |_| window(&mut app,&ctx));
        assert!(!output.shapes.is_empty());
    }
    #[test]
    fn discovery_reports_blocked_depth_and_empty_search_explicitly() {
        let mut app = App::default(); app.experiment.views[0].detail.enabled = true;
        // Julia likeness reaches 1e-300; minibrot search works at any depth. Checking only the
        // stored f64 span would incorrectly allow this extended zoom.
        app.discover.mode = Mode::JuliaLikeness;
        app.experiment.views[0].detail.span = 3.; app.experiment.views[0].detail.span_decades = 310;
        assert!(app.start_discovery().unwrap_err().contains("1e-300"));
        assert!(app.discover.status_error); assert!(app.discover.rx.is_none());
        app.discover.mode = Mode::Minibrots;
        let d = &mut app.experiment.views[0].detail;
        d.center = ["3".into(),"0".into()]; d.span = 0.01; d.span_decades = 0;
        app.discover.grid = 4; app.discover.max_period = 2;
        app.start_discovery().unwrap(); finish_search(&mut app);
        assert!(app.discover.results.is_empty());
        assert!(app.discover.status.contains("0 result(s), 16 / 16 checked"));
        assert!(!app.discover.status_error);
    }
    #[test]
    fn deep_minibrot_search_finds_exact_nuclei_far_below_f64_search_range() {
        let stop = AtomicBool::new(false);
        let m = deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 80, &stop).unwrap();
        let found = find_minibrots_deep(&m.c, -30., 0.6, 16, 3000, 8, &stop, &AtomicUsize::new(0)).unwrap();
        assert!(!found.is_empty(), "no minibrots found near M(4,1) at 1e-30");
        for f in &found {
            let o = f.offset.unwrap();
            assert!(o[0].abs() < 1. && o[1].abs() < 1., "{f:?}");
            assert!(f.size_log10.unwrap() < -30., "{f:?}");
            // The exact nucleus really is periodic: z_p ≈ 0 relative to the size.
            let n = crate::big::limbs_for_log10(f.size_log10.unwrap() - 10.);
            let c = f.exact.as_ref().unwrap();
            let (cr, ci) = (crate::big::Big::parse(&c[0], n).unwrap(), crate::big::Big::parse(&c[1], n).unwrap());
            let (mut zr, mut zi) = (crate::big::Big::zero(), crate::big::Big::zero());
            for _ in 0..f.period {
                let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
                let ri = zr.mul(&zi, n);
                zr = sq.add(&cr, n);
                zi = ri.add(&ri, n).add(&ci, n);
            }
            let zp = zr.to_f64().hypot(zi.to_f64());
            assert!(zp < 10f64.powf(f.size_log10.unwrap()), "|z_p| = {zp:e} for {f:?}");
        }
        // Going to a deep result centres the view exactly and zooms to the minibrot.
        let mut app = App::default();
        app.discover.mode = Mode::Minibrots;
        app.go_to_finding(&found[0], false);
        let d = &app.experiment.views[0].detail;
        assert_eq!(&d.center, found[0].exact.as_ref().unwrap());
        assert!((d.log10_span() - (found[0].size_log10.unwrap() + 6f64.log10())).abs() < 1e-6);
    }
    #[test]
    fn deep_julia_search_and_any_depth_minibrots() {
        let stop = AtomicBool::new(false);
        let m = deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 400, &stop).unwrap();
        // Near a Misiurewicz point the Mandelbrot set resembles its Julia set (Tan Lei), so the
        // deep search should report a strong match at 1e-25.
        let found = scan_julia_deep(&m.c, -25., 0.6, 12, 3, 600, &stop, &AtomicUsize::new(0)).unwrap();
        assert!(!found.is_empty());
        assert!(found[0].exact.is_some() && found[0].score > 0.3, "best Julia likeness {:?}", found[0]);
        // Below 1e-300: minibrots from the exact centre orbit's returns to 0.
        let deep = find_minibrots_any_depth(&m.c, -350., 0.6, 6, 4000, 3, &stop, &AtomicUsize::new(0)).unwrap();
        for f in &deep {
            assert!(f.offset.unwrap()[0].abs() < 1. && f.size_log10.unwrap() < -350., "{f:?}");
        }
        // Any-depth results are genuine nuclei inside the view: z_p returns to ~0.
        let a = find_minibrots_any_depth(&m.c, -30., 0.6, 8, 400, 4, &stop, &AtomicUsize::new(0)).unwrap();
        assert!(!a.is_empty());
        for f in &a {
            assert!(f.offset.unwrap()[0].abs() < 1. && f.offset.unwrap()[1].abs() < 1.);
            let n = crate::big::limbs_for_log10(f.size_log10.unwrap() - 10.);
            let c = f.exact.as_ref().unwrap();
            let (cr, ci) = (crate::big::Big::parse(&c[0], n).unwrap(), crate::big::Big::parse(&c[1], n).unwrap());
            let (mut zr, mut zi) = (crate::big::Big::zero(), crate::big::Big::zero());
            for _ in 0..f.period {
                let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
                let ri = zr.mul(&zi, n);
                zr = sq.add(&cr, n);
                zi = ri.add(&ri, n).add(&ci, n);
            }
            assert!(zr.to_f64().hypot(zi.to_f64()) < 1e-6, "{f:?}");
            assert!(f.size_log10.unwrap() < -30., "{f:?}");
        }
    }
    #[test]
    fn cancelled_discovery_reports_cancellation_instead_of_completion() {
        let mut app = App::default();
        let d = &mut app.experiment.views[0].detail;
        d.enabled = true; d.center = ["-0.743643887037151".into(),"0.131825904205330".into()]; d.span = 0.001;
        app.discover.grid = 64; app.discover.max_period = 5000;
        app.start_discovery().unwrap(); app.cancel_discovery(); finish_search(&mut app);
        assert!(app.discover.status.starts_with("Cancelled"));
    }
    #[test]
    fn discover_docks_and_detaches_without_losing_results() {
        let mut app = App::default(); app.discovery_example().unwrap(); finish_search(&mut app);
        let count = app.discover.results.len(); assert!(count > 0);
        let ctx = egui::Context::default(); theme::apply(&ctx);
        for action in ["dock","detach","dock"] {
            app.control_call("discover",&serde_json::json!({"action":action})).unwrap();
            let output = ctx.run_ui(Default::default(), |_| window(&mut app,&ctx));
            assert!(!output.shapes.is_empty());
            assert_eq!(app.discover.results.len(),count);
            assert_eq!(app.prefs.discover_detached,action == "detach");
        }
        let restored: crate::prefs::Prefs = serde_json::from_value(serde_json::to_value(&app.prefs).unwrap()).unwrap();
        assert!(!restored.discover_detached);
        let defaults: crate::prefs::Prefs = serde_json::from_str("{}").unwrap(); assert!(!defaults.discover_detached);
    }
    /// One-off: a minibrot of size ≈ 1e-277 (to match the 2010 "2.1e275" zoom), reached past a
    /// seahorse-valley Misiurewicz point. `cargo test find_2010_target -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn find_2010_target() {
        let stop = AtomicBool::new(false);
        let m = deep_misiurewicz_near(&["-0.7436438870371".into(), "0.1318259042053".into()], None, 700, 0.01, &stop).unwrap();
        eprintln!("M({},{}) |λ|={:.4} c = {} {}", m.preperiod, m.period, m.multiplier.norm(), &m.c[0][..40], &m.c[1][..40]);
        // DEPTH = log10 of the wanted minibrot size (default −277); search at half that depth.
        let depth: f64 = std::env::var("DEPTH").ok().and_then(|s| s.parse().ok()).unwrap_or(-277.);
        for l in [depth / 2. - 0.5, depth / 2., depth / 2. + 0.5] {
            let found = find_minibrots_deep(&m.c, l, 0.75, 24, 5000, 40, &stop, &AtomicUsize::new(0)).unwrap();
            for f in found.iter().take(12) {
                eprintln!("span 1e{l}: period {} size 1e{:.2}", f.period, f.size_log10.unwrap_or(f.size.log10()));
            }
            if let Some(f) = found.iter().filter(|f| f.size_log10.is_some_and(|s| (depth - 5. ..depth + 5.).contains(&s))).min_by_key(|f| f.period) {
                let ex = f.exact.clone().unwrap();
                std::fs::write(std::env::var("TARGET_OUT").unwrap(), serde_json::json!({"re": ex[0], "im": ex[1], "period": f.period, "size_log10": f.size_log10, "m": m.c}).to_string()).unwrap();
                eprintln!("CHOSEN period {} size 1e{:.2}", f.period, f.size_log10.unwrap());
                return;
            }
        }
        panic!("no target");
    }
    #[test]
    fn misiurewicz_finder_refines_known_points() {
        let stop = AtomicBool::new(false);
        // c = i: 0 → i → −1+i → −i → −1+i, preperiod 2, period 2, λ = 2(−1+i)·2(−i) = 4(1+i).
        let m = deep_misiurewicz(&["0.02".into(), "0.98".into()], None, 80, &stop).unwrap();
        assert_eq!((m.preperiod, m.period), (2, 2), "{m:?}");
        let off = |s: &str, v: &str| crate::big::Big::parse(s, 6).unwrap().sub(&crate::big::Big::parse(v, 6).unwrap(), 6).to_f64().abs();
        assert!(off(&m.c[0], "0") < 1e-78 && off(&m.c[1], "1") < 1e-78, "{m:?}");
        assert!((m.multiplier - C::new(4., 4.)).norm() < 1e-9);
        // c = −2 (tip): 0 → −2 → 2 → 2, M(2,1); c ≈ −0.1011+0.9563i is M(4,1) (z₄ = −z₃).
        let tip = deep_misiurewicz(&["-1.999".into(), "0".into()], Some((2, 1)), 40, &stop).unwrap();
        assert!(off(&tip.c[0], "-2") < 1e-38);
        let detected = deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], None, 60, &stop).unwrap();
        assert_eq!((detected.preperiod, detected.period), (4, 1));
        let m31 = deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 300, &stop).unwrap();
        let c = C::new(m31.c[0][..20].parse().unwrap(), m31.c[1][..20].parse().unwrap());
        let z = |m: usize| (0..m).fold(C::new(0., 0.), |z, _| z * z + c);
        assert!((z(5) - z(4)).norm() < 1e-12 && m31.c[0].len() > 250, "{m31:?}");
    }
    #[test]
    fn finds_known_minibrots_with_correct_periods() {
        // Period-3 minibrot nucleus on the real axis: c ≈ −1.754877666.
        let (c, res) = nucleus(C::new(-1.75, 0.), 3, 1e-14).unwrap();
        assert!((c.re + 1.7548776662466927).abs() < 1e-12 && c.im.abs() < 1e-12 && res < 1e-10);
        assert_eq!(true_period(c, 6, 1e-7), 3);
        let (size, _) = minibrot_size(c, 3);
        assert!((0.01..0.03).contains(&size), "size {size}");
        let found = find_minibrots(C::new(-1.76, 0.), 0.05, 1., 12, 50, &AtomicBool::new(false), &AtomicUsize::new(0));
        assert!(found.iter().any(|f| f.period == 3 && (f.re + 1.7548776662466927).abs() < 1e-9), "{found:?}");
        // The main cardioid's nucleus is period 1 at 0.
        assert_eq!(true_period(C::new(0., 0.), 4, 1e-9), 1);
    }
    #[test]
    fn deep_nucleus_matches_f64_newton_and_reaches_depth() {
        let stop = AtomicBool::new(false);
        let (c, p, size) = deep_nucleus(&["-1.75".into(), "0".into()], 0.01, 50, &stop).unwrap();
        assert_eq!(p, 3);
        assert!((c[0].parse::<f64>().unwrap() + 1.7548776662466927).abs() < 1e-12);
        let (s3, _) = minibrot_size(C::new(-1.7548776662466927, 0.), 3);
        assert!((size / s3 - 1.).abs() < 1e-6);
        // A deep seahorse-valley nucleus: much smaller than f64 could locate.
        let (c, p, size) = deep_nucleus(&["-0.743643887037151".into(), "0.131825904205330".into()], 1e-12, 20000, &stop).unwrap();
        assert!(p > 50 && size < 1e-12 && size > 0., "p{p} size {size:e}");
        assert!(c[0].len() > 20);
    }
    #[test]
    #[ignore = "explore: cargo test --release plan_dive -- --ignored --nocapture"]
    fn plan_dive() {
        use crate::big::{Big, limbs_for_span};
        let stop = AtomicBool::new(false);
        let (c, p, _) = deep_nucleus(&["-0.743643887037151".into(), "0.131825904205330".into()], 1e-10, 20000, &stop).unwrap();
        let s = deep_scale(&c, p, 1e-16).unwrap();
        println!("NUCLEUS p{p}\nRE {}\nIM {}\nSCALE {:e} {:e} |s| {:e}", c[0], c[1], s.re, s.im, s.norm());
        // The minibrot is ≈ N + s·w for main-set coordinates w; map the main seahorse point.
        let w = C::new(-0.743643887037151, 0.131825904205330);
        let off = s * w;
        let n = limbs_for_span(1e-30);
        let re = Big::parse(&c[0], n).unwrap().add(&Big::from_f64(off.re, n), n).decimal(40);
        let im = Big::parse(&c[1], n).unwrap().add(&Big::from_f64(off.im, n), n).decimal(40);
        println!("MINI_SEAHORSE\nRE {re}\nIM {im}");
    }
    #[test]
    #[ignore = "explore: cargo test --release explore_deep -- --ignored --nocapture"]
    fn explore_deep_chain() {
        use crate::big::{Big, limbs_for_span};
        let stop = AtomicBool::new(false);
        let mut seed = ["-0.743643887037151".to_string(), "0.131825904205330".to_string()];
        let mut span = 1e-10;
        let mut last_period = 0;
        for step in 0..8 {
            let r = deep_nucleus_above(&seed, span, last_period, 400_000, &stop);
            let Ok((c, p, size)) = r else { println!("CHAIN stop at {step}: {}", r.err().unwrap()); break };
            last_period = p;
            println!("CHAIN {step}: period {p} size {size:.3e}\nRE {}\nIM {}", c[0], c[1]);
            // Next seed: a little outside this minibrot, in its decorations (3.3 sizes away).
            let n = limbs_for_span(size * 1e-6);
            let off = size * 3.3;
            seed = [Big::parse(&c[0], n).unwrap().add(&Big::from_f64(off * 0.6, n), n).decimal(crate::big::digits_for_span(size * 1e-4)), Big::parse(&c[1], n).unwrap().add(&Big::from_f64(off * 0.8, n), n).decimal(crate::big::digits_for_span(size * 1e-4))];
            span = size;
        }
    }
    #[test]
    fn julia_likeness_scores_a_misiurewicz_point_highly() {
        // c = i is a Misiurewicz point: the set near i resembles J_i near i (Tan Lei).
        let (s, _, _) = julia_likeness(C::new(0., 1.), 0.02, 24, 300, &AtomicBool::new(false));
        // A point deep inside the cardioid has no boundary structure to match.
        let (flat, _, _) = julia_likeness(C::new(-0.1, 0.1), 0.02, 24, 300, &AtomicBool::new(false));
        assert!(s > 0.3 && s > flat, "misiurewicz {s} vs interior {flat}");
    }
}
