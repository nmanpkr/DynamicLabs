//! GPU sampling and density estimation for tinted, contractive linear IFS (including lace
//! snowflakes). Deep-view normalization stays on the CPU in arbitrary precision. Colour
//! mapping, audio effects and AA use the existing shared renderer. Unsupported work returns
//! None so the caller can use the CPU. Dispatches are bounded for cancellation and TDR safety.
use crate::ifs::{System, Variation};
use eframe::egui_wgpu::wgpu;
use std::sync::{Mutex, OnceLock, atomic::{AtomicBool, AtomicUsize, Ordering}};
use wgpu::util::DeviceExt;

struct Pipelines { sample: wgpu::ComputePipeline, smooth: wgpu::ComputePipeline }
fn pipelines(g: &crate::gpu::Gpu) -> Option<&'static Pipelines> {
    static P: OnceLock<Option<Pipelines>> = OnceLock::new();
    P.get_or_init(|| {
        let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = g.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ifs snowflake"), source: wgpu::ShaderSource::Wgsl(include_str!("ifs_gpu.wgsl").into()),
        });
        let make = |entry| g.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry), layout: None, module: &shader, entry_point: Some(entry),
            compilation_options: Default::default(), cache: None,
        });
        let result = Pipelines { sample: make("sample"), smooth: make("density_estimate") };
        if let Some(e) = crate::gpu::block_on(scope.pop()) {
            eprintln!("IFS GPU shader unavailable: {e}"); return None;
        }
        Some(result)
    }).as_ref()
}

pub fn supported(system: &System, origin: [f64; 2], matrix: [[f64; 2]; 2], width: usize) -> bool {
    // f32 must resolve positions to substantially less than one supersample. Views that
    // cannot be normalized sufficiently (e.g. overlapping copies) stay on the CPU.
    let magnitude = origin.iter().map(|x| x.abs()).fold(1f64, f64::max);
    let scale = matrix.iter().flatten().map(|x| x.abs()).fold(0f64, f64::max);
    system.tint.is_some() && system.smooth.is_finite() && (0.0..=8.0).contains(&system.smooth)
        && system.maps.iter().all(|m| m.variation == Variation::Linear
            && (0.0..=1.0).contains(&m.hue)
            && (m.a.abs() + m.b.abs()).max(m.c.abs() + m.d.abs()) < 1.0)
        && magnitude * scale * width as f64 * 2e-7 < 0.1
}

