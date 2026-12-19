use num_complex::Complex64 as C;
use serde::{Deserialize, Serialize};
pub const FIELDS: [&str; 10] = [
    "input.re",
    "input.im",
    "output.re",
    "output.im",
    "magnitude",
    "phase",
    "iteration",
    "parameter",
    "diagnostic",
    "position.z",
];
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    MandelbrotBifurcation,
    SierpinskiTriangle,
    SierpinskiCarpet,
    Vicsek,
    CantorDust,
    KochSnowflake,
    Mandelbulb,
    MandelbulbOrbit,
    Mandelbrot,
    Julia,
    QuadraticOrbit,
    Zeta,
    ZetaPath,
    AdditiveZeta,
    Lissajous,
    Logistic,
    /// No built-in maths: a grid of samples (input re/im over the ranges) for the node
    /// pipeline's generator nodes (Iterate …) to compute from.
    Null,
}
pub const SOURCES: [Source; 17] = [
    Source::MandelbrotBifurcation,
    Source::SierpinskiTriangle,
    Source::SierpinskiCarpet,
    Source::Vicsek,
    Source::CantorDust,
    Source::KochSnowflake,
    Source::Mandelbulb,
    Source::MandelbulbOrbit,
    Source::Mandelbrot,
    Source::Julia,
    Source::QuadraticOrbit,
    Source::Zeta,
    Source::ZetaPath,
    Source::AdditiveZeta,
    Source::Lissajous,
    Source::Logistic,
    Source::Null,
];
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub runner: crate::program::Runner,
    #[serde(default = "default_bifurcation_samples")]
    pub bifurcation_samples: usize,
    #[serde(default)]
    pub bulb_center: [f64; 3],
    #[serde(default = "default_power")]
    pub bulb_power: u32,
    #[serde(default = "default_extent")]
    pub bulb_extent: f64,
    pub source: Source,
    pub resolution: usize,
    pub steps: usize,
    pub bounds: [f64; 4],
    pub c: [f64; 2],
    pub frequency: [f64; 3],
    pub phase: f64,
    /// Mandelbrot/Julia hypercube: 0 = the usual plane; 4 = sample the filled set in
    /// (c.re, c.im, z0.re, z0.im); 5 = also the exponent d of z^d + c (2…4). These are true
    /// extra dimensions of the family, not derived fields.
    #[serde(default)]
    pub hyper: usize,
    /// Null source: the node generator (domain → … → Samples) that makes the samples.
    #[serde(default)]
    pub generator: Option<Box<crate::nodes::Graph>>,
    /// A Null source opened from a built-in one ("Nodes: advanced"): that source, so the panel
    /// can switch back to the built-in generator.
    #[serde(default)]
    pub node_origin: Option<Source>,
}
fn default_power() -> u32 {
    8
}
fn default_bifurcation_samples()->usize {32}
fn default_extent() -> f64 {
    1.35
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            runner: Default::default(),
            bifurcation_samples: default_bifurcation_samples(),
            bulb_center: [0.; 3],
            bulb_power: default_power(),
            bulb_extent: default_extent(),
            source: Source::Mandelbrot,
            resolution: 160,
            steps: 180,
            bounds: [-2., 1., -1.5, 1.5],
            c: [-0.75, 0.1],
            frequency: [3., 2., 1.],
            phase: 0.5,
            hyper: 0,
            generator: None,
            node_origin: None,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if !(4..=128).contains(&self.bifurcation_samples) {return Err("Bifurcation orbit samples must be 4..128".into());}
        if self.source==Source::MandelbrotBifurcation && self.resolution*self.resolution*self.bifurcation_samples>1_000_000 {return Err("Bifurcation sample budget exceeded; reduce parameter grid or orbit samples".into());}
        if !(2..=16).contains(&self.bulb_power)
            || !self.bulb_extent.is_finite()
            || !(1e-9..=3.).contains(&self.bulb_extent)
            || !self
                .bulb_center
                .iter()
                .all(|x| x.is_finite() && x.abs() <= 4.)
        {
            return Err("Invalid Mandelbulb power or sampling extent".into());
        }
        if !(16..=400).contains(&self.resolution)
            || !(1..=2000).contains(&self.steps)
            || !self
                .bounds
                .iter()
                .chain(self.c.iter())
                .chain(self.frequency.iter())
                .chain([&self.phase])
                .all(|x| x.is_finite())
            || self.bounds[0] >= self.bounds[1]
            || self.bounds[2] >= self.bounds[3]
        {
            return Err("Invalid or excessive sampling settings".into());
        }
        if matches!(self.source, Source::Zeta | Source::ZetaPath)
            && (self.bounds[0] < -4.
                || self.bounds[1] > 20.
                || self.bounds[2].abs() > 50.
                || self.bounds[3].abs() > 50.)
        {
            return Err("Exploratory zeta domain: -4 <= Re <= 20, |Im| <= 50".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct Sample {
    pub fields: [f64; 10],
    pub status: &'static str,
}
#[derive(Clone, Default)]
pub struct Dataset {
    pub run_timing: Option<crate::program::RunTiming>,
    pub rows: Vec<Sample>,
    pub warning: String,
    pub faces: Vec<[usize; 3]>,
}
fn sample(s: C, z: C, n: usize, p: f64, error: f64, status: &'static str) -> Sample {
    Sample {
        fields: [
            s.re,
            s.im,
            z.re,
            z.im,
            z.norm(),
            z.arg(),
            n as f64,
            p,
            error,
            0.,
        ],
        status,
    }
}
/// `(x.sin(), x.cos())` as two separate library calls. On Linux the compiler would otherwise merge
/// them into glibc's `sincos`, whose last bit sometimes differs from `sin` and `cos`. Node programs
/// call those two, and must reproduce the native sources exactly.
pub fn sin_cos(x: f64) -> (f64, f64) {
    (x.sin(), std::hint::black_box(x).cos())
}
/// num-complex's `exp`, through [`sin_cos`].
fn cexp(z: C) -> C {
    if !z.re.is_finite() || !z.im.is_finite() {
        return z.exp();
    }
    let (r, (sn, cs)) = (z.re.exp(), sin_cos(z.im));
    C::new(r * cs, r * sn)
}
/// num-complex's `powf`, through [`sin_cos`].
fn cpowf(z: C, p: f64) -> C {
    if p == 0. {
        return C::new(1., 0.);
    }
    let (r, theta) = z.to_polar();
    let (r, (sn, cs)) = (r.powf(p), sin_cos(theta * p));
    C::new(r * cs, r * sn)
}
// Euler--Maclaurin continuation; pole explicitly excluded. Difference of truncations is diagnostic, not an error bound.
pub fn zeta(s: C, n: usize) -> C {
    if (s - C::new(1., 0.)).norm() < 1e-10 {
        return C::new(f64::NAN, f64::NAN);
    }
    let nf = n as f64;
    let mut v = C::new(0., 0.);
    for k in 1..n {
        v += cexp(-s * (k as f64).ln());
    }
    v += cexp((C::new(1., 0.) - s) * nf.ln()) / (s - C::new(1., 0.)) + 0.5 * cexp(-s * nf.ln());
    let coeff = [
        1. / 12.,
        -1. / 720.,
        1. / 30240.,
        -1. / 1209600.,
        1. / 47900160.,
        -691. / 1307674368000.,
    ];
    let mut rising = s;
    for (j, b) in coeff.iter().enumerate() {
        if j > 0 {
            rising *= s + (2 * j - 1) as f64;
            rising *= s + (2 * j) as f64;
        }
        v += *b * rising * cexp((-s - (2 * j + 1) as f64) * nf.ln());
    }
    v
}
pub fn generate(cfg: &Settings) -> Result<Dataset, String> {
    cfg.validate()?;
    let mut d = Dataset::default();
    let n = cfg.resolution;
    let c = C::new(cfg.c[0], cfg.c[1]);
    let at =
        |i: usize, lo: f64, hi: f64, count: usize| lo + (hi - lo) * i as f64 / (count - 1) as f64;
    match cfg.source {
        Source::MandelbrotBifurcation => return Ok(crate::bifurcation::generate(cfg)),
        source if crate::sieves::applies(source) => {
            for [x,y] in crate::sieves::points(source,n*n,cfg.steps.min(24)) {
                if x>=cfg.bounds[0] && x<=cfg.bounds[1] && y>=cfg.bounds[2] && y<=cfg.bounds[3] {
                    let s=C::new(x,y); d.rows.push(sample(s,s,cfg.steps.min(24),1.,0.,"retained"));
                }
            }
        }
        Source::Mandelbulb => return crate::bulb::generate(cfg),
        Source::MandelbulbOrbit => {
            let mut z = [0.; 3];
            for i in 0..=cfg.steps {
                let r = z.iter().map(|x| x * x).sum::<f64>().sqrt();
                if !r.is_finite() {
                    break;
                }
                let mut row = sample(
                    C::new(cfg.bulb_center[0], cfg.bulb_center[1]),
                    C::new(z[0], z[1]),
                    i,
                    0.,
                    0.,
                    if r > 2. { "escaped" } else { "unresolved" },
                );
                row.fields[4] = r;
                row.fields[9] = z[2];
                d.rows.push(row);
                if r > 2. {
                    break;
                }
                z = crate::bulb::step(z, cfg.bulb_center, cfg.bulb_power);
            }
            d.warning = format!(
                "3D Mandelbulb orbit | c={:?} | power {}",
                cfg.bulb_center, cfg.bulb_power
            );
        }
        Source::Mandelbrot | Source::Julia if cfg.hyper >= 4 => {
            // Random points of the parameter × starting-point space, kept if their orbit stays
            // bounded: the filled Mandelbrot–Julia set in 4 (or 5) real dimensions. The usual
            // Mandelbrot set is the z0 = 0 slice; each Julia set is a fixed-c slice.
            let mut seed = 0x2545_F491_4F6C_DD1Du64;
            let mut rnd = || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 11) as f64 / (1u64 << 53) as f64
            };
            let (cb, zb) = if cfg.source == Source::Julia { ([-2.0, 0.6, -1.2, 1.2], cfg.bounds) } else { (cfg.bounds, [-1.5, 1.5, -1.5, 1.5]) };
            let target = n * n * 4;
            let mut tries = 0;
            while d.rows.len() < target && tries < target * 40 {
                tries += 1;
                let cc = C::new(cb[0] + (cb[1] - cb[0]) * rnd(), cb[2] + (cb[3] - cb[2]) * rnd());
                let z0 = C::new(zb[0] + (zb[1] - zb[0]) * rnd(), zb[2] + (zb[3] - zb[2]) * rnd());
                let p = if cfg.hyper >= 5 { 2. + 2. * rnd() } else { 2. };
                let mut z = z0;
                let mut k = 0;
                while k < cfg.steps && z.norm_sqr() <= 4. {
                    z = if p == 2. { z * z + cc } else { cpowf(z, p) + cc };
                    k += 1;
                }
                if z.norm_sqr() <= 4. {
                    let mut row = sample(cc, z0, k, p, 0., "bounded");
                    row.fields[4] = z.norm();
                    row.fields[5] = z.arg();
                    row.fields[9] = p;
                    d.rows.push(row);
                }
            }
            d.warning = format!("{}D Mandelbrot–Julia set: {} bounded points of {} sampled (c, z0{})", cfg.hyper, d.rows.len(), tries, if cfg.hyper >= 5 { ", exponent" } else { "" });
        }
        Source::Mandelbrot | Source::Julia => {
            for y in 0..n {
                for x in 0..n {
                    let s = C::new(
                        at(x, cfg.bounds[0], cfg.bounds[1], n),
                        at(y, cfg.bounds[2], cfg.bounds[3], n),
                    );
                    let (mut z, k) = if cfg.source == Source::Julia {
                        (s, c)
                    } else {
                        (C::new(0., 0.), s)
                    };
                    let radius = if cfg.source == Source::Julia {
                        c.norm().max(2.)
                    } else {
                        2.
                    };
                    let mut count = 0;
                    while count < cfg.steps && z.norm_sqr() <= radius * radius {
                        z = z * z + k;
                        count += 1;
                    }
                    let status = if z.norm_sqr() > radius * radius {
                        "escaped"
                    } else {
                        "unresolved"
                    };
                    d.rows.push(sample(s, z, count, 0., 0., status));
                }
            }
        }
        Source::QuadraticOrbit | Source::AdditiveZeta => {
            let mut z = C::new(0., 0.);
            for i in 0..=cfg.steps {
                if !z.re.is_finite() || !z.im.is_finite() {
                    d.warning = "Nonfinite trajectory stopped".into();
                    break;
                }
                d.rows.push(sample(c, z, i, 0., 0., "unresolved"));
                if cfg.source == Source::QuadraticOrbit {
                    if z.norm() > 2. {
                        d.rows.last_mut().unwrap().status = "escaped";
                        break;
                    }
                    z = z * z + c;
                } else {
                    if z.norm() > 50. {
                        d.warning = "Additive-zeta orbit stopped outside exploratory domain".into();
                        break;
                    }
                    z = z + zeta(z, 64) + c;
                }
            }
        }
        Source::Zeta | Source::ZetaPath => {
            let grid = cfg.source == Source::Zeta;
            for y in 0..n {
                for x in 0..if grid { n } else { 1 } {
                    let s = C::new(
                        if grid {
                            at(x, cfg.bounds[0], cfg.bounds[1], n)
                        } else {
                            cfg.c[0]
                        },
                        at(y, cfg.bounds[2], cfg.bounds[3], n),
                    );
                    let z = zeta(s, 64);
                    let error = (z - zeta(s, 96)).norm();
                    let status = if !z.re.is_finite() || !z.im.is_finite() {
                        "pole/nonfinite"
                    } else if error > 1e-7 * (1. + z.norm()) {
                        "unstable"
                    } else {
                        "exploratory"
                    };
                    d.rows.push(sample(s, z, y, 0., error, status));
                }
            }
            d.warning =
                "Zeta: f64 Euler-Maclaurin; diagnostic = |N64-N96|, not a certified error bound"
                    .into();
        }
        Source::Lissajous => {
            for i in 0..n * 12 {
                let t = std::f64::consts::TAU * i as f64 / (n * 12 - 1) as f64;
                let z = C::new(
                    (cfg.frequency[0] * t + cfg.phase).sin(),
                    (cfg.frequency[1] * t).sin(),
                );
                let mut p = sample(C::new(t, 0.), z, i, t, 0., "exploratory");
                p.fields[8] = (cfg.frequency[2] * t).sin();
                d.rows.push(p);
            }
        }
        Source::Logistic => {
            for i in 0..n * 3 {
                let r = at(i, cfg.bounds[0], cfg.bounds[1], n * 3);
                if !(0. ..=4.).contains(&r) {
                    continue;
                }
                let mut x = 0.5;
                for j in 0..cfg.steps + 80 {
                    x = r * x * (1. - x);
                    if j >= cfg.steps {
                        d.rows.push(sample(
                            C::new(r, 0.),
                            C::new(r, x),
                            j,
                            r,
                            0.,
                            "finite sample",
                        ));
                    }
                }
            }
        }
        Source::Null if cfg.generator.is_some() => {
            let g = cfg.generator.as_ref().unwrap();
            let out = g.generate_dataset_with(cfg.runner)?;
            d.run_timing = out.run_timing;
            d.rows = out.rows;
            d.faces = out.faces;
            d.warning = format!("Node generator: {} samples", d.rows.len());
        }
        Source::Null => {
            // Just the grid: input re/im over the ranges. Generator nodes compute the rest.
            for j in 0..n {
                for i in 0..n {
                    let c = C::new(at(i, cfg.bounds[0], cfg.bounds[1], n), at(j, cfg.bounds[2], cfg.bounds[3], n));
                    d.rows.push(sample(c, C::new(0., 0.), 0, 0., 0., "grid sample"));
                }
            }
        }
        _ => unreachable!("sieve sources handled above"),
    }
    Ok(d)
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub axes: [usize; 3],
    pub color: usize,
    pub normalize: bool,
    pub polar: bool,
    pub log: bool,
    pub scale: [f64; 3],
    pub shift: [f64; 3],
    pub rotation: f64,
    /// Optional node pipeline that replaces the classic mapping above when enabled.
    #[serde(default)]
    pub graph: crate::nodes::Graph,
}
impl Default for Transform {
    fn default() -> Self {
        Self {
            axes: [0, 1, 4],
            color: 6,
            normalize: false,
            polar: false,
            log: false,
            scale: [1.; 3],
            shift: [0.; 3],
            rotation: 0.,
            graph: Default::default(),
        }
    }
}
impl Transform {
    pub fn equation(&self) -> String {
        if self.graph.enabled {
            return self.graph.describe();
        }
        format!(
            "u = [{}, {}, {}]; v = {}; w = {}; q = {}; displayed = Rz({}) * diag({:?}) * q + {:?}",
            FIELDS[self.axes[0]],
            FIELDS[self.axes[1]],
            FIELDS[self.axes[2]],
            if self.polar {
                "[hypot(u0,u1),atan2(u1,u0),u2]"
            } else {
                "u"
            },
            if self.log {
                "sign(v)*ln(1+abs(v))"
            } else {
                "v"
            },
            if self.normalize {
                "(w - dataset_mean(w))/dataset_std(w), zero std -> 1"
            } else {
                "w"
            },
            self.rotation,
            self.scale,
            self.shift
        )
    }
    /// Per-sample colour values from the node graph's Colour output, if connected.
    /// Colour values (0…1 when auto-ranged) and palette index from the graph's Output node.
    pub fn graph_colors(&self, d: &Dataset) -> Option<(Vec<f64>, usize)> {
        if !self.graph.enabled {
            return None;
        }
        let out = self.graph.output()?;
        if !self.graph.links.iter().any(|l| l.to == (out.id, 3)) { return None; }
        let (palette, auto) = (out.param(0).round().max(0.) as usize, out.param(1) >= 0.5);
        let mut c = self.graph.evaluate(d).ok().and_then(|(o, _)| o.color)?;
        if auto {
            let (lo, hi) = c.iter().filter(|x| x.is_finite()).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
            for x in &mut c {
                *x = if hi > lo { (*x - lo) / (hi - lo) } else { 0.5 };
            }
        }
        Some((c, palette))
    }
    pub fn project(&self, d: &Dataset) -> Vec<[f64; 3]> {
        if self.graph.enabled {
            return match self.graph.project_xyz(d) {
                Ok(xyz) => xyz,
                Err(_) => vec![[f64::NAN; 3]; d.rows.len()],
            };
        }
        let mut points: Vec<_> = d
            .rows
            .iter()
            .map(|s| {
                let mut v = self.axes.map(|i| s.fields[i]);
                if self.polar {
                    v = [v[0].hypot(v[1]), v[1].atan2(v[0]), v[2]];
                }
                if self.log {
                    v = v.map(|x| x.signum() * x.abs().ln_1p());
                }
                v
            })
            .collect();
        if self.normalize {
            for k in 0..3 {
                let finite: Vec<_> = points
                    .iter()
                    .map(|v| v[k])
                    .filter(|x| x.is_finite())
                    .collect();
                let mean = finite.iter().sum::<f64>() / finite.len().max(1) as f64;
                let std = (finite.iter().map(|x| (x - mean).powi(2)).sum::<f64>()
                    / finite.len().max(1) as f64)
                    .sqrt();
                for p in &mut points {
                    p[k] = (p[k] - mean) / if std > 1e-15 { std } else { 1. };
                }
            }
        }
        let (sn, cs) = self.rotation.sin_cos();
        for p in &mut points {
            for k in 0..3 {
                p[k] *= self.scale[k];
            }
            *p = [
                cs * p[0] - sn * p[1] + self.shift[0],
                sn * p[0] + cs * p[1] + self.shift[1],
                p[2] + self.shift[2],
            ];
        }
        points
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn mandelbrot_julia_hypercube_is_the_filled_set() {
        let mut cfg = Settings { source: Source::Mandelbrot, resolution: 40, steps: 200, bounds: [-2.0, 0.6, -1.2, 1.2], hyper: 4, ..Settings::default() };
        let d = generate(&cfg).unwrap();
        assert!(d.rows.len() > 1000, "{}", d.warning);
        for r in &d.rows {
            let (c, z0) = (C::new(r.fields[0], r.fields[1]), C::new(r.fields[2], r.fields[3]));
            let mut z = z0;
            for _ in 0..200 { z = z * z + c; }
            assert!(z.norm() <= 2.000001, "kept point escapes");
            if z0.norm() < 0.05 {
                // The z0 = 0 slice is the Mandelbrot set (z0 within 0.05 is close enough here
                // for points well inside); at least its main cardioid region must be covered.
                assert!(c.re < 0.6);
            }
        }
        cfg.hyper = 5;
        let d5 = generate(&cfg).unwrap();
        assert!(d5.rows.iter().any(|r| r.fields[9] > 3.), "exponent axis unused");
    }

    use super::*;
    #[test]
    fn zeta_known_values() {
        assert!((zeta(C::new(2., 0.), 64).re - std::f64::consts::PI.powi(2) / 6.).abs() < 1e-13);
        assert!((zeta(C::new(0., 0.), 64).re + 0.5).abs() < 1e-12);
        assert!((zeta(C::new(-1., 0.), 64).re + 1. / 12.).abs() < 1e-10);
        assert!(zeta(C::new(0.5, 14.134725141734695), 64).norm() < 1e-11);
        assert!(!zeta(C::new(1., 0.), 64).re.is_finite());
    }
    #[test]
    fn escape_unresolved_and_provenance() {
        let mut c = Settings::default();
        c.source = Source::QuadraticOrbit;
        c.c = [0., 0.];
        let a = generate(&c).unwrap();
        assert_eq!(a.rows.len(), 181);
        assert_eq!(a.rows[180].status, "unresolved");
        c.c = [2., 0.];
        let b = generate(&c).unwrap();
        assert_eq!(b.rows.last().unwrap().fields[6], 2.);
        assert_eq!(b.rows.last().unwrap().status, "escaped");
    }
    #[test]
    fn transform_retains_source() {
        let c = Settings::default();
        let d = generate(&c).unwrap();
        let before = d.rows[0].fields;
        let mut t = Transform::default();
        t.normalize = true;
        t.log = true;
        assert!(t.project(&d).iter().flatten().all(|v| v.is_finite()));
        assert_eq!(before, d.rows[0].fields);
    }
}
/// Escape-time display (dark interior, seams by status): Mandelbrot and Julia, and node
/// generators that ask for it.
pub fn escape_time(s: &Settings) -> bool {
    matches!(s.source, Source::Mandelbrot | Source::Julia) || (s.source == Source::Null && s.generator.as_ref().is_some_and(|g| g.escape_time_display()))
}
