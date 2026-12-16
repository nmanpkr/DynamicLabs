use super::*;

#[test]
fn gpu_final_iteration_escape_and_state_match_cpu() {
    if crate::gpu::gpu().is_none() {
        return;
    }
    let stop = AtomicBool::new(false);
    let center = ["1".into(), "0".into()];
    for limit in [2, 3, 4] {
        let zr = reference_orbit(&center, 0.1, limit, &stop).unwrap();
        let raw = crate::gpu::perturb(
            &zr,
            [1, 1],
            1,
            0.1,
            limit,
            true,
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        let cpu = perturb([0.; 2], &zr, limit, true, &stop, None).unwrap();
        assert_eq!(
            (raw[0].0, raw[0].1, raw[0].2, raw[0].3),
            (cpu.0, cpu.1, cpu.2, cpu.3)
        );
        assert!((raw[0].4[0] - cpu.4[0] * 0.1).abs() < 1e-6);
    }
}

#[test]
fn sensitive_gpu_frame_is_rejected_and_rendered_on_cpu() {
    if crate::gpu::gpu().is_none() {
        return;
    }
    let stop = AtomicBool::new(false);
    let cfg = Config {
        center: ["-0.743643887037151".into(), "0.131825904205330".into()],
        span: 1e-12,
        iterations: 8000,
        precision: Precision::Perturbation,
        workers: 2,
        gpu: true,
        ..Config::default()
    };
    let req = request(&cfg, [40, 24], Source::Mandelbrot, [0.; 2], 1);
    let zr = reference_orbit(&cfg.center, cfg.span, cfg.iterations, &stop).unwrap();
    assert!(
        render_gpu(
            &req,
            &zr,
            std::time::Instant::now(),
            &stop,
            &AtomicUsize::new(0),
            None
        )
        .unwrap()
        .is_none()
    );
    let guarded = render(req, &stop, &AtomicUsize::new(0)).unwrap();
    let cpu = render(
        request(
            &Config { gpu: false, ..cfg },
            [40, 24],
            Source::Mandelbrot,
            [0.; 2],
            1,
        ),
        &stop,
        &AtomicUsize::new(0),
    )
    .unwrap();
    assert_eq!(guarded.unresolved, cpu.unresolved);
    assert_eq!(guarded.image.pixels, cpu.image.pixels);
}

#[test]
fn derivative_and_orbit_layers_request_the_data_they_need() {
    let stop = AtomicBool::new(false);
    for source in [LayerSource::Distance, LayerSource::Slope] {
        let base = Config {
            center: ["1".into(), "0".into()],
            span: 0.2,
            iterations: 20,
            relief: 0.,
            edges: 0.,
            precision: Precision::Perturbation,
            ..Config::default()
        };
        let cfg = Config {
            layers: vec![Layer {
                source,
                ..Layer::default()
            }],
            ..base.clone()
        };
        let plain = request(&base, [16, 10], Source::Mandelbrot, [0.; 2], 1);
        let layered = request(&cfg, [16, 10], Source::Mandelbrot, [0.; 2], 1);
        assert!(
            !colour_only_change(&plain, &layered),
            "adding a derivative layer must calculate derivatives"
        );
        for gpu in [false, true] {
            let frame = render(
                request(
                    &Config { gpu, ..cfg.clone() },
                    [16, 10],
                    Source::Mandelbrot,
                    [0.; 2],
                    1,
                ),
                &stop,
                &AtomicUsize::new(0),
            )
            .unwrap();
            let field = frame.field.unwrap();
            assert!(field.tracked);
            assert!(
                field
                    .data
                    .iter()
                    .any(|s| s.de.is_finite() && s.dir != [0.; 2])
            );
        }
    }
    for source in [LayerSource::Stripe, LayerSource::Period] {
        let cfg = Config {
            center: ["-1.75".into(), "0".into()],
            span: 0.08,
            iterations: 1000,
            precision: Precision::Perturbation,
            layers: vec![Layer {
                source,
                ..Layer::default()
            }],
            ..Config::default()
        };
        let cpu = render(
            request(&cfg, [24, 16], Source::Mandelbrot, [0.; 2], 1),
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        let gpu = render(
            request(
                &Config { gpu: true, ..cfg },
                [24, 16],
                Source::Mandelbrot,
                [0.; 2],
                1,
            ),
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        assert_eq!(
            cpu.image.pixels, gpu.image.pixels,
            "unsupported GPU orbit layer {source:?}"
        );
    }
}

#[test]
#[ignore = "manual CPU/GPU Dive timing; run alone in release"]
fn bench_dive_acceleration() {
    let stop = AtomicBool::new(false);
    let progress = AtomicUsize::new(0);
    let width = std::env::var("DIVE_BENCH_WIDTH")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(320);
    let size = [width, width * 9 / 16];
    println!(
        "DIVE_BENCH adapter={:?} size={size:?} CPU workers=4; 1 warmup + 7 interleaved rounds",
        crate::gpu::adapter()
    );
    for gpu in [false, true] {
        if gpu && crate::gpu::gpu().is_none() {
            println!("DIVE_BENCH GPU unavailable");
            continue;
        }
        for (name, center, span, iterations) in [
            (
                "seahorse",
                ["-0.743643887037151", "0.131825904205330"],
                1e-12,
                8000,
            ),
            (
                "misiurewicz",
                ["-0.10109636384562", "0.95628651080914"],
                1e-12,
                8000,
            ),
            ("deep-tip", ["0", "1"], 1e-28, 4000),
        ] {
            let modes = ["linear-cold", "linear-reuse", "quadratic-reuse"];
            let base = Config {
                center: center.map(String::from),
                span,
                iterations,
                gpu,
                precision: Precision::Perturbation,
                workers: 4,
                supersample: 1,
                auto_iterations: false,
                ..Config::default()
            };
            let mut times: [Vec<f64>; 3] = Default::default();
            for rep in 0..8 {
                for j in 0..modes.len() {
                    let mode_index = (j + rep) % modes.len();
                    let mode = modes[mode_index];
                    let reuse = mode.ends_with("reuse");
                    let mut cache = ReferenceCache::new(base.log10_span() - 0.45);
                    let started = std::time::Instant::now();
                    let mut escaped = 0;
                    for frame in 0..4 {
                        let mut cfg = base.clone();
                        cfg.quadratic_skipping = mode.starts_with("quadratic");
                        cfg.set_log10_span(base.log10_span() - frame as f64 * 0.15);
                        let req = request(&cfg, size, Source::Mandelbrot, [0.; 2], 1);
                        let f = if reuse {
                            render_reusing(req, &stop, &progress, &mut cache)
                        } else {
                            render(req, &stop, &progress)
                        }
                        .unwrap();
                        escaped += size[0] * size[1] - f.unresolved;
                    }
                    assert!(escaped > 0, "benchmark must render escaped samples");
                    if reuse {
                        assert_eq!((cache.builds, cache.hits), (1, 3));
                    }
                    if rep > 0 {
                        times[mode_index].push(started.elapsed().as_secs_f64() * 1000.);
                    }
                }
            }
            for (mode, times) in modes.iter().zip(&mut times) {
                times.sort_by(f64::total_cmp);
                println!(
                    "DIVE_BENCH backend={} scene={name} mode={mode} frames=4 size={}x{} median_ms={:.3} runs={times:?}",
                    if gpu { "GPU" } else { "CPU-4" },
                    size[0],
                    size[1],
                    times[3]
                );
            }
        }
    }
}

#[test]
fn reference_reuse_matches_fresh_and_invalidates() {
    let stop = AtomicBool::new(false);
    let mut cache = ReferenceCache::new(-50.);
    let mut cfg = Config {
        center: ["-0.743643887037151".into(), "0.131825904205330".into()],
        span: 1e-12,
        iterations: 4000,
        gpu: false,
        quadratic_skipping: false,
        precision: Precision::Perturbation,
        ..Config::default()
    };
    for depth in [-12., -14., -50., -13.] {
        cfg.set_log10_span(depth);
        let req = request(&cfg, [32, 24], Source::Mandelbrot, [0.; 2], 1);
        let a = render(req.clone(), &stop, &AtomicUsize::new(0)).unwrap();
        let b = render_reusing(req, &stop, &AtomicUsize::new(0), &mut cache).unwrap();
        assert_eq!(a.unresolved, b.unresolved);
        assert_eq!(a.image.pixels, b.image.pixels, "reference reuse at {depth}");
    }
    assert_eq!((cache.builds, cache.hits), (1, 3));
    cfg.iterations += 100;
    cache.reference(&cfg, &stop).unwrap();
    assert_eq!(cache.builds, 2);
    cfg.center[0] = "-0.75".into();
    cache.reference(&cfg, &stop).unwrap();
    assert_eq!(cache.builds, 3);
    cfg.set_log10_span(-100.);
    cache.reference(&cfg, &stop).unwrap();
    assert_eq!(cache.builds, 4);
    assert!(cache.reference(&cfg, &AtomicBool::new(true)).is_err());
    assert_eq!(cache.builds, 4);
}

#[test]
fn quadratic_render_matches_plain_fields_and_shading() {
    let stop = AtomicBool::new(false);
    for (center, span) in [
        (["-0.743643887037151", "0.131825904205330"], 1e-12),
        (["-0.10109636384562", "0.95628651080914"], 1e-12),
        (["-1.7548776662466927", "0"], 1e-9),
        (["0", "1"], 1e-28),
    ] {
        let cfg = Config {
            center: center.map(String::from),
            span,
            iterations: 8000,
            relief: 0.4,
            quadratic_skipping: true,
            precision: Precision::Perturbation,
            workers: 2,
            ..Config::default()
        };
        let a = render(
            request(
                &Config {
                    bla: false,
                    ..cfg.clone()
                },
                [64, 40],
                Source::Mandelbrot,
                [0.; 2],
                1,
            ),
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        let b = render(
            request(&cfg, [64, 40], Source::Mandelbrot, [0.; 2], 1),
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        let af = a.field.unwrap();
        let bf = b.field.unwrap();
        let mut same = 0;
        let mut class = 0;
        for (x, y) in af.data.iter().zip(&bf.data) {
            if x.value.is_nan() == y.value.is_nan() {
                class += 1;
            }
            if (x.value.is_nan() && y.value.is_nan()) || (x.value - y.value).abs() < 0.001 {
                same += 1;
            }
        }
        println!(
            "CPU_FIELD span={span} classification={class}/{} smooth_0.001={same}/{}",
            af.data.len(),
            af.data.len()
        );
        assert_eq!(class, af.data.len(), "interior classification");
        assert!(same * 1000 >= af.data.len() * 995, "smooth values");
        let pixels = a
            .image
            .pixels
            .iter()
            .zip(&b.image.pixels)
            .filter(|(x, y)| {
                x.to_array()
                    .iter()
                    .zip(y.to_array())
                    .all(|(a, b)| a.abs_diff(b) <= 1)
            })
            .count();
        assert!(
            pixels * 1000 >= a.image.pixels.len() * 995,
            "shaded image at {center:?}: {pixels}/{}",
            a.image.pixels.len()
        );
    }
}

#[test]
fn reference_reuse_extended_range_and_iteration_decrease() {
    let stop = AtomicBool::new(false);
    let mut cache = ReferenceCache::new(-400.);
    let mut cfg = Config {
        center: ["0".into(), "1".into()],
        iterations: 2000,
        precision: Precision::Perturbation,
        ..Config::default()
    };
    for (depth, limit) in [(-200., 2000), (-400., 1000), (-300., 2000)] {
        cfg.set_log10_span(depth);
        cfg.iterations = limit;
        let req = request(&cfg, [12, 8], Source::Mandelbrot, [0.; 2], 1);
        let a = render(req.clone(), &stop, &AtomicUsize::new(0)).unwrap();
        let b = render_reusing(req, &stop, &AtomicUsize::new(0), &mut cache).unwrap();
        assert_eq!(a.image.pixels, b.image.pixels);
        assert_eq!(a.unresolved, b.unresolved);
    }
    assert_eq!((cache.builds, cache.hits), (1, 2));
}

#[test]
fn quadratic_skips_match_plain_and_high_precision() {
    let stop = AtomicBool::new(false);
    PERIODIC.with(|p| p.set(false));
    let mut jumps = 0;
    for (center, span, limit) in [
        (["-0.743643887037151", "0.131825904205330"], 1e-12, 8000),
        (["-0.10109636384562", "0.95628651080914"], 1e-12, 4000),
        (["-1.7548776662466927", "0"], 1e-9, 4000),
        (["0", "1"], 1e-28, 4000),
        (["0", "1"], 1e-60, 4000),
    ] {
        let cfg = Config {
            center: center.map(String::from),
            span,
            iterations: limit,
            ..Config::default()
        };
        let zr = reference_orbit(&cfg.center, span, limit, &stop).unwrap();
        let q = quadratic::Quadratic::build(&zr, span, 1e-18, &stop).unwrap();
        let mut t = Bla::build(&zr, span, &stop).unwrap();
        t.quadratic = Some(q);
        for y in 0..8 {
            for x in 0..10 {
                let dc = [
                    (x as f64 / 10. - 0.45) * span,
                    (y as f64 / 8. - 0.4375) * span,
                ];
                let plain = perturb(dc, &zr, limit, true, &stop, None).unwrap();
                let fast = perturb_from(
                    dc,
                    &zr,
                    limit,
                    true,
                    &stop,
                    [0.; 2],
                    [0.; 2],
                    0,
                    0,
                    1.,
                    Some(&t),
                )
                .unwrap();
                assert_eq!((plain.0, plain.2), (fast.0, fast.2), "{center:?} {dc:?}");
                if plain.2 {
                    assert!(
                        (smooth_value(plain.0, plain.1) - smooth_value(fast.0, fast.1)).abs()
                            < 1e-6,
                        "smooth {} vs {} at {center:?} {dc:?}, iterations {}",
                        smooth_value(plain.0, plain.1),
                        smooth_value(fast.0, fast.1),
                        plain.0
                    );
                    let rel = (fast.4[0] - plain.4[0]).hypot(fast.4[1] - plain.4[1])
                        / plain.4[0].hypot(plain.4[1]).max(1e-200);
                    assert!(rel < 1e-6, "derivative {rel}");
                }
                // Independent fixed-precision big-number oracle, with extra guard limbs.
                if x % 3 == 0 && y % 3 == 0 {
                    let n = crate::big::limbs_for_span(span) + 3;
                    use crate::big::Big;
                    let cr = Big::parse(center[0], n)
                        .unwrap()
                        .add(&Big::from_f64(dc[0], n), n);
                    let ci = Big::parse(center[1], n)
                        .unwrap()
                        .add(&Big::from_f64(dc[1], n), n);
                    let (mut re, mut im) = (Big::zero(), Big::zero());
                    let mut count = limit;
                    for k in 0..limit {
                        if re.to_f64().hypot(im.to_f64()) > 2. {
                            count = k;
                            break;
                        }
                        let sq = re.mul(&re, n).sub(&im.mul(&im, n), n);
                        let ri = re.mul(&im, n);
                        re = sq.add(&cr, n);
                        im = ri.add(&ri, n).add(&ci, n);
                    }
                    assert_eq!(fast.0, count, "high precision {center:?} {dc:?}");
                }
            }
        }
        // A skip must actually be usable on a nonzero perturbed orbit.
        let dc = [span * 0.1, span * 0.15];
        let mut w = dc;
        for m in 1..zr.len().min(1000) - 1 {
            if t.quadratic
                .as_ref()
                .unwrap()
                .lookup(m, w[0] * w[0] + w[1] * w[1], limit - m)
                .is_some()
            {
                jumps += 1;
            }
            w = cadd(cadd(cscale(cmul(zr[m], w), 2.), cmul(w, w)), dc);
            if !w.iter().all(|x| x.is_finite()) {
                break;
            }
        }
    }
    PERIODIC.with(|p| p.set(true));
    assert!(
        jumps > 0,
        "quadratic validation must exercise actual shortcuts"
    );
}

#[test]
fn gpu_quadratic_matches_ordinary_gpu_and_cpu() {
    if crate::gpu::gpu().is_none() {
        return;
    }
    let stop = AtomicBool::new(false);
    for (center, span) in [
        (["-0.743643887037151", "0.131825904205330"], 1e-12),
        (["-0.743643887037151", "0.131825904205330"], 1e-20),
        (["-0.10109636384562", "0.95628651080914"], 1e-24),
        (["0", "1"], 1e-28),
    ] {
        let center = center.map(String::from);
        let zr = reference_orbit(&center, span, 8000, &stop).unwrap();
        let a = crate::gpu::perturb(
            &zr,
            [40, 24],
            1,
            span,
            8000,
            true,
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        let b = crate::gpu::perturb_with_quadratic(
            &zr,
            [40, 24],
            1,
            span,
            8000,
            true,
            true,
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        let mut same = 0;
        let mut cpu_same = 0;
        let mut plain_cpu_same = 0;
        let mut max_derivative = 0f64;
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            if (x.0, x.2) == (y.0, y.2) {
                same += 1;
            }
            let dc = [
                ((i % 40) as f64 + 0.5) / 40. - 0.5,
                (0.5 - ((i / 40) as f64 + 0.5) / 24.) * 24. / 40.,
            ]
            .map(|v| v * span);
            let cpu = perturb(dc, &zr, 8000, true, &stop, None).unwrap();
            if (y.0, y.2) == (cpu.0, cpu.2) {
                cpu_same += 1;
            }
            if (x.0, x.2) == (cpu.0, cpu.2) {
                plain_cpu_same += 1;
            }
            if x.2 && y.2 && x.0 == y.0 {
                let rel =
                    (x.4[0] - y.4[0]).hypot(x.4[1] - y.4[1]) / x.4[0].hypot(x.4[1]).max(1e-100);
                assert!(rel.is_finite());
                max_derivative = max_derivative.max(rel);
            }
        }
        println!(
            "GPU_CHECK span={span} shortcut/plain={same}/{} shortcut/CPU={cpu_same}/{} plain/CPU={plain_cpu_same}/{} max_derivative_relative={max_derivative}",
            a.len(),
            a.len(),
            a.len()
        );
        assert!(
            same * 1000 >= a.len() * 995,
            "GPU quadratic regressed escape counts"
        );
        assert!(
            cpu_same >= plain_cpu_same,
            "GPU must not reduce existing agreement with double precision"
        );
        assert!(max_derivative < 0.005, "GPU derivative chain rule");
    }
}

#[test]
fn shortcut_domains_are_reused_only_when_valid_and_useful() {
    let stop = AtomicBool::new(false);
    let cfg = Config {
        center: ["0".into(), "1".into()],
        span: 1e-28,
        iterations: 4000,
        ..Config::default()
    };
    let mut cache = ReferenceCache::new(-30.);
    let (zr, _) = cache.reference(&cfg, &stop).unwrap();
    let a = cache.table(&zr, 1e-28, true, &stop).unwrap();
    let b = cache.table(&zr, 0.8e-28, true, &stop).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    let c = cache.table(&zr, 2e-28, true, &stop).unwrap();
    assert!(!Arc::ptr_eq(&b, &c));
    let d = cache.table(&zr, 1e-30, true, &stop).unwrap();
    assert!(!Arc::ptr_eq(&c, &d));
    let e = cache.table(&zr, 1e-30, false, &stop).unwrap();
    assert!(!Arc::ptr_eq(&d, &e));
}
