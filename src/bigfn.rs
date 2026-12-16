//! Transcendental functions on `Big` (and complex pairs of them), for reference orbits of
//! custom formulas at arbitrary precision: π (Machin), exp and sin/cos (series with argument
//! reduction), ln (Newton on exp), sqrt (Newton), atan2 (Newton on sin/cos), and the complex
//! functions built from them.
use crate::big::Big;

/// Working precision: n limbs plus guard limbs.
fn guard(n: usize) -> usize {
    n + 2
}
/// log2 |x| (−∞ for zero).
fn log2(x: &Big) -> f64 {
    if x.is_zero() {
        return f64::NEG_INFINITY;
    }
    let (m, e) = x.to_floatexp();
    m.abs().log2() + e as f64
}
fn small(x: &Big, n: usize) -> bool {
    x.is_zero() || log2(x) < -(n as f64 * 64.) - 8.
}
/// atan(1/k) by its alternating series (k ≥ 2).
fn atan_inv(k: u64, n: usize) -> Big {
    let k2 = k * k;
    let mut power = Big::from_f64(1., n).div_small_pub(k, n); // 1/k
    let mut sum = power.clone();
    let mut j = 1u64;
    loop {
        power = power.div_small_pub(k2, n);
        let term = power.div_small_pub(2 * j + 1, n);
        if small(&term, n) {
            break;
        }
        sum = if j % 2 == 1 { sum.sub(&term, n) } else { sum.add(&term, n) };
        j += 1;
    }
    sum
}
/// π = 16 atan(1/5) − 4 atan(1/239), cached per precision.
pub fn pi(n: usize) -> Big {
    use std::sync::Mutex;
    static CACHE: Mutex<Vec<(usize, Big)>> = Mutex::new(Vec::new());
    if let Some((_, p)) = CACHE.lock().unwrap().iter().find(|(m, _)| *m >= n) {
        return p.clone();
    }
    let g = guard(n);
    let p = atan_inv(5, g).mul_f64(16., g).sub(&atan_inv(239, g).mul_f64(4., g), g);
    CACHE.lock().unwrap().push((n, p.clone()));
    p
}
/// e^x: reduce x by 2^k until tiny, sum the series, square k times.
pub fn exp(x: &Big, n: usize) -> Big {
    let g = guard(n) + 1;
    if x.is_zero() {
        return Big::from_f64(1., g);
    }
    let k = (log2(x) + 12.).max(0.).ceil() as i64;
    let r = x.clone().mul_pow2(-k, g);
    let one = Big::from_f64(1., g);
    let (mut sum, mut term) = (one.clone(), one);
    for j in 1u64.. {
        term = term.mul(&r, g).div_small_pub(j, g);
        if small(&term, g) {
            break;
        }
        sum = sum.add(&term, g);
    }
    for _ in 0..k {
        sum = sum.mul(&sum, g);
    }
    sum
}
/// (sin x, cos x): reduce modulo 2π, halve 2^k times, series, then double-angle k times.
pub fn sin_cos(x: &Big, n: usize) -> (Big, Big) {
    let g = guard(n) + 1;
    let tau = pi(g).mul_f64(2., g);
    let turns = (x.to_f64() / tau.to_f64()).round();
    let x = x.sub(&tau.mul_f64(turns, g), g);
    let k = if x.is_zero() { 0 } else { (log2(&x) + 12.).max(0.).ceil() as i64 };
    let r = x.mul_pow2(-k, g);
    let r2 = r.mul(&r, g);
    // sin r = r − r³/3! + …, cos r = 1 − r²/2! + …
    let (mut s, mut c) = (r.clone(), Big::from_f64(1., g));
    let (mut ts, mut tc) = (r.clone(), Big::from_f64(1., g));
    for j in 1u64.. {
        ts = ts.mul(&r2, g).div_small_pub((2 * j) * (2 * j + 1), g).neg();
        tc = tc.mul(&r2, g).div_small_pub((2 * j - 1) * (2 * j), g).neg();
        if small(&ts, g) && small(&tc, g) {
            break;
        }
        s = s.add(&ts, g);
        c = c.add(&tc, g);
    }
    for _ in 0..k {
        let s2 = s.mul(&c, g).mul_f64(2., g);
        c = Big::from_f64(1., g).sub(&s.mul(&s, g).mul_f64(2., g), g);
        s = s2;
    }
    (s, c)
}
/// Natural log of x > 0 by Halley's iteration y ← y + 2(x − e^y)/(x + e^y) from an f64 seed.
pub fn ln(x: &Big, n: usize) -> Big {
    let g = guard(n);
    let (m, e) = x.to_floatexp();
    let mut y = Big::from_f64(m.abs().ln() + e as f64 * std::f64::consts::LN_2, g);
    let mut bits = 50usize;
    while bits < g * 64 + 64 {
        let ey = exp(&y, g);
        y = y.add(&x.sub(&ey, g).mul_f64(2., g).div(&x.add(&ey, g), g), g);
        bits *= 3;
    }
    y
}
/// √x for x ≥ 0 by Newton's iteration y ← (y + x/y)/2.
pub fn sqrt(x: &Big, n: usize) -> Big {
    let g = guard(n);
    if x.is_zero() || x.is_negative() {
        return Big::zero();
    }
    let (m, e) = x.to_floatexp();
    let seed = if e % 2 == 0 { (m.sqrt(), e / 2) } else { ((2. * m).sqrt(), (e - 1) / 2) };
    let mut y = Big::from_f64(seed.0, g).mul_pow2(seed.1, g);
    let mut bits = 50usize;
    while bits < g * 64 + 64 {
        y = y.add(&x.div(&y, g), g).mul_pow2(-1, g);
        bits *= 2;
    }
    y
}
/// atan2(y, x) by Newton's iteration on θ from an f64 seed:
/// θ ← θ + (y cos θ − x sin θ)/(x cos θ + y sin θ).
pub fn atan2(y: &Big, x: &Big, n: usize) -> Big {
    let g = guard(n);
    let mut t = Big::from_f64(y.to_f64().atan2(x.to_f64()), g);
    let mut bits = 50usize;
    while bits < g * 64 + 64 {
        let (s, c) = sin_cos(&t, g);
        let num = y.mul(&c, g).sub(&x.mul(&s, g), g);
        let den = x.mul(&c, g).add(&y.mul(&s, g), g);
        t = t.add(&num.div(&den, g), g);
        bits *= 2;
    }
    t
}
pub type Cb = (Big, Big);
pub fn cmul(a: &Cb, b: &Cb, n: usize) -> Cb {
    (a.0.mul(&b.0, n).sub(&a.1.mul(&b.1, n), n), a.0.mul(&b.1, n).add(&a.1.mul(&b.0, n), n))
}
pub fn cdiv(a: &Cb, b: &Cb, n: usize) -> Cb {
    let d = b.0.mul(&b.0, n).add(&b.1.mul(&b.1, n), n).recip(n);
    let num = cmul(a, &(b.0.clone(), b.1.clone().neg()), n);
    (num.0.mul(&d, n), num.1.mul(&d, n))
}
pub fn cexp(a: &Cb, n: usize) -> Cb {
    let r = exp(&a.0, n);
    let (s, c) = sin_cos(&a.1, n);
    (r.mul(&c, n), r.mul(&s, n))
}
pub fn csin(a: &Cb, n: usize) -> Cb {
    let (s, c) = sin_cos(&a.0, n);
    let (sh, ch) = sinh_cosh(&a.1, n);
    (s.mul(&ch, n), c.mul(&sh, n))
}
pub fn ccos(a: &Cb, n: usize) -> Cb {
    let (s, c) = sin_cos(&a.0, n);
    let (sh, ch) = sinh_cosh(&a.1, n);
    (c.mul(&ch, n), s.mul(&sh, n).neg())
}
fn sinh_cosh(x: &Big, n: usize) -> (Big, Big) {
    let e = exp(x, n);
    let ei = e.recip(n);
    (e.sub(&ei, n).mul_pow2(-1, n), e.add(&ei, n).mul_pow2(-1, n))
}
pub fn csinh(a: &Cb, n: usize) -> Cb {
    let (sh, ch) = sinh_cosh(&a.0, n);
    let (s, c) = sin_cos(&a.1, n);
    (sh.mul(&c, n), ch.mul(&s, n))
}
pub fn ccosh(a: &Cb, n: usize) -> Cb {
    let (sh, ch) = sinh_cosh(&a.0, n);
    let (s, c) = sin_cos(&a.1, n);
    (ch.mul(&c, n), sh.mul(&s, n))
}
pub fn ctan(a: &Cb, n: usize) -> Cb {
    cdiv(&csin(a, n), &ccos(a, n), n)
}
pub fn clog(a: &Cb, n: usize) -> Cb {
    let m2 = a.0.mul(&a.0, n).add(&a.1.mul(&a.1, n), n);
    (ln(&m2, n).mul_pow2(-1, n), atan2(&a.1, &a.0, n))
}
pub fn csqrt(a: &Cb, n: usize) -> Cb {
    // √z = √((|z| + x)/2) + i·sign(y)·√((|z| − x)/2).
    let r = sqrt(&a.0.mul(&a.0, n).add(&a.1.mul(&a.1, n), n), n);
    let re = sqrt(&r.add(&a.0, n).mul_pow2(-1, n), n);
    let im = sqrt(&r.sub(&a.0, n).mul_pow2(-1, n), n);
    (re, if a.1.is_negative() { im.neg() } else { im })
}
pub fn cpow(a: &Cb, b: &Cb, n: usize) -> Cb {
    if a.0.is_zero() && a.1.is_zero() {
        return (Big::zero(), Big::zero());
    }
    cexp(&cmul(b, &clog(a, n), n), n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transcendental_functions_match_f64_and_known_digits() {
        let n = 8;
        let p = pi(n).decimal(100);
        assert!(p.starts_with("3.14159265358979323846264338327950288419716939937510582097494459230781640628620899"), "{p}");
        for x in [0.5, -1.3, 2.7, 10.25, 1e-8, 33.0] {
            let b = Big::from_f64(x, n);
            assert!((exp(&b, n).to_f64() - x.exp()).abs() < 1e-14 * x.exp());
            let (s, c) = sin_cos(&b, n);
            assert!((s.to_f64() - x.sin()).abs() < 1e-14 && (c.to_f64() - x.cos()).abs() < 1e-14, "{x}");
            if x > 0. {
                assert!((ln(&b, n).to_f64() - x.ln()).abs() < 1e-14 * x.ln().abs().max(1.), "ln {x}");
                assert!((sqrt(&b, n).to_f64() - x.sqrt()).abs() < 1e-14 * x.sqrt(), "sqrt {x}");
            }
        }
        // High precision: e = exp(1) to 60 digits; sin² + cos² = 1; ln(exp(x)) = x.
        let e = exp(&Big::from_f64(1., n), n).decimal(60);
        assert!(e.starts_with("2.718281828459045235360287471352662497757247093699959574966"), "{e}");
        let x = Big::from_f64(0.7, n);
        let (s, c) = sin_cos(&x, n);
        let one = s.mul(&s, n).add(&c.mul(&c, n), n).sub(&Big::from_f64(1., n), n);
        assert!(one.to_f64().abs() < 1e-140, "{}", one.to_f64());
        assert!(ln(&exp(&x, n), n).sub(&x, n).to_f64().abs() < 1e-140);
        assert!(atan2(&Big::from_f64(1., n), &Big::from_f64(1., n), n).sub(&pi(n).mul_pow2(-2, n), n).to_f64().abs() < 1e-140);
        // Complex: exp(iπ) = −1, sqrt(−4) = 2i, log(−1) = iπ.
        let ipi = (Big::zero(), pi(n));
        let r = cexp(&ipi, n);
        assert!((r.0.to_f64() + 1.).abs() < 1e-140 && r.1.to_f64().abs() < 1e-140);
        let s = csqrt(&(Big::from_f64(-4., n), Big::zero()), n);
        assert!(s.0.to_f64().abs() < 1e-70 && (s.1.to_f64() - 2.).abs() < 1e-140);
        let l = clog(&(Big::from_f64(-1., n), Big::zero()), n);
        assert!(l.0.to_f64().abs() < 1e-140 && l.1.sub(&pi(n), n).to_f64().abs() < 1e-140);
    }
}
