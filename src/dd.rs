//! Two-component arithmetic using error-free sum and FMA product residuals.
use std::ops::{Add, Div, Mul, Neg, Sub};
#[derive(Clone, Copy, Debug, Default)]
pub struct Dd(pub f64, pub f64);
impl From<f64> for Dd {
    fn from(x: f64) -> Self {
        Self(x, 0.)
    }
}
fn sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let v = s - a;
    Dd(s, (a - (s - v)) + (b - v))
}
impl Add for Dd {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        let s = sum(self.0, b.0);
        let t = sum(self.1, b.1);
        let u = sum(s.0, s.1 + t.0);
        sum(u.0, u.1 + t.1)
    }
}
impl Neg for Dd {
    type Output = Self;
    fn neg(self) -> Self {
        Self(-self.0, -self.1)
    }
}
impl Sub for Dd {
    type Output = Self;
    fn sub(self, b: Self) -> Self {
        self + (-b)
    }
}
impl Mul for Dd {
    type Output = Self;
    fn mul(self, b: Self) -> Self {
        let p = self.0 * b.0;
        let e = self.0.mul_add(b.0, -p) + self.0 * b.1 + self.1 * b.0;
        let s = sum(p, e);
        sum(s.0, s.1 + self.1 * b.1)
    }
}
impl Div for Dd {
    type Output = Self;
    fn div(self, b: Self) -> Self {
        let q = Self::from(self.0 / b.0);
        let r = self - b * q;
        let q = q + Self::from(r.0 / b.0);
        let r = self - b * q;
        q + Self::from(r.0 / b.0)
    }
}
impl Dd {
    pub fn value(self) -> f64 {
        self.0 + self.1
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        let s = text.trim();
        if s.is_empty() || s.len() > 400_100 {
            return Err("Coordinate must contain 1–400,100 characters".into());
        }
        let parts: Vec<_> = s.split(['e', 'E']).collect();
        if parts.len() > 2 {
            return Err("Invalid decimal exponent".into());
        }
        let exponent = if parts.len() == 2 {
            parts[1]
                .parse::<i32>()
                .map_err(|_| "Invalid decimal exponent")?
        } else {
            0
        };
        if exponent.abs() > 100 {
            return Err("Coordinate exponent outside supported range".into());
        }
        let negative = parts[0].starts_with('-');
        let digits = parts[0].trim_start_matches(['+', '-']);
        let mut v = Self::from(0.);
        let mut fractional = 0;
        let mut dot = false;
        let mut count = 0;
        let mut significant = 0;
        let mut dropped = 0;
        for c in digits.chars() {
            if c == '.' && !dot {
                dot = true;
                continue;
            }
            let d = c.to_digit(10).ok_or("Invalid decimal coordinate")?;
            count += 1;
            // Double-double holds ~32 digits; longer (deep-zoom) strings keep their leading
            // digits here, while arbitrary-precision code reads the full string.
            if significant >= 34 {
                if !dot {
                    dropped += 1;
                }
                continue;
            }
            if d != 0 || significant > 0 {
                significant += 1;
            }
            v = v * Self::from(10.) + Self::from(d as f64);
            if dot {
                fractional += 1;
            }
        }
        if count == 0 {
            return Err("Missing coordinate digits".into());
        }
        let power = exponent - fractional + dropped;
        // Tiny values (deep-zoom coordinates near 0, e.g. "0.000…0001…") just round toward zero
        // here; arbitrary-precision code reads the full string.
        if power > 100 || power < -400_100 {
            return Err("Coordinate has too many decimal places".into());
        }
        let power = power.max(-400);
        for _ in 0..power.abs() {
            v = if power >= 0 {
                v * Self::from(10.)
            } else {
                v / Self::from(10.)
            };
        }
        if negative {
            v = -v;
        }
        if !v.0.is_finite() || v.0.abs() > 1e6 {
            return Err("Coordinate outside supported range".into());
        }
        Ok(v)
    }
    pub fn decimal(self) -> String {
        if self.0 == 0. && self.1 == 0. {
            return "0".into();
        }
        let neg = self.0 < 0.;
        let mut v = if neg { -self } else { self };
        let mut exponent = v.0.abs().log10().floor() as i32;
        let mut scale = Self::from(1.);
        for _ in 0..exponent.abs() {
            scale = if exponent >= 0 {
                scale * Self::from(10.)
            } else {
                scale / Self::from(10.)
            };
        }
        v = v / scale;
        if v.0 >= 10. {
            v = v / Self::from(10.);
            exponent += 1;
        }
        let mut out = if neg {
            String::from("-")
        } else {
            String::new()
        };
        for i in 0..31 {
            if i == 1 {
                out.push('.');
            }
            let mut digit = v.0.floor();
            if (v - Self::from(digit)).value() < 0. {
                digit -= 1.;
            }
            let d = digit.clamp(0., 9.) as u8;
            out.push((b'0' + d) as char);
            v = (v - Self::from(d as f64)) * Self::from(10.);
        }
        format!("{out}e{exponent}")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retains_sub_binary64_offsets() {
        let a = Dd::parse("1.0000000000000000000000001").unwrap();
        assert!(((a - Dd::from(1.)).value() - 1e-25).abs() < 1e-30);
        assert_eq!(a.0, 1.);
        let b = Dd::parse(&a.decimal()).unwrap();
        assert!((a - b).value().abs() < 1e-29);
    }
    #[test]
    fn decimal_roundtrip_and_division() {
        for s in ["-0.743643887037151123456789", "0.131825904205330", "1e-24"] {
            let a = Dd::parse(s).unwrap();
            let b = Dd::parse(&a.decimal()).unwrap();
            assert!((a - b).value().abs() < 1e-29);
        }
        let third = Dd::from(1.) / Dd::from(3.);
        assert!((third * Dd::from(3.) - Dd::from(1.)).value().abs() < 1e-30);
        assert!(Dd::parse("nan").is_err());
    }
}
