//! Second-order bivariate Taylor shortcuts for the quadratic Mandelbrot recurrence.
//! Composition retains total degree <= 2. A positive-coefficient majorant bounds
//! the omitted composition terms on |w| <= r, |dc| <= c_max. This truncation bound
//! does not certify floating-point roundoff; direct-orbit comparisons remain essential.
use super::{Cx, cabs, cadd, cmul, cscale};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Step {
    pub a: Cx,
    pub b: Cx,
    pub c: Cx,
    pub d: Cx,
    pub e: Cx,
    pub r: f64,
    // |exact - polynomial| <= remainder * (|w| + |dc|)^3 on this domain.
    remainder: f64,
}
impl Step {
    #[inline]
    pub fn apply(&self, w: Cx, dc: Cx) -> Cx {
        cadd(
            cadd(cmul(self.a, w), cmul(self.b, dc)),
            cadd(
                cmul(self.c, cmul(w, w)),
                cadd(cmul(self.d, cmul(w, dc)), cmul(self.e, cmul(dc, dc))),
            ),
        )
    }
    /// Chain rule for the polynomial, including its nonlinear terms.
    #[inline]
    pub fn jacobians(&self, w: Cx, dc: Cx) -> (Cx, Cx) {
        (
            cadd(self.a, cadd(cscale(cmul(self.c, w), 2.), cmul(self.d, dc))),
            cadd(self.b, cadd(cmul(self.d, w), cscale(cmul(self.e, dc), 2.))),
        )
    }
    fn bound(&self, r: f64, s: f64) -> f64 {
        cabs(self.a) * r
            + cabs(self.b) * s
            + cabs(self.c) * r * r
            + cabs(self.d) * r * s
            + cabs(self.e) * s * s
    }
    fn merge(x: Self, y: Self, s: f64, tolerance: f64) -> Self {
        let mut p = Self {
            a: cmul(y.a, x.a),
            b: cadd(cmul(y.a, x.b), y.b),
            c: cadd(cmul(y.a, x.c), cmul(y.c, cmul(x.a, x.a))),
            d: cadd(
                cmul(y.a, x.d),
                cadd(cscale(cmul(y.c, cmul(x.a, x.b)), 2.), cmul(y.d, x.a)),
            ),
            e: cadd(
                cmul(y.a, x.e),
                cadd(cmul(y.c, cmul(x.b, x.b)), cadd(cmul(y.d, x.b), y.e)),
            ),
            ..Default::default()
        };
        if x.r <= 0.
            || y.r <= 0.
            || ![p.a, p.b, p.c, p.d, p.e]
                .iter()
                .flatten()
                .all(|v| v.is_finite())
        {
            return p;
        }
        let linear = cabs(x.a).max(cabs(x.b));
        // Bound (|F_x(w,dc)|+|dc|)/(|w|+|dc|) over the WHOLE input
        // domain. Evaluating that ratio only at r misses parameter-dominated
        // inputs near w=0 when |B_x| is larger than |A_x|.
        let input_gain = cabs(x.a).max(cabs(x.b) + 1.);
        let nonlinear = cabs(x.c).max(cabs(x.d) * 0.5).max(cabs(x.e));
        let (ya, yc, yd) = (cabs(y.a), cabs(y.c), cabs(y.d));
        // Halving keeps construction bounded and always selects the conservative side.
        let mut r = x.r;
        for _ in 0..96 {
            let t = r + s;
            let mx = x.bound(r, s);
            let ex = ((x.remainder * t) * t) * t;
            let k = (ya + 2. * yc * mx + yd * s + yc * ex) * x.remainder
                + y.remainder * (input_gain + nonlinear * t + x.remainder * t * t).powi(3)
                + 2. * yc * linear * nonlinear
                + yd * nonlinear
                + yc * nonlinear * nonlinear * t;
            let error = ((k * t) * t) * t;
            let scale = p.bound(r, s);
            if mx + ex <= y.r
                && k.is_finite()
                && error.is_finite()
                && scale.is_finite()
                && error <= tolerance * scale
                && scale > 0.
            {
                p.r = r;
                p.remainder = k;
                return p;
            }
            // At r=0 an invalid dc-domain cannot be repaired by reducing r further.
            if r < s * 1e-8 {
                break;
            }
            r *= 0.5;
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remainder_majorant_covers_parameter_dominated_inputs() {
        // F_x=.01w+100dc; F_y=u+(u+dc)^3. The cubic remainder of the
        // composition at w=0 is exactly (101dc)^3, even when dc << radius.
        let x = Step {
            a: [0.01, 0.],
            b: [100., 0.],
            r: 0.125,
            ..Default::default()
        };
        let y = Step {
            a: [1., 0.],
            r: 0.125,
            remainder: 1.,
            ..Default::default()
        };
        let dc = 1e-20;
        let p = Step::merge(x, y, dc, 1e-18);
        assert!(p.r > 0.);
        let exact_remainder = (101f64 * dc).powi(3);
        let bound = ((p.remainder * dc) * dc) * dc;
        assert!(
            bound >= exact_remainder * (1. - 1e-14),
            "{bound} < {exact_remainder}"
        );
    }
}

pub(crate) struct Quadratic {
    levels: Vec<Vec<Step>>,
}
impl Quadratic {
    pub fn build(zref: &[Cx], c_max: f64, tolerance: f64, cancel: &AtomicBool) -> Option<Self> {
        if zref.len() < 4 || !c_max.is_finite() {
            return None;
        }
        let base = zref[1..zref.len() - 1]
            .iter()
            .map(|&z| {
                // Keep the represented orbit away from the escape circle and from
                // catastrophic cancellation at a critical return throughout each step.
                let r = (cabs(z) * 0.125)
                    .min((2. - cabs(z)).max(0.) * 0.25)
                    .min(0.125);
                Step {
                    a: cscale(z, 2.),
                    b: [1., 0.],
                    c: [1., 0.],
                    r,
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>();
        let mut levels = vec![base];
        while levels.last()?.len() > 1 {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let next = levels
                .last()?
                .chunks_exact(2)
                .map(|p| Step::merge(p[0], p[1], c_max, tolerance))
                .collect();
            levels.push(next);
            if levels.len() == 2 {
                levels[0].clear();
            }
        }
        Some(Self { levels })
    }
    #[inline]
    pub fn lookup(&self, m: usize, dz2: f64, budget: usize) -> Option<(&Step, usize)> {
        if m == 0 {
            return None;
        }
        let k = m - 1;
        let top = (k.trailing_zeros() as usize).min(self.levels.len() - 1);
        let mut best = None;
        for l in 1..=top {
            let len = 1usize << l;
            match self.levels[l].get(k >> l) {
                Some(s) if len <= budget && dz2 < s.r * s.r => best = Some((s, len)),
                _ => break,
            }
        }
        best
    }
    /// Header: 32 level offsets; then 12 f32 per row (five complex coefficients,
    /// radius squared, padding). Conservative radius accounts for f32 conversion.
    pub fn gpu_data(&self) -> (Vec<f32>, usize) {
        let mut data = vec![0.; 32];
        for (l, level) in self.levels.iter().enumerate().skip(1).take(31) {
            data[l] = ((data.len() - 32) / 12) as f32;
            for s in level {
                for v in [s.a, s.b, s.c, s.d, s.e] {
                    data.extend(v.map(|x| x as f32));
                }
                let r = s.r as f32 * 0.999;
                let finite = data[data.len() - 10..].iter().all(|v| v.is_finite());
                data.extend([if finite { r * r } else { 0. }, 0.]);
            }
        }
        (data, self.levels.len().min(32))
    }
}
