//! Test-only research harness. No normal-form approximation is enabled in the app.
use super::*;
use num_complex::Complex64 as C;
use std::{cell::Cell, time::Instant};

/// Inverse Koenigs series h(lambda*u)=lambda*h(u)+h(u)^2.
/// Restricted to well-separated repelling multipliers; neutral maps are rejected.
struct Koenigs {
    lambda: C,
    a: [C; 32],
}
impl Koenigs {
    fn new(lambda: C) -> Option<Self> {
        if !(1.1..=8.).contains(&lambda.norm()) {
            return None;
        }
        let mut a = [C::new(0., 0.); 32];
        a[1] = C::new(1., 0.);
        let mut power = lambda;
        for n in 2..32 {
            power *= lambda;
            let den = power - lambda;
            if den.norm() < 0.05 {
                return None;
            }
            a[n] = (1..n).map(|j| a[j] * a[n - j]).sum::<C>() / den;
        }
        Some(Self { lambda, a })
    }
    fn eval(&self, u: C) -> (C, C) {
        let (mut h, mut d) = (self.a[31], C::new(0., 0.));
        for n in (0..31).rev() {
            d = d * u + h;
            h = h * u + self.a[n];
        }
        (h, d)
    }
    fn jump(&self, w: C, budget: usize) -> Option<(C, usize)> {
        if w.norm() == 0. || w.norm() > 0.01 {
            return None;
        }
        let mut u = w;
        for _ in 0..6 {
            let (h, d) = self.eval(u);
            u -= (h - w) / d;
        }
        let n = ((0.01 / u.norm()).ln() / self.lambda.norm().ln())
            .floor()
            .max(0.) as usize;
        let n = n.min(budget).min(i32::MAX as usize);
        if n < 8 {
            return None;
        }
        let v = u * self.lambda.powi(n as i32);
        if v.norm() > 0.010001 {
            return None;
        }
        Some((self.eval(v).0, n))
    }
}

/// Unfolded approximate Abel coordinate for y'=y+y^2+epsilon.
/// This is a truncated modified-equation expansion, NOT a certified Fatou chart.
/// Phi' = 1/g + g'/2g - (g'^2/g + g'')/12, g=y^2+epsilon.
/// Phi = (1/s + s/3) atan(y/s) + log(y^2+epsilon)/2 - y/2.
/// Keep it test-only until sector, truncation and roundoff enclosures exist.
fn phi(y: C, e: C) -> (C, C, C) {
    let s = e.sqrt();
    let a = C::new(1., 0.) / s + s / 3.;
    let g = y * y + e;
    let t = (y / s).atan();
    let value = a * t + g.ln() * 0.5 - y * 0.5;
    let dy = (C::new(1., 0.) + e / 3. + y) / g - 0.5;
    let de = (-C::new(0.5, 0.) / (s * s * s) + C::new(1. / 6., 0.) / s) * t - a * y / (s * g * 2.)
        + C::new(0.5, 0.) / g;
    (value, dy, de)
}
fn fatou_jump(y: C, der: C, e: C, budget: usize) -> Option<(C, C, usize)> {
    // One sector around the real exterior cusp. No claims for arbitrary complex petals.
    if !(1e-12..=2e-8).contains(&e.re)
        || e.im.abs() > 0.5 * e.re.powf(1.5)
        || !(-1e-3..=-5e-4).contains(&y.re)
        || y.im.abs() > 1e-6
    {
        return None;
    }
    let (p, py, pe) = phi(y, e);
    let end = C::new(8e-4, 0.);
    let n = ((phi(end, e).0 - p).re * 0.95).floor().max(0.) as usize;
    let n = n.min(budget);
    if n < 256 {
        return None;
    }
    let target = p + n as f64;
    let s = e.sqrt();
    let mut next = s * (s * target).tan();
    for _ in 0..12 {
        let (v, d, _) = phi(next, e);
        let correction = (v - target) / d;
        next -= correction;
        if correction.norm() < 1e-18 {
            break;
        }
    }
    let (pn, pny, pne) = phi(next, e);
    if (pn - target).norm() > 1e-7 || next.norm() > 1e-3 || next.re <= y.re {
        return None;
    }
    Some((next, (py * der + pe - pne) / pny, n))
}
type Orbit = (usize, f64, bool, C, C, usize);
fn cusp_orbit(e: C, limit: usize, fast: bool) -> Orbit {
    let mut y = C::new(-0.5, 0.);
    let mut der = C::new(0., 0.);
    let (mut n, mut skipped) = (0, 0);
    while n < limit {
        let z = y + 0.5;
        if z.norm_sqr() > 4. {
            return (n, z.norm_sqr(), true, z, der, skipped);
        }
        if fast && skipped == 0 {
            if let Some((v, d, k)) = fatou_jump(y, der, e, limit - n) {
                y = v;
                der = d;
                n += k;
                skipped += k;
                continue;
            }
        }
        der = (y * 2. + 1.) * der + 1.;
        y += y * y + e;
        n += 1;
    }
    let z = y + 0.5;
    (n, z.norm_sqr(), z.norm_sqr() > 4., z, der, skipped)
}

