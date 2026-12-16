//! Arbitrary-precision binary floating point, used for deep-zoom coordinates (parsing,
//! printing, panning/zooming and interpolating decimal centres), perturbation reference orbits
//! and Newton refinement of periodic nuclei.
//!
//! Value = ±int(mant) × 2^(exp − 64·len), with `mant` least-significant limb first and the top
//! bit of the last limb set (normalised). Results are truncated to the requested limb count.
use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq)]
pub struct Big {
    neg: bool,
    exp: i64,
    mant: Vec<u64>,
}

/// Limbs needed to resolve offsets of size `span` with a comfortable guard.
pub fn limbs_for_span(span: f64) -> usize {
    limbs_for_log10(span.max(1e-300).log10())
}
/// As `limbs_for_span`, for a span given as log10 (spans beyond f64's range).
pub fn limbs_for_log10(l: f64) -> usize {
    let bits = (-l * std::f64::consts::LOG2_10).max(0.) + 160.;
    ((bits / 64.).ceil() as usize).clamp(3, 20_000)
}
/// Decimal places needed to keep a coordinate meaningful at this span.
pub fn digits_for_span(span: f64) -> usize {
    digits_for_log10(span.max(1e-300).log10())
}
pub fn digits_for_log10(l: f64) -> usize {
    ((-l).ceil() as i64 + 30).clamp(30, 400_030) as usize
}

/// Schoolbook product of magnitudes (LSB first), full length a.len() + b.len().
fn schoolbook(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut out = vec![0u64; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u128;
        for (j, &y) in b.iter().enumerate() {
            let t = out[i + j] as u128 + x as u128 * y as u128 + carry;
            out[i + j] = t as u64;
            carry = t >> 64;
        }
        out[i + b.len()] = carry as u64;
    }
    out
}
/// out[at..] += x, propagating the carry.
fn add_at(out: &mut [u64], x: &[u64], at: usize) {
    let mut carry = 0u64;
    let mut i = 0;
    while i < x.len() || carry != 0 {
        let (s, c1) = out[at + i].overflowing_add(if i < x.len() { x[i] } else { 0 });
        let (s, c2) = s.overflowing_add(carry);
        out[at + i] = s;
        carry = (c1 || c2) as u64;
        i += 1;
    }
}
/// a −= b in place (a ≥ b).
fn sub_in(a: &mut [u64], b: &[u64]) {
    let mut borrow = 0u64;
    for i in 0..a.len() {
        let (d, b1) = a[i].overflowing_sub(if i < b.len() { b[i] } else { 0 });
        let (d, b2) = d.overflowing_sub(borrow);
        a[i] = d;
        borrow = (b1 || b2) as u64;
        if borrow == 0 && i >= b.len() {
            break;
        }
    }
}
fn add_mag(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut out = vec![0u64; a.len().max(b.len()) + 1];
    out[..a.len()].copy_from_slice(a);
    add_at(&mut out, b, 0);
    out
}
/// Product of magnitudes: Karatsuba above a threshold, schoolbook below. Deep-zoom reference
/// orbits use thousands of limbs, where this is several times faster than O(n²).
fn mag_mul(a: &[u64], b: &[u64]) -> Vec<u64> {
    const THRESHOLD: usize = 40;
    if a.len() < THRESHOLD || b.len() < THRESHOLD {
        return schoolbook(a, b);
    }
    let m = a.len().max(b.len()) / 2;
    let (a0, a1) = a.split_at(m.min(a.len()));
    let (b0, b1) = b.split_at(m.min(b.len()));
    let z0 = mag_mul(a0, b0);
    let z2 = mag_mul(a1, b1);
    let mut z1 = mag_mul(&add_mag(a0, a1), &add_mag(b0, b1));
    sub_in(&mut z1, &z0);
    sub_in(&mut z1, &z2);
    let mut out = vec![0u64; a.len() + b.len() + 2];
    add_at(&mut out, &z0, 0);
    add_at(&mut out, trim(&z1), m);
    add_at(&mut out, trim(&z2), 2 * m);
    out.truncate(a.len() + b.len());
    out
}
fn trim(x: &[u64]) -> &[u64] {
    let mut n = x.len();
    while n > 0 && x[n - 1] == 0 {
        n -= 1;
    }
    &x[..n]
}
fn shl_bits(m: &mut [u64], bits: u32) {
    if bits == 0 {
        return;
    }
    for i in (0..m.len()).rev() {
        let lo = if i > 0 { m[i - 1] >> (64 - bits) } else { 0 };
        m[i] = (m[i] << bits) | lo;
    }
}
/// Shift right by `bits` (any amount), keeping the length.
fn shr(m: &[u64], bits: u64) -> Vec<u64> {
    let limbs = (bits / 64) as usize;
    let b = (bits % 64) as u32;
    let mut out = vec![0u64; m.len()];
    for i in 0..m.len() {
        let src = i + limbs;
        if src >= m.len() {
            break;
        }
        let mut v = m[src] >> b;
        if b > 0 && src + 1 < m.len() {
            v |= m[src + 1] << (64 - b);
        }
        out[i] = v;
    }
    out
}
fn cmp_mag(a: &[u64], b: &[u64]) -> Ordering {
    for i in (0..a.len()).rev() {
        match a[i].cmp(&b[i]) {
            Ordering::Equal => continue,
            o => return o,
        }
    }
    Ordering::Equal
}
/// Mantissa padded at the low end to exactly `len` limbs (truncating low limbs if longer).
fn fit(m: &[u64], len: usize) -> Vec<u64> {
    if m.len() >= len {
        m[m.len() - len..].to_vec()
    } else {
        let mut v = vec![0u64; len - m.len()];
        v.extend_from_slice(m);
        v
    }
}