pub fn histogram(system: &System, origin: [f64; 2], matrix: [[f64; 2]; 2], size: [usize; 2], total: usize,
    cancel: &AtomicBool, progress: &AtomicUsize) -> Option<(Vec<f32>, Vec<f32>)> {
    if !supported(system, origin, matrix, size[0]) || cancel.load(Ordering::Relaxed) { return None; }
    // Serial access bounds GPU memory when editor previews and exports overlap.
    static LOCK: Mutex<()> = Mutex::new(());
    let _lock = LOCK.lock().ok()?;
    if cancel.load(Ordering::Relaxed) { return None; }
    let g = crate::gpu::gpu()?;
    let pipe = pipelines(g)?;
    let [w, h] = size;
    let bytes = w.checked_mul(h)?.checked_add(1)?.checked_mul(8)? as u64;
    let limits = g.device.limits();
    if bytes > limits.max_storage_buffer_binding_size as u64 || bytes > limits.max_buffer_size { return None; }
    let walkers = 16384usize;
    let steps = 256usize;
    let buffer = |name, size, usage| g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(name), size, usage, mapped_at_creation: false,
    });
    let hist = buffer("ifs histogram", bytes, wgpu::BufferUsages::STORAGE);
    let states = buffer("ifs walkers", (walkers * 16) as u64, wgpu::BufferUsages::STORAGE);
    let output = buffer("ifs smoothed", bytes, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = buffer("ifs readback", bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let mut map_bytes = Vec::new();
    let weight: f64 = system.maps.iter().map(|m| m.weight).sum();
    let mut cdf = 0.;
    for m in &system.maps {
        cdf += m.weight / weight;
        for v in [m.a, m.b, m.c, m.d, m.e, m.f, cdf, m.hue] { map_bytes.extend_from_slice(&(v as f32).to_le_bytes()); }
    }
    let maps = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ifs maps"), contents: &map_bytes, usage: wgpu::BufferUsages::STORAGE,
    });
    let params = |batch: usize, points: usize| {
        let mut data = Vec::new();
        for n in [w, h, walkers, steps, system.maps.len(), batch, points, 0] { data.extend_from_slice(&(n as u32).to_le_bytes()); }
        for f in [origin[0], origin[1], system.smooth, system.density, matrix[0][0], matrix[0][1], matrix[1][0], matrix[1][1]] {
            data.extend_from_slice(&(f as f32).to_le_bytes());
        }
        g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("ifs params"), contents: &data, usage: wgpu::BufferUsages::UNIFORM })
    };
    let mut done = 0;
    let mut batch = 0;
    while done < total {
        if cancel.load(Ordering::Relaxed) { return None; }
        let points = (walkers * steps).min(total - done);
        let uniform = params(batch, points);
        let group = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None, layout: &pipe.sample.get_bind_group_layout(0), entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: maps.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: states.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: hist.as_entire_binding() },
            ],
        });
        let mut encoder = g.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ifs sampling"), timestamp_writes: None });
            pass.set_pipeline(&pipe.sample); pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(walkers.div_ceil(64) as u32, 1, 1);
        }
        g.queue.submit([encoder.finish()]);
        g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        done += points; batch += 1;
        progress.store(h * done / total.max(1), Ordering::Relaxed);
    }
    if cancel.load(Ordering::Relaxed) { return None; }
    let uniform = params(batch, 0);
    let group = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None, layout: &pipe.smooth.get_bind_group_layout(0), entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: hist.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: output.as_entire_binding() },
        ],
    });
    let mut encoder = g.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ifs density estimation"), timestamp_writes: None });
        pass.set_pipeline(&pipe.smooth); pass.set_bind_group(0, &group, &[]);
        let groups = (w * h + 1).div_ceil(64);
        pass.dispatch_workgroups(groups.min(65535) as u32, groups.div_ceil(65535) as u32, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, bytes);
    g.queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    read.map_async(wgpu::MapMode::Read, .., move |r| { let _ = tx.send(r.is_ok()); });
    g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    if !rx.recv().ok()? || cancel.load(Ordering::Relaxed) { return None; }
    let data = read.get_mapped_range(..).ok()?;
    if f32::from_le_bytes(data[data.len()-8..data.len()-4].try_into().ok()?) != 0.0 {
        drop(data); read.unmap(); return None;
    }
    let mut count = Vec::with_capacity(w * h); let mut key = Vec::with_capacity(w * h);
    for pair in data[..w * h * 8].chunks_exact(8) {
        count.push(f32::from_le_bytes(pair[..4].try_into().ok()?));
        key.push(f32::from_le_bytes(pair[4..].try_into().ok()?));
    }
    drop(data); read.unmap();
    Some((count, key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::ColorImage;
    fn metrics(a: &ColorImage, b: &ColorImage) -> (f64, f64) {
        assert_eq!(a.size, b.size);
        let n = a.pixels.len() as f64;
        let mut error = 0.; let mut sx = 0.; let mut sy = 0.; let mut xx = 0.; let mut yy = 0.; let mut xy = 0.;
        for (a, b) in a.pixels.iter().zip(&b.pixels) {
            for j in 0..3 { error += (a[j] as f64 - b[j] as f64).abs(); }
            let x = (a.r() as f64 + a.g() as f64 + a.b() as f64) / 3.;
            let y = (b.r() as f64 + b.g() as f64 + b.b() as f64) / 3.;
            sx += x; sy += y; xx += x*x; yy += y*y; xy += x*y;
        }
        let mx = sx/n; let my = sy/n;
        // Global luminance SSIM, reported explicitly (not a local-window SSIM measure).
        let ssim = ((2.*mx*my+6.5025)*(2.*(xy/n-mx*my)+58.5225))
            / ((mx*mx+my*my+6.5025)*(xx/n-mx*mx+yy/n-my*my+58.5225));
        (error / (3.*n), ssim)
    }
    #[test]
    fn unsupported_and_cancelled_requests_do_not_run_gpu() {
        let s = crate::ifs::preset("Koch snowflake (7 copies)").unwrap();
        assert!(!supported(&s, [1., 0.], [[1e8, 0.], [0., 1e8]], 1920));
        assert!(!supported(&System { tint: None, ..s.clone() }, [0.,0.], [[1.,0.],[0.,1.]], 1920));
        assert!(histogram(&s, [0.,0.], [[1.,0.],[0.,1.]], [64,64], 10000, &AtomicBool::new(true), &AtomicUsize::new(0)).is_none());
        let unsupported = System { tint: None, density: 1., ..s };
        let (_, _, used) = crate::ifs::render_deep_keyed_device(&unsupported, &["0".into(),"0".into()], 3.9f64.log10(), [64,36], true, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        assert!(!used, "unsupported IFS must retain the CPU renderer");
    }
    /// Hardware validation, deliberately opt-in; never silently passes through CPU fallback.
    #[test]
    #[ignore]
    fn snowflake_gpu_quality() {
        eprintln!("adapter: {:?}", crate::gpu::adapter());
        let mut s = crate::ifs::preset("Koch snowflake (7 copies)").unwrap();
        s.density = 150.; s.smooth = 3.; s.gamma = 1.4;
        for span in [3.9f64.log10(), -1., -20.] {
            let mut images = Vec::new();
            for gpu in [false, true] {
                let start = std::time::Instant::now();
                let (img, keys, used) = crate::ifs::render_deep_keyed_device(&s, &["0".into(),"0".into()], span, [256,144], gpu, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
                assert_eq!(used, gpu, "GPU fell back at span {span}");
                assert!(keys.iter().all(|k| *k == -1. || (0.0..=1.001).contains(k)));
                eprintln!("span {span}, gpu {gpu}: {:?}", start.elapsed()); images.push(img);
            }
            let (mae, ssim) = metrics(&images[0], &images[1]);
            eprintln!("MAE {mae:.3}/255; global SSIM {ssim:.5}");
            assert!(mae < 12. && ssim > 0.95, "snowflake GPU quality regression: {mae}, {ssim}");
        }
    }
    #[test]
    #[ignore]
    fn gpu_repeatability_and_cancellation() {
        let s = crate::ifs::preset("Koch snowflake (7 copies)").unwrap();
        let render = || crate::ifs::render_deep_keyed_device(&s, &["0".into(),"0".into()], 3.9f64.log10(), [256,144], true, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        let (a, _, used) = render(); assert!(used);
        let (b, _, used) = render(); assert!(used);
        let (mae, ssim) = metrics(&a, &b);
        assert!(mae < 0.05 && ssim > 0.9999, "static GPU frames flicker: {mae}, {ssim}");
        let cancel = AtomicBool::new(false);
        let start = std::time::Instant::now();
        std::thread::scope(|scope| {
            let task = scope.spawn(|| histogram(&s, [0.,0.], [[1./3.9,0.],[0.,1./3.9]], [256,144], 1_000_000_000, &cancel, &AtomicUsize::new(0)));
            std::thread::sleep(std::time::Duration::from_millis(20));
            cancel.store(true, Ordering::Relaxed);
            assert!(task.join().unwrap().is_none());
        });
        assert!(start.elapsed().as_secs_f64() < 5., "GPU cancellation took too long");
    }
    /// Full export path including downsampling and the saved audio-reactive effects.
    /// BENCH_CHECKPOINT supplies a saved job, BENCH_OUT the report directory.
    /// BENCH_FRAMES can narrow the default opening / transition / middle / ending sample.
    #[test]
    #[ignore]
    fn benchmark_saved_song() {
        use std::{fs, path::PathBuf, time::Instant};
        let path = std::env::var("BENCH_CHECKPOINT").expect("BENCH_CHECKPOINT");
        let out = PathBuf::from(std::env::var("BENCH_OUT").expect("BENCH_OUT"));
        fs::create_dir_all(&out).unwrap();
        let j: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let recipe: crate::render_jobs::Recipe = serde_json::from_value(j["recipe"].clone()).unwrap();
        let crate::render_jobs::Recipe::Timeline { timeline, views, size, last, .. } = recipe else { panic!("timeline required") };
        assert_eq!(size, [1920,1080]);
        let frames = std::env::var("BENCH_FRAMES").unwrap_or_else(|_| format!("0,720,1800,{last}"));
        let adapter = crate::gpu::adapter().expect("A GPU is required for this benchmark");
        eprintln!("BENCH adapter {adapter}; 1080p, 2x2 AA, density {:?}", views[0].detail.ifs.as_ref().map(|s|s.density));
        // Cold initialization cost is reported separately from steady-state frame time.
        let warm = Instant::now();
        let mut warm_view = views[0].clone(); warm_view.detail.gpu = true; warm_view.detail.supersample = 1;
        let req = crate::detail::request(&warm_view.detail, [64,36], warm_view.settings.source, warm_view.settings.c, 1);
        let f = crate::detail::render(req, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        assert_eq!(f.ifs_backend, Some("IFS GPU"));
        let warm_seconds = warm.elapsed().as_secs_f64();
        let mut rows = Vec::new();
        for k in frames.split(',').map(|s|s.parse::<usize>().unwrap()) {
            let sampled = timeline.sample(k, &views).unwrap();
            let mut images = Vec::new(); let mut seconds = Vec::new();
            // Alternate order so neither backend always runs with a cold CPU/memory cache.
            let order = if rows.len() % 2 == 0 { [false,true] } else { [true,false] };
            for gpu in order {
                let mut view = sampled[0].clone(); view.detail.gpu = gpu; view.detail.supersample = 2;
                let start = Instant::now();
                let request = crate::detail::request(&view.detail, size, view.settings.source, view.settings.c, 2);
                let mut frame = crate::detail::render(request, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
                assert_eq!(frame.ifs_backend, Some(if gpu {"IFS GPU"} else {"IFS CPU"}));
                view.fx.apply_keyed(&mut frame.image, frame.key.as_deref().map(|v|v.as_slice()));
                let elapsed = start.elapsed().as_secs_f64();
                let name = if gpu {"gpu"} else {"cpu"};
                eprintln!("BENCH frame {k} {name}: {elapsed:.3}s");
                crate::bookmarks::save_png(&frame.image, &out.join(format!("frame-{k}-{name}.png"))).unwrap();
                images.push((gpu,frame.image)); seconds.push((gpu,elapsed));
            }
            let cpu = images.iter().find(|x|!x.0).unwrap(); let gpu = images.iter().find(|x|x.0).unwrap();
            let (mae,ssim) = metrics(&cpu.1,&gpu.1);
            let cpu_s = seconds.iter().find(|x|!x.0).unwrap().1; let gpu_s = seconds.iter().find(|x|x.0).unwrap().1;
            let row = serde_json::json!({"frame":k,"seconds":k as f64/timeline.fps as f64,"log10_span":sampled[0].detail.log10_span(),"cpu_seconds":cpu_s,"gpu_seconds":gpu_s,"speedup":cpu_s/gpu_s,"time_reduction_percent":100.*(1.-gpu_s/cpu_s),"mae_255":mae,"global_luminance_ssim":ssim});
            eprintln!("{row}"); rows.push(row);
            fs::write(out.join("benchmark.json"), serde_json::to_vec_pretty(&serde_json::json!({"adapter":adapter,"size":size,"aa":2,"warmup_seconds":warm_seconds,"frames":rows})).unwrap()).unwrap();
            assert!(mae < 12. && ssim > 0.95, "Benchmark image mismatch: {mae}, {ssim}");
        }
    }
}