fn big_cusp(e: C, limit: usize) -> (usize, f64, C, C) {
    use crate::big::Big;
    let limbs = 8;
    let er = Big::from_f64(e.re, limbs);
    let ei = Big::from_f64(e.im, limbs);
    let (mut r, mut i) = (Big::from_f64(-0.5, limbs), Big::zero());
    let mut der = C::new(0., 0.);
    for k in 0..=limit {
        let z = C::new(r.to_f64() + 0.5, i.to_f64());
        if z.norm_sqr() > 4. || k == limit {
            return (k, z.norm_sqr(), z, der);
        }
        der = z * 2. * der + 1.;
        let ri = r.mul(&i, limbs);
        r = r
            .add(&r.mul(&r, limbs).sub(&i.mul(&i, limbs), limbs), limbs)
            .add(&er, limbs);
        i = i.add(&ri.add(&ri, limbs), limbs).add(&ei, limbs);
    }
    unreachable!()
}

#[test]
fn koenigs_chart_matches_local_iterations_and_rejects_neutral() {
    assert!(Koenigs::new(C::new(1., 0.)).is_none());
    for lambda in [C::new(1.5, 0.), C::new(2., 0.5), C::new(4., 0.)] {
        let chart = Koenigs::new(lambda).unwrap();
        for exponent in [20, 100, 250] {
            let w = C::new(10f64.powi(-exponent), 10f64.powi(-exponent) * 0.3);
            let (fast, n) = chart.jump(w, 2000).expect("actual jump");
            let mut plain = w;
            for _ in 0..n {
                plain = lambda * plain + plain * plain;
            }
            assert!(
                (fast - plain).norm() / plain.norm() < 2e-12,
                "{lambda} n={n}"
            );
        }
    }
}

#[test]
#[ignore = "independent 512-bit cusp oracle and prototype timing"]
fn normal_form_cusp_accuracy_and_timing() {
    for real in [1e-8, 1e-10, 5e-12] {
        for imag in [0., 0.4, -0.4] {
            let e = C::new(real, imag * real.powf(1.5));
            let limit = 2_000_000;
            let t = Instant::now();
            let plain = cusp_orbit(e, limit, false);
            let before = t.elapsed().as_secs_f64() * 1000.;
            let t = Instant::now();
            let fast = cusp_orbit(e, limit, true);
            let after = t.elapsed().as_secs_f64() * 1000.;
            let oracle = big_cusp(e, limit);
            let smooth_error =
                (smooth_value(fast.0, fast.1) - smooth_value(oracle.0, oracle.1)).abs();
            let derivative_error = (fast.4 - oracle.3).norm() / oracle.3.norm();
            println!(
                "FATOU e={e:?} before_ms={before:.6} after_ms={after:.6} speedup={:.2} skipped={} count={}/{}/{} smooth_error={smooth_error:e} derivative_error={derivative_error:e}",
                before / after,
                fast.5,
                plain.0,
                fast.0,
                oracle.0
            );
            assert!(fast.5 > 0, "must exercise shortcut");
            assert_eq!(fast.0, oracle.0, "512-bit count {e}");
            assert_eq!(plain.0, oracle.0, "plain count {e}");
            assert!(smooth_error < 1e-6, "512-bit smooth error {smooth_error}");
            assert!(
                derivative_error < 1e-6,
                "derivative error {derivative_error}"
            );
        }
    }
}

