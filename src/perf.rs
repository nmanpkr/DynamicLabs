//! Performance monitor panel view: CPU and GPU load and temperatures, memory, and the app's own
//! throughput (pixel samples per second, frames, render jobs, UI frame rate), as gauges and
//! history graphs. A sampler thread runs only while a Perf panel is on screen.
use crate::*;
use eframe::egui::{Color32, Pos2, Stroke};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// App-wide counters, bumped wherever work finishes.
pub static PIXEL_SAMPLES: AtomicU64 = AtomicU64::new(0);
pub static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Calculation time of finished frames, in microseconds.
pub static CALC_MICROS: AtomicU64 = AtomicU64::new(0);
/// Record a finished pixel frame: `samples` sub-pixel samples computed in `secs`.
pub fn record_frame(samples: u64, secs: f64) {
    PIXEL_SAMPLES.fetch_add(samples, Ordering::Relaxed);
    FRAMES.fetch_add(1, Ordering::Relaxed);
    CALC_MICROS.fetch_add((secs.max(0.) * 1e6) as u64, Ordering::Relaxed);
}

/// One reading of the machine (from the sampler thread).
#[derive(Clone, Copy, Debug, Default)]
pub struct Machine {
    pub cpu: f32,
    pub cores: [f32; 32],
    pub ncores: usize,
    pub cpu_temp: Option<f32>,
    pub ram_used: u64,
    pub ram_total: u64,
    pub app_ram: u64,
    pub gpu: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub vram_used: Option<f32>,
    pub vram_total: Option<f32>,
    pub gpu_power: Option<f32>,
}
/// One point of the history graphs (per second).
#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    pub m: Machine,
    /// Pixel samples per second, frames per second (pixel frames), render-job frames per
    /// minute, UI frames per second.
    pub samples_s: f64,
    pub frames_s: f64,
    pub job_fpm: f64,
    pub ui_fps: f64,
}
pub const HISTORY: usize = 300;
pub struct State {
    machine: Arc<Mutex<Machine>>,
    /// Seconds (app time) a Perf panel was last drawn; the sampler stops 3 s after.
    seen: Arc<AtomicU64>,
    running: bool,
    pub history: VecDeque<Point>,
    last: (f64, u64, u64, usize),
    ui_frames: u32,
    gpu_name: Arc<Mutex<String>>,
}
impl Default for State {
    fn default() -> Self {
        Self { machine: Default::default(), seen: Default::default(), running: false, history: VecDeque::with_capacity(HISTORY), last: (0., 0, 0, 0), ui_frames: 0, gpu_name: Default::default() }
    }
}
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
/// Query NVIDIA GPUs (load %, °C, MiB used/total, W). Runs nvidia-smi directly with fixed
/// arguments; None on other GPUs or when it is not installed.
fn nvidia() -> Option<(String, [Option<f32>; 5])> {
    let out = crate::console::quiet_command("nvidia-smi")
        .args(["--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,power.draw", "--format=csv,noheader,nounits"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next()?;
    let mut f = line.split(',').map(|s| s.trim());
    let name = f.next()?.to_string();
    let v: Vec<Option<f32>> = f.map(|s| s.parse().ok()).collect();
    Some((name, [v.first().copied().flatten(), v.get(1).copied().flatten(), v.get(2).copied().flatten(), v.get(3).copied().flatten(), v.get(4).copied().flatten()]))
}
fn start_sampler(st: &mut State) {
    st.running = true;
    let (out, seen, name) = (st.machine.clone(), st.seen.clone(), st.gpu_name.clone());
    std::thread::spawn(move || {
        let mut sys = sysinfo::System::new();
        let mut comps = sysinfo::Components::new_with_refreshed_list();
        let pid = sysinfo::get_current_pid().ok();
        let mut tick = 0u64;
        let mut gpu = None;
        while now_ms().saturating_sub(seen.load(Ordering::Relaxed)) < 3000 {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            if let Some(p) = pid {
                sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[p]), true);
            }
            comps.refresh(false);
            // nvidia-smi takes ~100 ms; every other second is plenty.
            if tick % 2 == 0 {
                gpu = nvidia();
                if let Some((n, _)) = &gpu {
                    *name.lock().unwrap() = n.clone();
                }
            }
            tick += 1;
            let mut m = Machine { cpu: sys.global_cpu_usage(), ram_used: sys.used_memory(), ram_total: sys.total_memory(), ..Default::default() };
            for (k, c) in sys.cpus().iter().take(32).enumerate() {
                m.cores[k] = c.cpu_usage();
                m.ncores = k + 1;
            }
            m.app_ram = pid.and_then(|p| sys.process(p)).map_or(0, |p| p.memory());
            // CPU temperature, when the platform reports one (Windows often needs admin/WMI).
            m.cpu_temp = comps
                .iter()
                .filter(|c| { let l = c.label().to_lowercase(); l.contains("cpu") || l.contains("package") || l.contains("tctl") || l.contains("core") })
                .filter_map(|c| c.temperature())
                .filter(|t| t.is_finite() && *t > 0.)
                .fold(None, |a: Option<f32>, t| Some(a.map_or(t, |a| a.max(t))));
            if let Some((_, g)) = &gpu {
                (m.gpu, m.gpu_temp, m.vram_used, m.vram_total, m.gpu_power) = (g[0], g[1], g[2], g[3], g[4]);
            }
            *out.lock().unwrap() = m;
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
    });
}
fn gauge(p: &egui::Painter, c: Pos2, r: f32, frac: f32, colour: Color32, value: &str, label: &str) {
    let (a0, a1) = (std::f32::consts::PI * 0.75, std::f32::consts::PI * 2.25);
    let arc = |t: f32, rr: f32| -> Vec<Pos2> { (0..=48).map(|k| { let a = a0 + (a1 - a0) * t * k as f32 / 48.; c + rr * egui::vec2(a.cos(), a.sin()) }).collect() };
    p.add(egui::Shape::line(arc(1., r), Stroke::new(7., Color32::from_gray(45))));
    if frac > 0.001 {
        p.add(egui::Shape::line(arc(frac.clamp(0., 1.), r), Stroke::new(7., colour)));
    }
    p.text(c, egui::Align2::CENTER_CENTER, value, egui::FontId::proportional(16.), Color32::WHITE);
    p.text(c + egui::vec2(0., r * 0.75), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(11.), theme::MUTED);
}
/// Load colour: green → amber → red.
fn heat(f: f32) -> Color32 {
    let f = f.clamp(0., 1.);
    if f < 0.6 { Color32::from_rgb(110, 200, 130) } else if f < 0.85 { Color32::from_rgb(235, 180, 70) } else { Color32::from_rgb(235, 95, 85) }
}
/// A history graph of one or more series (each scaled to `max`, or to its own peak when None).
fn graph(ui: &mut egui::Ui, title: &str, series: &[(&str, Color32, Vec<f64>)], max: Option<f64>, unit: &str) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 92.), egui::Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, 4., theme::RAISED);
    let peak = max.unwrap_or_else(|| series.iter().flat_map(|s| s.2.iter().copied()).fold(0., f64::max).max(1e-9) * 1.1);
    for k in 1..4 {
        let y = r.top() + r.height() * k as f32 / 4.;
        p.line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], Stroke::new(1., Color32::from_gray(40)));
    }
    let mut label = String::new();
    for (name, col, v) in series {
        if v.len() > 1 {
            let n = HISTORY as f32;
            let off = n - v.len() as f32;
            let pts: Vec<Pos2> = v.iter().enumerate().map(|(k, x)| egui::pos2(r.left() + r.width() * (off + k as f32) / (n - 1.), r.bottom() - 4. - (r.height() - 18.) * (*x / peak).clamp(0., 1.) as f32)).collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.6, *col)));
        }
        if let Some(last) = v.last() {
            label += &format!("  {name} {}{unit}", short(*last));
        }
    }
    p.text(r.left_top() + egui::vec2(6., 3.), egui::Align2::LEFT_TOP, format!("{title}{label}"), egui::FontId::proportional(11.), Color32::from_gray(210));
    p.text(r.right_top() + egui::vec2(-6., 3.), egui::Align2::RIGHT_TOP, format!("max {}{unit}", short(peak)), egui::FontId::proportional(10.), theme::MUTED);
}
fn short(x: f64) -> String {
    if x >= 1e9 { format!("{:.2}G", x / 1e9) } else if x >= 1e6 { format!("{:.2}M", x / 1e6) } else if x >= 1e4 { format!("{:.1}k", x / 1e3) } else if x >= 100. { format!("{x:.0}") } else { format!("{x:.1}") }
}
pub fn perf_view(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, i: usize, rect: egui::Rect) {
    ui.painter_at(rect).rect_filled(rect, 0., theme::BG);
    let now = app.now;
    let job = app.render_ui.job.as_ref().map(|j| j.progress.load(Ordering::Relaxed)).unwrap_or(0);
    let st = &mut app.perf;
    st.seen.store(now_ms(), Ordering::Relaxed);
    if !st.running || Arc::strong_count(&st.machine) == 1 {
        start_sampler(st);
    }
    st.ui_frames += 1;
    // Once a second: a history point from the counters' change.
    if now - st.last.0 >= 1. {
        let dt = (now - st.last.0).max(1e-3);
        let (s, f) = (PIXEL_SAMPLES.load(Ordering::Relaxed), FRAMES.load(Ordering::Relaxed));
        let first = st.last.0 == 0.;
        let pt = Point {
            m: *st.machine.lock().unwrap(),
            samples_s: if first { 0. } else { s.saturating_sub(st.last.1) as f64 / dt },
            frames_s: if first { 0. } else { f.saturating_sub(st.last.2) as f64 / dt },
            job_fpm: if first || job < st.last.3 { 0. } else { (job - st.last.3) as f64 / dt * 60. },
            ui_fps: st.ui_frames as f64 / dt,
        };
        st.last = (now, s, f, job);
        st.ui_frames = 0;
        if st.history.len() >= HISTORY {
            st.history.pop_front();
        }
        st.history.push_back(pt);
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    let mut close = false;
    let latest = st.history.back().copied().unwrap_or_default();
    let m = latest.m;
    let gpu_name = st.gpu_name.lock().unwrap().clone();
    let col = |f: fn(&Point) -> f64| -> Vec<f64> { st.history.iter().map(f).collect() };
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(10.)).id_salt(("perf", i)), |ui| {
        ui.horizontal(|ui| {
            ui.heading("Performance");
            if ui.button("✕ Close view").clicked() {
                close = true;
            }
            theme::note(ui, format!("{} cores{} · updates every second · last {} s", m.ncores, if gpu_name.is_empty() { String::new() } else { format!(" · {gpu_name}") }, HISTORY));
        });
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            // Gauges.
            let gw = 118.;
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 120.), egui::Sense::hover());
            let p = ui.painter_at(r);
            let ram = m.ram_used as f32 / m.ram_total.max(1) as f32;
            let vram = m.vram_used.zip(m.vram_total).map(|(u, t)| u / t.max(1.));
            let temp = |t: Option<f32>| t.map_or(("n/a".to_string(), 0.), |t| (format!("{t:.0}°C"), (t - 30.) / 70.));
            let (ct, cf) = temp(m.cpu_temp);
            let (gt, gf) = temp(m.gpu_temp);
            let items: [(f32, String, &str); 6] = [
                (m.cpu / 100., format!("{:.0}%", m.cpu), "CPU"),
                (cf, ct, "CPU temp"),
                (m.gpu.unwrap_or(0.) / 100., m.gpu.map_or("n/a".into(), |g| format!("{g:.0}%")), "GPU"),
                (gf, gt, "GPU temp"),
                (ram, format!("{:.1} GB", m.ram_used as f64 / 1e9), "RAM"),
                (vram.unwrap_or(0.), m.vram_used.map_or("n/a".into(), |u| format!("{:.1} GB", u / 1024.)), "VRAM"),
            ];
            for (k, (f, v, l)) in items.iter().enumerate() {
                let c = r.left_top() + egui::vec2(gw * 0.5 + gw * k as f32, 62.);
                if c.x + 50. < r.right() {
                    gauge(&p, c, 44., *f, heat(*f), v, l);
                }
            }
            // Per-core load bars.
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.), egui::Sense::hover());
            let p = ui.painter_at(r);
            let n = m.ncores.max(1);
            let bw = (r.width() / n as f32).min(24.);
            for k in 0..n {
                let f = m.cores[k] / 100.;
                let b = egui::Rect::from_min_size(egui::pos2(r.left() + k as f32 * bw, r.top()), egui::vec2(bw - 2., 30.));
                p.rect_filled(b, 2., Color32::from_gray(40));
                p.rect_filled(egui::Rect::from_min_max(egui::pos2(b.left(), b.bottom() - 30. * f), b.max), 2., heat(f));
            }
            ui.label(egui::RichText::new(format!("App memory {:.2} GB · system {:.1}/{:.1} GB{}", m.app_ram as f64 / 1e9, m.ram_used as f64 / 1e9, m.ram_total as f64 / 1e9, m.gpu_power.map_or(String::new(), |w| format!(" · GPU {w:.0} W")))).small().color(theme::MUTED));
            if m.cpu_temp.is_none() {
                theme::note(ui, "CPU temperature: Windows does not report it to normal apps on most machines (it needs a vendor tool or admin WMI access).");
            }
            if gpu_name.is_empty() {
                theme::note(ui, "GPU load and temperature come from nvidia-smi (NVIDIA drivers); not available on this machine.");
            }
            ui.add_space(4.);
            graph(ui, "Load %", &[("CPU", Color32::from_rgb(110, 170, 255), col(|p| p.m.cpu as f64)), ("GPU", Color32::from_rgb(110, 200, 130), col(|p| p.m.gpu.unwrap_or(0.) as f64))], Some(100.), "%");
            graph(ui, "Temperature", &[("CPU", Color32::from_rgb(235, 180, 70), col(|p| p.m.cpu_temp.unwrap_or(0.) as f64)), ("GPU", Color32::from_rgb(235, 95, 85), col(|p| p.m.gpu_temp.unwrap_or(0.) as f64))], Some(100.), "°C");
            graph(ui, "Calculation", &[("samples/s", Color32::from_rgb(200, 140, 255), col(|p| p.samples_s))], None, "");
            graph(ui, "Frames", &[("pixel frames/s", Color32::from_rgb(120, 205, 255), col(|p| p.frames_s)), ("UI fps", Color32::from_gray(170), col(|p| p.ui_fps))], None, "");
            graph(ui, "Render job", &[("frames/min", Color32::from_rgb(110, 200, 130), col(|p| p.job_fpm))], None, "");
            graph(ui, "Memory", &[("system GB", Color32::from_rgb(110, 170, 255), col(|p| p.m.ram_used as f64 / 1e9)), ("app GB", Color32::from_rgb(200, 140, 255), col(|p| p.m.app_ram as f64 / 1e9)), ("VRAM GB", Color32::from_rgb(110, 200, 130), col(|p| p.m.vram_used.unwrap_or(0.) as f64 / 1024.))], None, "");
            let total = PIXEL_SAMPLES.load(Ordering::Relaxed);
            let calc = CALC_MICROS.load(Ordering::Relaxed) as f64 / 1e6;
            theme::note(ui, format!("This session: {} pixel samples in {} frames, {calc:.1} s of calculation ({} samples/s while calculating)", short(total as f64), FRAMES.load(Ordering::Relaxed), short(total as f64 / calc.max(1e-6))));
        });
    });
    if close {
        app.panels[i].perf_view = false;
    }
}