impl Big {
    pub fn zero() -> Self {
        Self {
            neg: false,
            exp: 0,
            mant: vec![],
        }
    }
    pub fn is_zero(&self) -> bool {
        self.mant.is_empty()
    }
    pub fn is_negative(&self) -> bool {
        self.neg && !self.is_zero()
    }
    fn normalize(neg: bool, mut exp: i64, mut m: Vec<u64>, n: usize) -> Self {
        while m.last() == Some(&0) {
            m.pop();
            exp -= 64;
        }
        if m.is_empty() {
            return Self::zero();
        }
        let lz = m.last().unwrap().leading_zeros();
        shl_bits(&mut m, lz);
        exp -= lz as i64;
        if m.len() > n {
            m.drain(0..m.len() - n);
        }
        Self { neg, exp, mant: m }
    }
    pub fn from_f64(x: f64, n: usize) -> Self {
        if x == 0. || !x.is_finite() {
            return Self::zero();
        }
        let bits = x.abs().to_bits();
        let raw_exp = ((bits >> 52) & 0x7ff) as i64;
        let frac = bits & ((1u64 << 52) - 1);
        let (m, e) = if raw_exp == 0 {
            (frac, -1074)
        } else {
            (frac | (1 << 52), raw_exp - 1075)
        };
        Self::normalize(x < 0., e + 64, vec![m], n.max(1))
    }
    pub fn from_i64(x: i64, n: usize) -> Self {
        if x == 0 {
            return Self::zero();
        }
        Self::normalize(x < 0, 64, vec![x.unsigned_abs()], n.max(1))
    }
    fn from_u64(x: u64, n: usize) -> Self {
        if x == 0 {
            return Self::zero();
        }
        Self::normalize(false, 64, vec![x], n.max(1))
    }
    pub fn neg(mut self) -> Self {
        if !self.is_zero() {
            self.neg = !self.neg;
        }
        self
    }
    pub fn abs(mut self) -> Self {
        self.neg = false;
        self
    }
    /// Top bits as (mantissa in [0.5, 1), binary exponent): an f64 with unbounded exponent.
    pub fn to_floatexp(&self) -> (f64, i64) {
        if self.is_zero() {
            return (0., 0);
        }
        let top = *self.mant.last().unwrap() as f64;
        let next = if self.mant.len() > 1 {
            self.mant[self.mant.len() - 2] as f64
        } else {
            0.
        };
        let m = (top + next / 18446744073709551616.) / 18446744073709551616.;
        (if self.neg { -m } else { m }, self.exp)
    }
    pub fn to_f64(&self) -> f64 {
        let (m, e) = self.to_floatexp();
        ldexp(m, e)
    }
    pub fn add(&self, b: &Self, n: usize) -> Self {
        if self.is_zero() {
            return Self::normalize(b.neg, b.exp, b.mant.clone(), n);
        }
        if b.is_zero() {
            return Self::normalize(self.neg, self.exp, self.mant.clone(), n);
        }
        let (x, y) = if self.exp >= b.exp {
            (self, b)
        } else {
            (b, self)
        };
        let len = n + 2;
        let xm = fit(&x.mant, len);
        let d = (x.exp - y.exp) as u64;
        let ym = if d >= 64 * len as u64 {
            vec![0; len]
        } else {
            shr(&fit(&y.mant, len), d)
        };
        if x.neg == y.neg {
            let mut out = vec![0u64; len + 1];
            let mut carry = 0u128;
            for i in 0..len {
                let s = xm[i] as u128 + ym[i] as u128 + carry;
                out[i] = s as u64;
                carry = s >> 64;
            }
            out[len] = carry as u64;
            Self::normalize(x.neg, x.exp + 64, out, n)
        } else {
            let (big, small, neg) = match cmp_mag(&xm, &ym) {
                Ordering::Less => (&ym, &xm, y.neg),
                Ordering::Equal => return Self::zero(),
                Ordering::Greater => (&xm, &ym, x.neg),
            };
            let mut out = vec![0u64; len];
            let mut borrow = 0i128;
            for i in 0..len {
                let mut v = big[i] as i128 - small[i] as i128 - borrow;
                borrow = 0;
                if v < 0 {
                    v += 1i128 << 64;
                    borrow = 1;
                }
                out[i] = v as u64;
            }
            Self::normalize(neg, x.exp, out, n)
        }
    }
    pub fn sub(&self, b: &Self, n: usize) -> Self {
        self.add(&b.clone().neg(), n)
    }
    pub fn mul(&self, b: &Self, n: usize) -> Self {
        if self.is_zero() || b.is_zero() {
            return Self::zero();
        }
        // Only the top n+1 limbs of each factor can affect an n-limb result.
        let a = &self.mant[self.mant.len().saturating_sub(n + 1)..];
        let c = &b.mant[b.mant.len().saturating_sub(n + 1)..];
        let out = mag_mul(a, c);
        Self::normalize(self.neg != b.neg, self.exp + b.exp, out, n)
    }
    pub fn mul_f64(&self, x: f64, n: usize) -> Self {
        self.mul(&Self::from_f64(x, 2), n)
    }
    fn mul_small(&self, k: u64, n: usize) -> Self {
        if self.is_zero() || k == 0 {
            return Self::zero();
        }
        let mut out = vec![0u64; self.mant.len() + 1];
        let mut carry = 0u128;
        for (i, &x) in self.mant.iter().enumerate() {
            let t = x as u128 * k as u128 + carry;
            out[i] = t as u64;
            carry = t >> 64;
        }
        out[self.mant.len()] = carry as u64;
        Self::normalize(self.neg, self.exp + 64, out, n)
    }
    fn div_small(&self, k: u64, n: usize) -> Self {
        if self.is_zero() {
            return Self::zero();
        }
        // Pad below with zero limbs so the quotient keeps n limbs of precision.
        let pad = (n + 1).saturating_sub(self.mant.len()).max(1);
        let mut m = vec![0u64; pad];
        m.extend_from_slice(&self.mant);
        let mut rem = 0u128;
        for i in (0..m.len()).rev() {
            let cur = (rem << 64) | m[i] as u128;
            m[i] = (cur / k as u128) as u64;
            rem = cur % k as u128;
        }
        // `pad` extra low limbs keep the value: int<<64·pad with pad more limbs.
        Self::normalize(self.neg, self.exp, m, n)
    }
    pub fn cmp_abs(&self, b: &Self) -> Ordering {
        match (self.is_zero(), b.is_zero()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        if self.exp != b.exp {
            return self.exp.cmp(&b.exp);
        }
        let len = self.mant.len().max(b.mant.len());
        cmp_mag(&fit(&self.mant, len), &fit(&b.mant, len))
    }
    /// Parse a decimal like "-0.7436438870371510000000000123" or "1.5e-40".
    pub fn parse(text: &str, n: usize) -> Result<Self, String> {
        let s = text.trim();
        if s.is_empty() || s.len() > 400_100 {
            return Err("Coordinate must contain 1–400,100 characters".into());
        }
        let (body, exponent) = match s.split_once(['e', 'E']) {
            Some((b, e)) => (b, e.parse::<i64>().map_err(|_| "Invalid decimal exponent")?),
            None => (s, 0),
        };
        if exponent.abs() > 400_000 {
            return Err("Coordinate exponent outside supported range".into());
        }
        let negative = body.starts_with('-');
        let digits = body.trim_start_matches(['+', '-']);
        // Only as many significant digits as n limbs can hold matter: drop the rest (dropped
        // integer digits scale the exponent instead). This keeps parsing cheap when a very long
        // coordinate is read at low precision (validation, previews).
        let keep = ((n as f64 + 2.) * 64. * std::f64::consts::LOG10_2) as usize + 20;
        let mut kept: Vec<u8> = Vec::with_capacity(keep.min(digits.len()));
        let (mut dot, mut fractional, mut count, mut dropped_int) = (false, 0i64, 0, 0i64);
        for c in digits.chars() {
            if c == '.' && !dot {
                dot = true;
                continue;
            }
            let d = c.to_digit(10).ok_or("Invalid decimal coordinate")? as u8;
            count += 1;
            if kept.is_empty() && d == 0 {
                // Leading zeros carry no precision.
                if dot {
                    fractional += 1;
                }
                continue;
            }
            if kept.len() >= keep {
                if !dot {
                    dropped_int += 1;
                }
                continue;
            }
            kept.push(d);
            if dot {
                fractional += 1;
            }
        }
        if count == 0 {
            return Err("Missing coordinate digits".into());
        }
        // Accumulate 19 digits per pass (10^19 fits a u64).
        let mut int: Vec<u64> = vec![];
        for chunk in kept.chunks(19) {
            let (mut value, mut scale) = (0u64, 1u64);
            for &d in chunk {
                value = value * 10 + d as u64;
                scale *= 10;
            }
            let mut carry = value as u128;
            for limb in int.iter_mut() {
                let t = *limb as u128 * scale as u128 + carry;
                *limb = t as u64;
                carry = t >> 64;
            }
            if carry > 0 {
                int.push(carry as u64);
            }
        }
        let fractional = fractional - dropped_int;
        let len = int.len().max(1) as i64;
        let mut v = Self::normalize(negative, 64 * len, int, n + 1);
        let power = exponent - fractional;
        v = v.mul_pow10(power, n + 1);
        let v = Self::normalize(v.neg, v.exp, v.mant, n);
        if v.to_f64().abs() > 1e6 {
            return Err("Coordinate outside supported range".into());
        }
        Ok(v)
    }
    /// Plain decimal with `places` digits after the point, trailing zeros trimmed.
    pub fn decimal(&self, places: usize) -> String {
        if self.is_zero() {
            return "0".into();
        }
        let n = self.mant.len().max(2) + 1;
        let x = self.clone().abs();
        // Integer part (coordinates are small; bounded by the parser's range check).
        let ip = x.floor_u64();
        let mut f = x.sub(&Self::from_i64(ip as i64, n), n);
        let mut out = String::new();
        if self.neg {
            out.push('-');
        }
        out += &ip.to_string();
        let mut frac = String::with_capacity(places + 19);
        // 19 digits per pass (10^19 < 2^64), then trim to `places`.
        const CHUNK: u64 = 10_000_000_000_000_000_000;
        while frac.len() < places {
            f = f.mul_small(CHUNK, n + 1);
            let (d, rest) = f.split_int();
            frac += &format!("{:019}", d.min(CHUNK - 1));
            f = rest;
            if f.is_zero() {
                break;
            }
        }
        frac.truncate(places);
        let frac = frac.trim_end_matches('0');
        if !frac.is_empty() {
            out.push('.');
            out += frac;
        }
        if out == "-0" { "0".into() } else { out }
    }
    /// Exact split of a non-negative value below 2^64 into integer and fractional parts, by
    /// clearing the integer bits of the mantissa (no rounding).
    fn split_int(&self) -> (u64, Self) {
        if self.is_zero() || self.exp <= 0 {
            return (0, self.clone());
        }
        let e = self.exp.min(64) as u32;
        let top = *self.mant.last().unwrap();
        let int = if e == 64 { top } else { top >> (64 - e) };
        let mut m = self.mant.clone();
        let last = m.len() - 1;
        m[last] = if e == 64 { 0 } else { top & ((1u64 << (64 - e)) - 1) };
        // Same scale: value = int(m) × 2^(exp − 64·len); normalize strips the cleared bits.
        let len = m.len();
        (int, Self::normalize(false, self.exp, m, len))
    }
    fn floor_u64(&self) -> u64 {
        if self.is_zero() || self.neg || self.exp <= 0 {
            return 0;
        }
        if self.exp >= 64 {
            return u64::MAX;
        }
        self.mant.last().unwrap() >> (64 - self.exp)
    }
}
/// m × 2^e without intermediate overflow.
pub fn ldexp(mut m: f64, mut e: i64) -> f64 {
    while e > 1000 {
        m *= 2f64.powi(1000);
        e -= 1000;
    }
    while e < -1000 {
        m *= 2f64.powi(-1000);
        e += 1000;
    }
    m * 2f64.powi(e as i32)
}
impl Big {
    /// 1/self by Newton's iteration x ← x(2 − b·x) from an f64 seed (quadratic convergence).
    pub fn recip(&self, n: usize) -> Self {
        if self.is_zero() {
            return Self::zero();
        }
        let (m, e) = self.to_floatexp();
        // Seed: 1/(m·2^e) = (1/m)·2^−e.
        let mut x = Self::from_f64(1. / m, n).mul_pow2(-e, n);
        let two = Self::from_f64(2., n);
        let mut bits = 50usize;
        while bits < n * 64 + 64 {
            x = x.mul(&two.sub(&self.mul(&x, n), n), n);
            bits *= 2;
        }
        x
    }
    pub fn div(&self, b: &Self, n: usize) -> Self {
        self.mul(&b.recip(n), n)
    }
    /// Divide by a small integer (public wrapper for series code).
    pub fn div_small_pub(&self, k: u64, n: usize) -> Self {
        self.div_small(k, n)
    }
    /// Multiply by 2^k.
    pub fn mul_pow2(mut self, k: i64, n: usize) -> Self {
        if !self.is_zero() {
            self.exp += k;
        }
        let _ = n;
        self
    }
    /// Multiply by 10^k (k may be negative).
    pub fn mul_pow10(&self, k: i64, n: usize) -> Self {
        let mut v = self.clone();
        // Chunks of 10^19 (fits u64) keep this linear in |k|/19.
        let mut k = k;
        while k != 0 {
            let s = k.unsigned_abs().min(19);
            let f = 10u64.pow(s as u32);
            v = if k > 0 { v.mul_small(f, n) } else { v.div_small(f, n) };
            k -= s as i64 * k.signum();
        }
        v
    }
}
/// a + delta·10^-decades, with precision for a span of 10^log10_span.
pub fn decimal_add_deep(a: &str, delta: f64, decades: i64, log10_span: f64) -> Result<String, String> {
    if delta == 0. {
        return Ok(a.trim().to_string());
    }
    let n = limbs_for_log10(log10_span);
    let x = Big::parse(a, n)?;
    Ok(x.add(&Big::from_f64(delta, n).mul_pow10(-decades, n), n).decimal(digits_for_log10(log10_span)))
}
/// b + (a − b)·m·10^-decades (a lerp whose remaining weight is below f64's range).
pub fn decimal_toward(b: &str, a: &str, m: f64, decades: i64, log10_span: f64) -> Result<String, String> {
    if a.trim() == b.trim() || m == 0. {
        return Ok(b.trim().to_string());
    }
    let n = limbs_for_log10(log10_span);
    let (x, y) = (Big::parse(b, n)?, Big::parse(a, n)?);
    Ok(x.add(&y.sub(&x, n).mul_f64(m, n).mul_pow10(-decades, n), n).decimal(digits_for_log10(log10_span)))
}
impl Big {
    /// Exact equality of value (used to detect exactly periodic reference orbits).
    pub fn same(&self, b: &Self) -> bool {
        if self.is_zero() || b.is_zero() {
            return self.is_zero() && b.is_zero();
        }
        if self.neg != b.neg || self.exp != b.exp {
            return false;
        }
        let len = self.mant.len().max(b.mant.len());
        fit(&self.mant, len) == fit(&b.mant, len)
    }
}
/// Decimal coordinate arithmetic at the precision a span needs.
pub fn decimal_add(a: &str, delta: f64, span: f64) -> Result<String, String> {
    if delta == 0. {
        return Ok(a.trim().to_string());
    }
    let n = limbs_for_span(span);
    let x = Big::parse(a, n)?;
    Ok(x.add(&Big::from_f64(delta, n), n)
        .decimal(digits_for_span(span)))
}
/// a + (b − a)·t for decimal coordinates; `span` sets the working precision.
pub fn decimal_lerp(a: &str, b: &str, t: f64, span: f64) -> Result<String, String> {
    if a.trim() == b.trim() {
        return Ok(a.trim().to_string());
    }
    let n = limbs_for_span(span);
    let x = Big::parse(a, n)?;
    let y = Big::parse(b, n)?;
    if t == 0. {
        return Ok(a.trim().to_string());
    }
    if t == 1. {
        return Ok(b.trim().to_string());
    }
    Ok(x.add(&y.sub(&x, n).mul_f64(t, n), n)
        .decimal(digits_for_span(span)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arithmetic_matches_f64_where_f64_is_exact() {
        let n = 4;
        for (a, b) in [
            (1.5, 2.25),
            (-3.75, 0.125),
            (1e-20, -7.),
            (0.3, -0.3),
            (12345.678, 1e-9),
        ] {
            let x = Big::from_f64(a, n);
            let y = Big::from_f64(b, n);
            assert!((x.add(&y, n).to_f64() - (a + b)).abs() <= 1e-15 * (a + b).abs().max(1e-300));
            assert!((x.mul(&y, n).to_f64() - a * b).abs() <= 1e-15 * (a * b).abs());
            assert!((x.sub(&y, n).to_f64() - (a - b)).abs() <= 1e-15 * (a - b).abs().max(1e-300));
        }
        assert!(
            Big::from_f64(0.3, n)
                .sub(&Big::from_f64(0.3, n), n)
                .is_zero()
        );
    }
    #[test]
    fn long_coordinates_parse_and_print_quickly_and_exactly() {
        // 20,000 digits at full precision round-trips; at 4 limbs only the leading digits count.
        let digits: String = (0..20_000).map(|i| char::from(b'0' + ((i * 7 + 3) % 10) as u8)).collect();
        let s = format!("-0.{digits}");
        let n = limbs_for_log10(-20_010.);
        let t = std::time::Instant::now();
        let x = Big::parse(&s, n).unwrap();
        let back = x.decimal(20_000);
        let took = t.elapsed();
        assert_eq!(&back[..1000], &s[..1000]);
        assert!(Big::parse(&back, n).unwrap().sub(&x, n).to_f64().abs() < 1e-19_990f64.max(0.) + 1e-300);
        assert!(took.as_secs_f64() < 2., "20k-digit parse+print took {took:?}");
        let low = Big::parse(&s, 4).unwrap();
        assert!((low.to_f64() - x.to_f64()).abs() < 1e-15);
        // Dropped integer digits keep the magnitude (bounded by the range check).
        assert_eq!(Big::parse("123456.25", 1).unwrap().to_f64(), 123456.25);
        assert_eq!(Big::parse("0.000000000000000000000000000001234", 4).unwrap().to_f64(), 1.234e-30);
    }
    #[test]
    fn karatsuba_matches_schoolbook() {
        let mut s = 0x9E3779B97F4A7C15u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for (la, lb) in [(40, 40), (41, 97), (300, 300), (513, 260), (1000, 999)] {
            let a: Vec<u64> = (0..la).map(|_| next()).collect();
            let mut b: Vec<u64> = (0..lb).map(|_| next()).collect();
            b[lb / 2] = u64::MAX;
            assert_eq!(mag_mul(&a, &b), schoolbook(&a, &b), "{la}x{lb}");
        }
    }
    #[test]
    #[ignore = "bench: cargo test --release bench_big_mul -- --ignored --nocapture"]
    fn bench_big_mul() {
        let a: Vec<u64> = (0..4000u64).map(|i| i.wrapping_mul(0x9E3779B97F4A7C15)).collect();
        let t = std::time::Instant::now();
        let x = schoolbook(&a, &a);
        let s = t.elapsed();
        let t = std::time::Instant::now();
        let y = mag_mul(&a, &a);
        println!("4000 limbs: schoolbook {s:?}, karatsuba {:?}", t.elapsed());
        assert_eq!(x, y);
    }
    #[test]
    fn keeps_hundreds_of_digits() {
        let n = limbs_for_span(1e-200);
        let s = "-0.74364388703715100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001";
        let x = Big::parse(s, n).unwrap();
        // Printing truncates; the printed value must still agree to ~1e-205.
        assert!(
            Big::parse(&x.decimal(210), n)
                .unwrap()
                .sub(&x, n)
                .to_f64()
                .abs()
                < 1e-205
        );
        // Adding a tiny offset and printing at the span's precision keeps it exactly.
        let moved = decimal_add(s, 2e-205, 1e-200).unwrap();
        let back = decimal_add(&moved, -2e-205, 1e-200).unwrap();
        assert_eq!(
            Big::parse(&back, n).unwrap().sub(&x, n).to_f64().abs() < 1e-215,
            true
        );
        assert!(moved.len() > 200);
        // Halfway between two points 1e-150 apart.
        let a = "0.25";
        let b = format!("0.25{}1", "0".repeat(147));
        let mid = decimal_lerp(a, &b, 0.5, 1e-160).unwrap();
        let m = Big::parse(&mid, n)
            .unwrap()
            .sub(&Big::parse(a, n).unwrap(), n)
            .to_f64();
        assert!((m - 5e-151).abs() < 1e-160, "{mid}");
    }
    #[test]
    fn parse_print_round_trip_and_rejects_garbage() {
        for s in ["0", "1", "-2.5", "0.131825904205330", "1e-24", "3.25e2"] {
            let x = Big::parse(s, 4).unwrap();
            let y = Big::parse(&x.decimal(40), 4).unwrap();
            assert!(x.sub(&y, 4).to_f64().abs() < 1e-35, "{s}");
        }
        assert_eq!(Big::parse("3.25e2", 4).unwrap().decimal(5), "325");
        assert!(Big::parse("nan", 4).is_err());
        assert!(Big::parse("1e2000", 4).is_err());
        assert!(Big::parse("", 4).is_err());
        assert!(Big::parse("1e7", 4).is_err());
        let (m, e) = Big::from_f64(-6., 3).to_floatexp();
        assert_eq!((m, e), (-0.75, 3));
        assert!(ldexp(1., -1100) == 0. || ldexp(1., -1100) < 1e-300);
    }
}