/// Deliberately narrow renderer experiment: ordinary Mandelbrot cusp, one sample,
/// no trap/orbit layers. Includes coordinate setup, four workers, field and colour.
/// It does not replace any production dispatcher or GPU path.
fn cusp_frame(cfg: &Config, size: [usize; 2], fast: bool) -> (Field, ColorImage) {
    use crate::big::Big;
    assert_eq!(cfg.span_decades, 0);
    assert!(cfg.formula.is_empty() && cfg.layers.is_empty() && cfg.trap.is_none());
    let e0 = C::new(
        Big::parse(&cfg.center[0], 8)
            .unwrap()
            .sub(&Big::from_f64(0.25, 8), 8)
            .to_f64(),
        Big::parse(&cfg.center[1], 8).unwrap().to_f64(),
    );
    let pixel = cfg.span / size[0] as f64;
    let dcs = offsets(cfg.span, size);
    let mut data = vec![Sample::default(); dcs.len()];
    std::thread::scope(|scope| {
        for (part, offset) in data
            .chunks_mut(dcs.len().div_ceil(4))
            .zip(dcs.chunks(dcs.len().div_ceil(4)))
        {
            scope.spawn(move || {
                for (sample, dc) in part.iter_mut().zip(offset) {
                    let e = e0 + C::new(dc[0], dc[1]);
                    let v = cusp_orbit(e, cfg.iterations, fast);
                    // Every benchmark pixel must use the chart; no empty/flat win.
                    assert!((!fast || v.5 > 0) && v.2);
                    let z = [v.3.re, v.3.im];
                    let der = [v.4.re, v.4.im];
                    let (cn, cr) = stable_colour(v.0, v.1, z, [e.re + 0.25, e.im]);
                    let (dir, de) = geometry(z, der, pixel, false);
                    *sample = Sample {
                        value: smooth_value(cn, cr),
                        dir,
                        de,
                        trap: f32::NAN,
                        stripe: f32::NAN,
                        angle: v.3.arg() as f32,
                        period: 0.,
                    };
                }
            });
        }
    });
    let field = Field {
        size,
        samples: 1,
        tracked: true,
        data,
    };
    let image = colour_field(&field, cfg);
    (field, image)
}

#[test]
#[ignore = "serial end-to-end CPU cusp prototype benchmark"]
fn normal_form_frame_comparison() {
    let stop = AtomicBool::new(false);
    for (center, span) in [
        ("0.25000001", 1e-12),
        ("0.2500000001", 1e-15),
        ("0.25000000001", 4e-17),
    ] {
        let cfg = Config {
            center: [center.into(), "0".into()],
            span,
            iterations: 2_000_000,
            precision: Precision::Perturbation,
            workers: 4,
            relief: 0.4,
            ..Config::default()
        };
        let size = [48, 32];
        let req = request(&cfg, size, Source::Mandelbrot, [0.; 2], 1);
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut shifted = Vec::new();
        for round in 0..4 {
            let t = Instant::now();
            let a = render(req.clone(), &stop, &AtomicUsize::new(0)).unwrap();
            let ta = t.elapsed().as_secs_f64() * 1000.;
            let t = Instant::now();
            let (b, bi) = cusp_frame(&cfg, size, true);
            let tb = t.elapsed().as_secs_f64() * 1000.;
            let t = Instant::now();
            let (scalar, scalar_image) = cusp_frame(&cfg, size, false);
            let ts = t.elapsed().as_secs_f64() * 1000.;
            assert_eq!(a.unresolved, 0);
            let af = a.field.unwrap();
            let max_smooth = af
                .data
                .iter()
                .zip(&b.data)
                .map(|(x, y)| (x.value - y.value).abs())
                .fold(0., f64::max);
            let max_dir = af
                .data
                .iter()
                .zip(&b.data)
                .map(|(x, y)| (x.dir[0] - y.dir[0]).abs().max((x.dir[1] - y.dir[1]).abs()))
                .fold(0f32, f32::max);
            let max_de = af
                .data
                .iter()
                .zip(&b.data)
                .map(|(x, y)| ((x.de - y.de) / x.de).abs())
                .fold(0f32, f32::max);
            let different = a
                .image
                .pixels
                .iter()
                .zip(&bi.pixels)
                .filter(|(a, b)| a != b)
                .count();
            let max_channel = a
                .image
                .pixels
                .iter()
                .zip(&bi.pixels)
                .flat_map(|(a, b)| {
                    a.to_array()
                        .into_iter()
                        .zip(b.to_array())
                        .map(|(x, y)| x.abs_diff(y))
                })
                .max()
                .unwrap();
            println!(
                "FRAME_CUSP center={center} round={round} before_ms={ta:.3} after_ms={tb:.3} speedup={:.2} max_smooth={max_smooth:e} max_dir={max_dir:e} max_de_rel={max_de:e} different_pixels={different}/{} max_channel={max_channel}",
                ta / tb,
                size[0] * size[1]
            );
            assert!(max_smooth < 1e-6, "production smooth {max_smooth}");
            assert!(
                max_dir < 1e-6 && max_de < 1e-6,
                "geometry {max_dir} {max_de}"
            );
            assert!(max_channel <= 1);
            assert!(
                bi.pixels.iter().any(|p| p != &bi.pixels[0]),
                "flat prototype"
            );
            let shifted_error = scalar
                .data
                .iter()
                .zip(&b.data)
                .map(|(x, y)| (x.value - y.value).abs())
                .fold(0., f64::max);
            assert!(shifted_error < 1e-6);
            assert_eq!(scalar_image.pixels, bi.pixels, "shifted scalar image");
            println!(
                "FRAME_SHIFTED center={center} round={round} scalar_ms={ts:.3} fatou_ms={tb:.3} speedup={:.2} max_smooth={shifted_error:e}",
                ts / tb
            );
            if round > 0 {
                before.push(ta);
                after.push(tb);
                shifted.push(ts);
            }
        }
        let b = median(&mut before);
        let a = median(&mut after);
        let s = median(&mut shifted);
        println!(
            "FRAME_CUSP_MEDIAN center={center} size=48x32 workers=4 before_ms={b:.3} scalar_ms={s:.3} after_ms={a:.3} speedup={:.2} scalar_speedup={:.2}",
            b / a,
            s / a
        );
    }
}
thread_local! {
    static COUNTERS: Cell<Option<[u64; 4]>> = const { Cell::new(None) };
}
pub(super) fn count(kind: usize, amount: usize) {
    COUNTERS.with(|c| {
        if let Some(mut v) = c.get() {
            if kind == 1 {
                v[1] += 1;
                v[3] += amount as u64;
            } else {
                v[kind] += amount as u64;
            }
            c.set(Some(v));
        }
    });
}
fn fixture(name: &str) -> Config {
    let mut c = Config {
        precision: Precision::Perturbation,
        workers: 4,
        gpu: false,
        iterations: 60_000,
        ..Config::default()
    };
    match name {
        "seahorse" => {
            c.center = [
                "-0.7436438870371588707780645434936425750476099631645".into(),
                "0.1318259042053122928210973548747672652629886004964".into(),
            ];
            c.span = 2e-15;
        }
        "parabolic" => {
            c.center = ["0.2500000001".into(), "0".into()];
            c.span = 1e-15;
            c.iterations = 600_000;
        }
        "misi100" | "misi280" => {
            let depth = if name == "misi100" { 100. } else { 280. };
            c.center = crate::discover::deep_misiurewicz(
                &["-0.1011".into(), "0.9563".into()],
                Some((4, 1)),
                depth as usize + 60,
                &AtomicBool::new(false),
            )
            .unwrap()
            .c;
            c.set_log10_span(-depth);
        }
        _ => unreachable!(),
    }
    c
}
fn offsets(span: f64, size: [usize; 2]) -> Vec<Cx> {
    (0..size[1])
        .flat_map(|y| {
            (0..size[0]).map(move |x| {
                [
                    ((x as f64 + 0.5) / size[0] as f64 - 0.5) * span,
                    (0.5 - (y as f64 + 0.5) / size[1] as f64) * span * size[1] as f64
                        / size[0] as f64,
                ]
            })
        })
        .collect()
}
fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

#[test]
#[ignore = "research profiling: serial release run with --nocapture"]
fn normal_form_hard_profile() {
    let stop = AtomicBool::new(false);
    PERIODIC.with(|p| p.set(true));
    for name in ["seahorse", "parabolic", "misi100", "misi280"] {
        let cfg = fixture(name);
        let t = Instant::now();
        let span = 10f64.powf(cfg.log10_span());
        let zr = reference_orbit(&cfg.center, span, cfg.iterations, &stop).unwrap();
        let reference_ms = t.elapsed().as_secs_f64() * 1000.;
        let t = Instant::now();
        let table = Bla::build(&zr, span, &stop).unwrap();
        let table_ms = t.elapsed().as_secs_f64() * 1000.;
        let dcs = offsets(span, [24, 16]);
        let mut results = Vec::new();
        for (label, bla) in [("plain", None), ("BLA", Some(&table))] {
            COUNTERS.with(|c| c.set(Some([0; 4])));
            let t = Instant::now();
            let values: Vec<_> = dcs
                .iter()
                .map(|&dc| {
                    perturb_from_impl::<true>(
                        dc,
                        &zr,
                        cfg.iterations,
                        true,
                        &stop,
                        [0.; 2],
                        [0.; 2],
                        0,
                        0,
                        1.,
                        bla,
                    )
                    .unwrap()
                })
                .collect();
            let elapsed = t.elapsed().as_secs_f64() * 1000.;
            let stats = COUNTERS.with(|c| c.replace(None).unwrap());
            let escaped = values.iter().filter(|v| v.2).count();
            let range = values
                .iter()
                .filter(|v| v.2)
                .map(|v| v.0)
                .fold((usize::MAX, 0), |(a, b), n| (a.min(n), b.max(n)));
            println!(
                "PROFILE {name} {label} reference_ms={reference_ms:.3} table_ms={table_ms:.3} pixel_ms={elapsed:.3} loop_visits={} jumps={} represented={} rebases={} escaped={escaped}/{} escape_range={range:?}",
                stats[0],
                stats[1],
                stats[3],
                stats[2],
                values.len()
            );
            results.push(values);
        }
        let agree = results[0]
            .iter()
            .zip(&results[1])
            .filter(|(a, b)| (a.0, a.2) == (b.0, b.2))
            .count();
        println!("PROFILE_AGREEMENT {name} exact_count={agree}/{}", dcs.len());
        // Full production path, including setup, colouring and worker overhead.
        let mut times = Vec::new();
        for _ in 0..3 {
            let t = Instant::now();
            let frame = render(
                request(&cfg, [96, 64], Source::Mandelbrot, [0.; 2], 1),
                &stop,
                &AtomicUsize::new(0),
            )
            .unwrap();
            times.push(t.elapsed().as_secs_f64() * 1000.);
            assert!(
                frame
                    .image
                    .pixels
                    .iter()
                    .any(|p| p != &frame.image.pixels[0]),
                "flat {name}"
            );
        }
        println!(
            "FRAME_BASELINE {name} size=96x64 workers=4 median_ms={:.3} rounds={times:?}",
            median(&mut times.clone())
        );
    }
}

#[test]
#[ignore = "extended depth and high-period baseline profiling"]
fn normal_form_extended_profile() {
    let stop = AtomicBool::new(false);
    let m = crate::discover::deep_misiurewicz(
        &["-0.1011".into(), "0.9563".into()],
        Some((4, 1)),
        1060,
        &stop,
    )
    .unwrap();
    let mut deep = Config {
        center: m.c,
        iterations: 60_000,
        precision: Precision::Perturbation,
        workers: 4,
        ..Config::default()
    };
    deep.set_log10_span(-1000.);
    let (center, period, size) = crate::discover::deep_nucleus(
        &["-0.743643887037151".into(), "0.131825904205330".into()],
        1e-12,
        20_000,
        &stop,
    )
    .unwrap();
    println!("HIGH_PERIOD_FIXTURE period={period} size={size:e} center={center:?}");
    let mut minibrot = Config {
        center,
        iterations: (period * 40).min(MAX_ITERATIONS),
        precision: Precision::Perturbation,
        workers: 4,
        ..Config::default()
    };
    minibrot.set_log10_span((size * 4.).log10());
    for (name, cfg) in [("misi1000", deep), ("high-period-minibrot", minibrot)] {
        let t = Instant::now();
        let zr = reference_orbit_log(&cfg.center, cfg.log10_span(), cfg.iterations, &stop).unwrap();
        let reference_ms = t.elapsed().as_secs_f64() * 1000.;
        let mut cache = ReferenceCache::new(cfg.log10_span());
        let mut cold = Vec::new();
        let mut warm = Vec::new();
        for _ in 0..3 {
            let req = request(&cfg, [48, 32], Source::Mandelbrot, [0.; 2], 1);
            let t = Instant::now();
            let a = render(req.clone(), &stop, &AtomicUsize::new(0)).unwrap();
            cold.push(t.elapsed().as_secs_f64() * 1000.);
            let t = Instant::now();
            let b = render_reusing(req, &stop, &AtomicUsize::new(0), &mut cache).unwrap();
            warm.push(t.elapsed().as_secs_f64() * 1000.);
            assert_eq!(a.image.pixels, b.image.pixels);
            assert!(
                a.image.pixels.iter().any(|p| p != &a.image.pixels[0]),
                "flat {name}"
            );
            assert!(a.escaped_iterations.is_some(), "no escapes {name}");
            println!(
                "EXTENDED {name} span_log10={} cap={} reference_ms={reference_ms:.3} reference_len={} cold_ms={:.3} reuse_ms={:.3} escaped_range={:?} unresolved={} represented_initial_skip={}",
                cfg.log10_span(),
                cfg.iterations,
                zr.len(),
                cold.last().unwrap(),
                warm.last().unwrap(),
                a.escaped_iterations,
                a.unresolved,
                a.skipped
            );
        }
        println!(
            "EXTENDED_MEDIAN {name} cold_ms={:.3} reuse_all_rounds_ms={:.3} reuse_builds={} reuse_hits={}",
            median(&mut cold),
            median(&mut warm),
            cache.builds,
            cache.hits
        );
    }
}
