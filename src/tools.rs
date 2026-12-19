//! Research tools for dense (pixel-image) panels: a toolbar of measurement tools whose marks
//! are stored with the view at full precision, so they stay exact at any zoom depth.
//!
//! - Point: pins a parameter c and analyses it in the background with arbitrary precision
//!   (escape iteration or interior period, the atom-domain period, the nearest nucleus of that
//!   period and its minibrot size, and the point's distance from it).
//! - Ruler: a segment with its length (plane units and pixels), Δre, Δim and angle.
//! - Box: a region with width, height, area and the fraction of non-escaping samples inside,
//!   from the last finished frame (an estimate of the set's area within the box).
//! - Orbit: the orbit z₀ = 0, z₁ = c, … of a parameter, computed exactly and drawn.
//!
//! Marks are listed in the Measurements window, where they can be copied or exported as CSV.
use crate::big::{limbs_for_log10, Big};
use crate::{theme, App};
use eframe::egui::{self, Color32, Pos2, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Navigate,
    Point,
    Ruler,
    Box,
    Orbit,
    Ray,
    Contour,
    Dive,
}
const TOOLS: [(Tool, &str, &str); 7] = [
    (Tool::Navigate, "✋", "Navigate (N): drag to pan, wheel to zoom"),
    (Tool::Point, "📍", "Point (P): click to pin a parameter and analyse it: escape iteration or interior period, atom-domain period, nearest nucleus and minibrot size"),
    (Tool::Ruler, "📏", "Ruler (R): drag to measure length (plane units and pixels), Δre, Δim and angle"),
    (Tool::Box, "▣", "Box (B): drag a region: width, height, area and the fraction of the set inside it (area estimate)"),
    (Tool::Orbit, "🌀", "Orbit (O): click to draw the orbit 0 → c → c² + c → … of that parameter"),
    (Tool::Contour, "◎", "Equipotential (E): click outside the set to draw the whole curve of constant potential through that point, computed from the Böttcher map (Newton at every external angle), not from pixels: one ring of the exterior's exact polar grid. Closer to the set, the curve hugs it more tightly."),
    (Tool::Ray, "↯", "External ray (Y): click outside the set. Shows the point's exact external angle θ (Böttcher coordinate; binary = its address) and potential, and traces the ray of angle θ in toward the boundary. Rays of rational angle land on minibrot roots and Misiurewicz points."),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkKind {
    Point,
    Ruler,
    Box,
    Orbit,
    Ray,
    Contour,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub kind: MarkKind,
    /// First corner / point, as exact decimal coordinates.
    pub a: [String; 2],
    /// Second corner (ruler and box).
    #[serde(default)]
    pub b: Option<[String; 2]>,
    /// Measurement text (filled in when computed).
    #[serde(default)]
    pub info: String,
    /// Orbit points as offsets from `a`'s view centre are not stored; orbits are recomputed.
    #[serde(default)]
    pub note: String,
}

/// Per-panel tool state (not saved).
#[derive(Default)]
pub struct State {
    pub tool: Tool,
    pub dive: DiveUi,
    drag_from: Option<Pos2>,
    jobs: Vec<(usize, mpsc::Receiver<String>, Arc<AtomicBool>)>,
    /// Orbit points of mark k as offsets z − c in plane units (exact differences, stored in
    /// f64), so drawing needs no arbitrary-precision work per frame.
    orbits: Vec<(usize, Vec<[f64; 2]>)>,
    orbit_jobs: Vec<(usize, mpsc::Receiver<Vec<[String; 2]>>)>,
}

/// The Dive tool: zoom in by an exact factor (scientific notation), at once or animated.
pub struct DiveUi {
    /// Zoom factor as typed, e.g. "1e12".
    pub depth: String,
    pub zoom_out: bool,
    pub animate: bool,
    pub seconds: f64,
    /// Quick quality while diving (no antialiasing, small realtime preview), restored after.
    pub quick: bool,
    /// Dive towards this point (recentred first); None = the view centre.
    pub target: Option<[String; 2]>,
    pub running: Option<Dive>,
    pub error: String,
    /// Set by remote control: switch the toolbar to Dive.
    pub tool_select: bool,
    /// Build every frame first (in the background), then play it back, instead of zooming
    /// the live view.
    pub cache: bool,
    pub fps: usize,
    /// Build cached frames on the GPU (fast, but competes with the window and other apps for
    /// video memory; running out loses the GPU device and closes the app). Off = CPU.
    pub cache_gpu: bool,
    pub cached: Option<Cached>,
}
/// A pre-rendered dive: frames arrive from a background thread; playback and scrubbing show
/// them over the panel.
pub struct Cached {
    pub frames: Arc<std::sync::Mutex<Vec<egui::ColorImage>>>,
    pub total: usize,
    pub fps: usize,
    pub cancel: Arc<AtomicBool>,
    pub error: Arc<std::sync::Mutex<String>>,
    /// Playback position in frames, and whether it is playing.
    pub pos: f64,
    pub playing: bool,
    last: std::time::Instant,
    texture: Option<egui::TextureHandle>,
    shown: usize,
    /// The view at the end of the dive: (centre, log10 width).
    end: ([String; 2], f64),
    pub saved_to: String,
    autoplayed: bool,
    /// Iteration cap each built frame used (auto iterations), applied by "Keep this frame".
    iterations: Arc<std::sync::Mutex<Vec<usize>>>,
    /// log10 width of frame 0 and the decades zoomed by the last frame.
    l0: f64,
    decades: f64,
}
impl Cached {
    pub fn built(&self) -> usize {
        self.frames.lock().unwrap().len()
    }
}
impl Drop for Cached {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
/// Memory budget for cached dive frames.
const CACHE_BYTES: usize = 3 << 30;
fn start_cache(app: &mut App, i: usize, d: f64, seconds: f64, quick: bool, target: Option<[String; 2]>) {
    let view = &app.experiment.views[i];
    let mut cfg = view.detail.clone();
    if let Some(c) = target {
        cfg.center = c;
    }
    cfg.gpu &= app.panels[i].tools.dive.cache_gpu;
    // Preserve the live view's established cap. At deep locations a lower cap can
    // leave every pixel unresolved, with no escaped sample to trigger auto_cap.
    let fps = app.panels[i].tools.dive.fps.clamp(1, 120);
    let total = ((seconds * fps as f64).round() as usize).max(2);
    let canvas = app.panels[i].canvas;
    let size = if quick { [(canvas[0] / 2).max(32), (canvas[1] / 2).max(32)] } else { [canvas[0].max(32), canvas[1].max(32)] };
    let samples = if quick { 1 } else { cfg.supersample.max(1) };
    if total * size[0] * size[1] * 4 > CACHE_BYTES {
        app.panels[i].tools.dive.error = format!("{total} frames at {}×{} need {:.1} GB; use fewer seconds, a lower fps or Quick", size[0], size[1], (total * size[0] * size[1] * 4) as f64 / 1e9);
        return;
    }
    let (source, julia) = (view.settings.source, view.settings.c);
    let l0 = cfg.log10_span();
    let end = (cfg.center.clone(), l0 - d);
    let frames = Arc::new(std::sync::Mutex::new(Vec::with_capacity(total)));
    let cancel = Arc::new(AtomicBool::new(false));
    let error = Arc::new(std::sync::Mutex::new(String::new()));
    let reached = Arc::new(std::sync::Mutex::new(Vec::with_capacity(total)));
    let (out, stop, err, cap) = (frames.clone(), cancel.clone(), error.clone(), reached.clone());
    std::thread::spawn(move || {
        let mut render_cache = crate::detail::ReferenceCache::new(l0.min(l0-d));
        for k in 0..total {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            // Constant zoom speed: log width falls linearly with time.
            cfg.set_log10_span(l0 - d * k as f64 / (total - 1) as f64);
            let image = loop {
                match crate::detail::render_reusing(crate::detail::request(&cfg, size, source, julia, samples), &stop, &std::sync::atomic::AtomicUsize::new(0), &mut render_cache) {
                    Ok(f) => {
                        // Auto iterations: raise the cap while detail is being cut off, and keep
                        // it for later (deeper) frames.
                        if cfg.auto_iterations {
                            if let Some(cap) = crate::detail::auto_cap(&f) {
                                cfg.iterations = cap;
                                continue;
                            }
                        }
                        break f.image;
                    }
                    Err(e) => {
                        *err.lock().unwrap() = e;
                        return;
                    }
                }
            };
            cap.lock().unwrap().push(cfg.iterations);
            out.lock().unwrap().push(image);
        }
    });
    app.panels[i].tools.dive.cached = Some(Cached { frames, total, fps, cancel, error, pos: 0., playing: false, last: std::time::Instant::now(), texture: None, shown: usize::MAX, end, saved_to: String::new(), autoplayed: false, iterations: reached, l0, decades: d });
}
/// Draw (and advance) a cached dive over the panel.
fn show_cached(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, rect: egui::Rect, i: usize) {
    let Some(c) = &mut app.panels[i].tools.dive.cached else { return };
    let built = c.built();
    if built == 0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    // Play automatically once the last frame is built.
    if built == c.total && !c.autoplayed {
        c.autoplayed = true;
        c.playing = true;
        c.pos = 0.;
    }
    if c.playing {
        c.pos += c.last.elapsed().as_secs_f64().min(0.1) * c.fps as f64;
        if c.pos >= (c.total - 1) as f64 {
            c.pos = (c.total - 1) as f64;
            c.playing = false;
        }
        ctx.request_repaint();
    } else if built < c.total {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    c.last = std::time::Instant::now();
    // While frames are still being built, play no further than the last finished one.
    let k = (c.pos.round() as usize).min(built - 1);
    if k != c.shown {
        let img = c.frames.lock().unwrap()[k].clone();
        match &mut c.texture {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => c.texture = Some(ctx.load_texture(format!("dive-{i}"), img, egui::TextureOptions::LINEAR)),
        }
        c.shown = k;
    }
    if let Some(t) = &c.texture {
        let fit = crate::detail_ui::fit_width(rect, t.size());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0., Color32::BLACK);
        painter.image(t.id(), fit, egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), Color32::WHITE);
        // Say plainly that this is a recording, not the live view.
        let label = format!("PRE-RENDERED DIVE · frame {}/{}{}  ·  ✕ in the Dive box returns to the live view", k + 1, c.total, if built < c.total { format!(" · building {built}/{}", c.total) } else { String::new() });
        let at = rect.center_bottom() - Vec2::new(0., 34.);
        let galley = painter.layout_no_wrap(label, egui::FontId::proportional(12.), Color32::WHITE);
        let bg = egui::Rect::from_center_size(at, galley.size() + Vec2::new(16., 8.));
        painter.rect_filled(bg, 4., Color32::from_black_alpha(190));
        painter.galley(bg.min + Vec2::new(8., 4.), galley, Color32::WHITE);
    }
}
/// Write a cached dive's frames as PNGs (and an MP4 when ffmpeg is available).
pub(crate) fn save_cached(app: &mut App, i: usize) -> Result<String, String> {
    let c = app.panels[i].tools.dive.cached.as_mut().ok_or("no cached dive")?;
    let frames = c.frames.lock().unwrap().clone();
    if frames.len() < c.total {
        return Err("the dive is still being built".into());
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let dir = crate::root().join(format!("dive-panel{}-{stamp}", i + 1));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for (k, f) in frames.iter().enumerate() {
        let bytes: Vec<u8> = f.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        image::save_buffer(dir.join(format!("frame-{k:05}.png")), &bytes, f.size[0] as u32, f.size[1] as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())?;
    }
    let mp4 = dir.join("dive.mp4");
    let [w, h] = frames[0].size;
    let ok = crate::console::quiet_command("ffmpeg")
        .args(["-y", "-loglevel", "error", "-framerate", &c.fps.to_string(), "-i"])
        .arg(dir.join("frame-%05d.png"))
        .args(["-vf", &format!("scale={}:{}", w / 2 * 2, h / 2 * 2), "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "16"])
        .arg(&mp4)
        .status()
        .is_ok_and(|s| s.success());
    c.saved_to = if ok { mp4.display().to_string() } else { dir.display().to_string() };
    Ok(c.saved_to.clone())
}
/// Put the panel at the cached dive's end view.
/// Move the live panel to the frame being shown (its depth and the iterations it was built
/// with) and leave the recording. Works while frames are still being built.
pub(crate) fn keep_cached_end(app: &mut App, i: usize) -> Result<(), String> {
    let Some(c) = &app.panels[i].tools.dive.cached else { return Err("no cached dive".into()) };
    let built = c.built();
    if built == 0 {
        return Err("no frame is built yet".into());
    }
    let k = (c.pos.round() as usize).min(built - 1);
    if let Some(c) = app.panels[i].tools.dive.cached.take() {
        let det = &mut app.experiment.views[i].detail;
        det.center = c.end.0.clone();
        det.set_log10_span(c.l0 - c.decades * k as f64 / (c.total - 1) as f64);
        if let Some(&n) = c.iterations.lock().unwrap().get(k) {
            det.iterations = n;
        }
        app.panels[i].detail.force = true;
    }
    Ok(())
}
impl Default for DiveUi {
    fn default() -> Self {
        Self { depth: "1e6".into(), zoom_out: false, animate: true, seconds: 8., quick: true, target: None, running: None, error: String::new(), tool_select: false, cache: false, fps: 30, cache_gpu: false, cached: None }
    }
}
pub struct Dive {
    /// Decades still to zoom and the rate (decades per second).
    pub remaining: f64,
    rate: f64,
    last: std::time::Instant,
    /// Editor quality to restore: (supersample, adaptive AA, realtime, preview width).
    saved: Option<(usize, bool, bool, usize)>,
}
/// Parse a zoom factor such as "1e12", "2.5e300", "1e-3", "10^50" or "1000" into decades (log10).
pub fn dive_decades(s: &str) -> Result<f64, String> {
    let s = s.trim().replace(['×', ' '], "").to_lowercase().replace("x10^", "e").replace("*10^", "e").replace("10^", "1e");
    let (m, e) = match s.split_once('e') {
        Some((m, e)) => (
            if m.is_empty() { 1. } else { m.parse::<f64>().map_err(|_| "the number before e is not valid".to_string())? },
            e.parse::<f64>().map_err(|_| "the exponent is not a number".to_string())?,
        ),
        None => (s.parse::<f64>().map_err(|_| "type a factor like 1e12".to_string())?, 0.),
    };
    if !(m > 0.) || !m.is_finite() {
        return Err("the factor must be positive".into());
    }
    let d = m.log10() + e;
    if d.abs() < 1e-9 {
        return Err("a factor of 1 does not move".into());
    }
    Ok(d)
}
fn directed_dive_decades(s: &str, zoom_out: bool) -> Result<f64, String> {
    dive_decades(s).map(|d| if zoom_out { -d.abs() } else { d })
}
fn restore(det: &mut crate::detail::Config, saved: Option<(usize, bool, bool, usize)>) {
    if let Some((ss, aa, rt, pw)) = saved {
        (det.supersample, det.adaptive_aa, det.realtime, det.preview_width) = (ss, aa, rt, pw);
    }
}
/// Start (or perform) a dive on panel `i` with the panel's Dive settings.
pub(crate) fn start_dive(app: &mut App, i: usize) {
    let st = &mut app.panels[i].tools.dive;
    let d = match directed_dive_decades(&st.depth, st.zoom_out) {
        Ok(d) => d,
        Err(e) => {
            st.error = e;
            return;
        }
    };
    st.error.clear();
    // Any new dive replaces the previous pre-rendered one (which would otherwise keep
    // drawing over the live view).
    st.cached = None;
    let (animate, seconds, quick, target, cache) = (st.animate, st.seconds.max(0.2), st.quick, st.target.take(), st.cache);
    stop_dive(app,i);
    if animate && cache {
        start_cache(app, i, d, seconds, quick, target);
        return;
    }
    let det = &mut app.experiment.views[i].detail;
    if let Some(c) = target {
        det.center = c;
    }
    if !animate {
        det.set_log10_span(det.log10_span() - d);
        app.panels[i].detail.force = true;
        return;
    }
    let saved = quick.then(|| {
        let s = (det.supersample, det.adaptive_aa, det.realtime, det.preview_width);
        det.supersample = 1;
        det.adaptive_aa = false;
        det.realtime = true;
        det.preview_width = det.preview_width.min(480);
        s
    });
    let deepest = det.log10_span().min(det.log10_span()-d);
    app.panels[i].detail.dive_cache = Some(Arc::new(std::sync::Mutex::new(crate::detail::ReferenceCache::new(deepest))));
    app.panels[i].tools.dive.running = Some(Dive { remaining: d, rate: d / seconds, last: std::time::Instant::now(), saved });
}
/// Advance a running animated dive (zooming about the centre), restoring quality at the end.
fn step_dive(app: &mut App, i: usize, ctx: &egui::Context) {
    let Some(dv) = &mut app.panels[i].tools.dive.running else { return };
    let dt = dv.last.elapsed().as_secs_f64().min(0.1);
    dv.last = std::time::Instant::now();
    let step = if dv.remaining > 0. { (dv.rate * dt).min(dv.remaining) } else { (dv.rate * dt).max(dv.remaining) };
    dv.remaining -= step;
    let done = dv.remaining.abs() < 1e-9;
    let saved = dv.saved;
    let det = &mut app.experiment.views[i].detail;
    let _ = det.zoom(10f64.powf(-step), [0., 0.]);
    if done {
        restore(det, saved);
        app.panels[i].tools.dive.running = None;
        app.panels[i].detail.dive_cache = None;
        app.panels[i].detail.force = true;
    }
    ctx.request_repaint();
}
/// Stop a running dive where it is (quality restored).
pub(crate) fn stop_dive(app: &mut App, i: usize) {
    app.panels[i].detail.dive_cache = None;
    if let Some(dv) = app.panels[i].tools.dive.running.take() {
        restore(&mut app.experiment.views[i].detail, dv.saved);
        app.panels[i].detail.force = true;
    }
}
/// The Dive pop-up beside the toolbar.
fn dive_popup(app: &mut App, ui: &mut egui::Ui, rect: egui::Rect, i: usize) {
    let at = rect.left_top() + Vec2::new(52., 44.);
    let mut go = false;
    let mut stop = false;
    let mut save = false;
    let mut keep = false;
    egui::Area::new(egui::Id::new(("dive", i))).fixed_pos(at).order(egui::Order::Foreground).constrain_to(rect).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_width(280.);
            ui.label(egui::RichText::new("Dive").strong());
            let l = app.experiment.views[i].detail.log10_span();
            let st = &mut app.panels[i].tools.dive;
            ui.horizontal(|ui| {
                ui.label(if st.zoom_out { "Zoom out by ×" } else { "Zoom in by ×" });
                ui.add(egui::TextEdit::singleline(&mut st.depth).desired_width(90.).font(egui::TextStyle::Monospace))
                    .on_hover_text("Scientific notation: 1e12 = a million million times closer; 2.5e300; 1e-3 zooms out");
            });
            ui.horizontal_wrapped(|ui| {
                for q in ["1e3", "1e6", "1e12", "1e50", "1e100", "1e300"] {
                    if ui.selectable_label(st.depth == q, q).clicked() {
                        st.depth = q.into();
                    }
                }
            });
            ui.checkbox(&mut st.zoom_out, "Zoom out").on_hover_text("Zoom away from the centre or picked point by the selected factor");
            match directed_dive_decades(&st.depth, st.zoom_out) {
                Ok(d) => theme::note(ui, format!("View width {} → {}", sci(l), sci(l - d))),
                Err(e) => theme::warn(ui, e),
            }
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Towards").color(theme::MUTED));
                if st.target.is_some() {
                    ui.label("the clicked point");
                    if ui.small_button("✕").on_hover_text("Use the view centre instead").clicked() {
                        st.target = None;
                    }
                } else {
                    ui.label("the view centre");
                    theme::note(ui, "(click the image to pick a point)");
                }
            });
            ui.horizontal(|ui| {
                theme::segmented(ui, &mut st.animate, &[(false, "Jump", "Go straight to the new depth"), (true, "Animate", "Zoom smoothly over the time set here")]);
                ui.add_enabled(st.animate, egui::DragValue::new(&mut st.seconds).range(0.5..=600.).speed(0.2).suffix(" s"));
            });
            ui.add_enabled_ui(st.animate, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut st.cache, "Build frames first, then play").on_hover_text("Render every frame in the background, then play it back smoothly at full speed and scrub it with the slider (and save it as frames / MP4). Off = zoom the live view in real time.");
                    if st.cache {
                        ui.add(egui::DragValue::new(&mut st.fps).range(1..=120).suffix(" fps"));
                        ui.checkbox(&mut st.cache_gpu, "GPU").on_hover_text("Build the frames on the GPU: much faster, but it needs free video memory. If other programs (Blender, game engines) fill it, the GPU device can be lost and the app closes. Off = CPU, slower but safe.");
                    }
                });
                theme::segmented(ui, &mut st.quick, &[
                    (false, "Editor quality", "Keep the panel's current quality settings while diving (smoother result, slower)"),
                    (true, "Quick while diving", "No antialiasing and a small realtime preview during the dive; your settings come back when it ends"),
                ]);
            });
            if !st.error.is_empty() {
                theme::warn(ui, st.error.clone());
            }
            let mut discard = false;
            if let Some(c) = &mut st.cached {
                ui.separator();
                let built = c.built();
                let err = c.error.lock().unwrap().clone();
                if !err.is_empty() {
                    theme::warn(ui, err);
                } else if built < c.total {
                    ui.add(egui::ProgressBar::new(built as f32 / c.total as f32).text(format!("building {built}/{} frames", c.total)));
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(built > 0, egui::Button::new(if c.playing { "⏸" } else { "⏵" })).on_hover_text("Play / pause").clicked() {
                        if !c.playing && c.pos >= (c.total - 1) as f64 {
                            c.pos = 0.;
                        }
                        c.playing = !c.playing;
                    }
                    let mut f = c.pos.round() as usize;
                    if ui.add(egui::Slider::new(&mut f, 0..=c.total - 1).text(format!("/ {}", c.total - 1))).changed() {
                        c.pos = f as f64;
                        c.playing = false;
                    }
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(built == c.total, theme::action("⮋ Save frames + MP4")).clicked() {
                        save = true;
                    }
                    if ui.add_enabled(built > 0, egui::Button::new("Keep this frame")).on_hover_text("Leave the recording and put the live panel at the frame shown now (scrub to choose), with the iterations that frame needed").clicked() {
                        keep = true;
                    }
                    if ui.button("✕").on_hover_text("Discard the cached dive").clicked() {
                        discard = true;
                    }
                });
                if !c.saved_to.is_empty() {
                    theme::note(ui, format!("Saved: {}", c.saved_to));
                }
            }
            if discard {
                st.cached = None;
            }
            let running = st.running.as_ref().map(|d| d.remaining);
            let det = &mut app.experiment.views[i].detail;
            ui.checkbox(&mut det.auto_iterations, "Raise iterations as it goes deeper")
                .on_hover_text("Deeper views need more iterations; with this off, deep dives can turn into solid areas");
            ui.horizontal(|ui| {
                if let Some(left) = running {
                    ui.spinner();
                    ui.label(format!("{left:.1} decades to go"));
                    if ui.button("⏹ Stop").clicked() {
                        stop = true;
                    }
                } else if ui.add(theme::action("⏵ Apply")).clicked() {
                    go = true;
                }
            });
        });
    });
    if save {
        if let Err(e) = save_cached(app, i) {
            app.panels[i].tools.dive.error = e;
        }
    }
    if keep {
        if let Err(e) = keep_cached_end(app, i) {
            app.panels[i].tools.dive.error = e;
        }
    }
    if go {
        start_dive(app, i);
    }
    if stop {
        stop_dive(app, i);
    }
}
/// Screen ↔ plane mapping for a view: centre (exact), log10 of the width, panel rect.
pub struct Map {
    center: [Big; 2],
    log10_span: f64,
    rect: egui::Rect,
    n: usize,
}
impl Map {
    pub fn new(center: &[String; 2], log10_span: f64, rect: egui::Rect) -> Option<Self> {
        let n = limbs_for_log10(log10_span - 12.);
        Some(Self { center: [Big::parse(&center[0], n).ok()?, Big::parse(&center[1], n).ok()?], log10_span, rect, n })
    }
    fn digits(&self) -> usize {
        crate::big::digits_for_log10(self.log10_span - 4.)
    }
    /// Offsets in view widths (x right, y up) → exact coordinates.
    pub fn plane(&self, u: f64, v: f64) -> [String; 2] {
        let lf = self.log10_span.floor();
        let frac = 10f64.powf(self.log10_span - lf);
        let off = |t: f64| Big::from_f64(t * frac, self.n).mul_pow10(lf as i64, self.n);
        [self.center[0].add(&off(u), self.n).decimal(self.digits()), self.center[1].add(&off(v), self.n).decimal(self.digits())]
    }
    pub fn screen_to_plane(&self, p: Pos2) -> [String; 2] {
        let (u, v) = self.offset_of(p);
        self.plane(u, v)
    }
    fn offset_of(&self, p: Pos2) -> (f64, f64) {
        let w = self.rect.width() as f64;
        (((p.x - self.rect.left()) as f64) / w - 0.5, (self.rect.center().y - p.y) as f64 / w)
    }
    /// Offset of an exact coordinate from the centre, in view widths.
    pub fn offset(&self, c: &[String; 2]) -> Option<(f64, f64)> {
        let to = |s: &str, k: usize| -> Option<f64> {
            let d = Big::parse(s, self.n).ok()?.sub(&self.center[k], self.n);
            let (m, e) = d.to_floatexp();
            if m == 0. {
                return Some(0.);
            }
            // m·2^e / 10^log10_span, without overflow.
            let l2 = e as f64 - self.log10_span * std::f64::consts::LOG2_10;
            Some(if l2 > 60. { m.signum() * 1e18 } else if l2 < -1000. { 0. } else { m * l2.exp2() })
        };
        Some((to(&c[0], 0)?, to(&c[1], 1)?))
    }
    pub fn to_screen(&self, c: &[String; 2]) -> Option<Pos2> {
        let (u, v) = self.offset(c)?;
        let w = self.rect.width() as f64;
        Some(Pos2::new(self.rect.left() + ((u + 0.5) * w) as f32, self.rect.center().y - (v * w) as f32))
    }
}

/// "3.162e-250" from log10.
pub fn sci(l: f64) -> String {
    if !l.is_finite() {
        return "0".into();
    }
    let e = l.floor();
    if (-3. ..4.).contains(&e) {
        return format!("{:.6}", 10f64.powf(l));
    }
    format!("{:.4}e{}", 10f64.powf(l - e), e as i64)
}
/// Shortened coordinate for labels: enough digits to tell points apart at this depth.
fn short(s: &str, log10_span: f64) -> String {
    let keep = ((-log10_span).max(0.) as usize + 6).min(40);
    let dot = s.find('.').unwrap_or(s.len());
    if s.len() > dot + keep + 1 { format!("{}…", &s[..dot + keep + 1]) } else { s.to_string() }
}

fn measure_ruler(map: &Map, a: &[String; 2], b: &[String; 2]) -> String {
    let (Some(pa), Some(pb)) = (map.offset(a), map.offset(b)) else { return String::new() };
    let (du, dv) = (pb.0 - pa.0, pb.1 - pa.1);
    let len = du.hypot(dv);
    let l = |x: f64| if x == 0. { f64::NEG_INFINITY } else { x.abs().log10() + map.log10_span };
    let sign = |x: f64| if x < 0. { "−" } else { "" };
    format!(
        "length {}  ({:.1} px)\nΔre {}{}   Δim {}{}\nangle {:.2}°",
        sci(l(len)),
        len * map.rect.width() as f64,
        sign(du),
        sci(l(du)),
        sign(dv),
        sci(l(dv)),
        dv.atan2(du).to_degrees()
    )
}
fn measure_box(map: &Map, a: &[String; 2], b: &[String; 2], frac: Option<(f64, usize)>) -> String {
    let (Some(pa), Some(pb)) = (map.offset(a), map.offset(b)) else { return String::new() };
    let (w, h) = ((pb.0 - pa.0).abs(), (pb.1 - pa.1).abs());
    let lw = w.log10() + map.log10_span;
    let lh = h.log10() + map.log10_span;
    let mut s = format!("width {}   height {}\narea {}", sci(lw), sci(lh), sci(lw + lh));
    if let Some((f, n)) = frac {
        // Binomial standard error of the sampled fraction (pixel-sampling noise only).
        let se = (f * (1. - f) / n.max(1) as f64).sqrt();
        s += &format!("\nnot escaping: {:.3}% ± {:.3}% of {n} samples\nset area in box ≈ {}", f * 100., se * 100., if f > 0. { sci(lw + lh + f.log10()) } else { "0".into() });
    }
    s
}

/// Background analysis of a parameter c (exact arithmetic).
pub fn analyse(c: &[String; 2], log10_span: f64, iterations: usize, cancel: &AtomicBool) -> String {
    let n = limbs_for_log10(log10_span - 12.);
    let (Ok(cr), Ok(ci)) = (Big::parse(&c[0], n), Big::parse(&c[1], n)) else { return "invalid coordinate".into() };
    let (mut zr, mut zi) = (Big::zero(), Big::zero());
    let (mut best, mut period, mut escaped) = (f64::INFINITY, 1usize, None);
    let mut z_abs = 0.;
    // Tail of the orbit (f64), to find an attracting cycle if the orbit stays bounded.
    let mut tail: std::collections::VecDeque<num_complex::Complex64> = std::collections::VecDeque::with_capacity(4097);
    for k in 1..=iterations.min(2_000_000) {
        if k % 4096 == 0 && cancel.load(Ordering::Relaxed) {
            return "cancelled".into();
        }
        let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
        let ri = zr.mul(&zi, n);
        zr = sq.add(&cr, n);
        zi = ri.add(&ri, n).add(&ci, n);
        let m = zr.to_f64().hypot(zi.to_f64());
        if tail.len() == 4096 {
            tail.pop_front();
        }
        tail.push_back(num_complex::Complex64::new(zr.to_f64(), zi.to_f64()));
        if m > 2. {
            escaped = Some(k);
            z_abs = m;
            break;
        }
        // Atom domain: the first clearly smaller |z| (an interior orbit repeats its minimum at
        // multiples of the period, so a later near-equal return must not win).
        if m < best * (1. - 1e-6) {
            best = m;
            period = k;
        }
    }
    let mut out = match escaped {
        Some(k) => {
            // Continue a few steps for a smooth (fractional) escape count.
            format!("escapes at iteration {k} (|z| = {z_abs:.3})")
        }
        None => format!("bounded for {} iterations (interior or needs more)", iterations.min(2_000_000)),
    };
    if escaped.is_some() {
        out += &format!("\natom-domain period {period} (smallest |z| before escape)");
    } else {
        // Attracting cycle: smallest q with the tail repeating; multiplier λ = Π 2zⱼ over it.
        let z: Vec<_> = tail.iter().copied().collect();
        let n = z.len();
        let close = |a: num_complex::Complex64, b: num_complex::Complex64| (a - b).norm() <= 1e-9 * a.norm().max(b.norm()).max(1e-300);
        if let Some(q) = (1..=n / 3).find(|&q| (1..=3).all(|j| close(z[n - j], z[n - j - q]))) {
            let lambda: num_complex::Complex64 = z[n - q..].iter().map(|w| 2. * w).product();
            out += &format!("\nattracting cycle: period {q}, |λ| = {:.4e}, arg λ/2π = {:.4}", lambda.norm(), lambda.arg() / std::f64::consts::TAU);
            period = q;
        } else {
            out += "\nno converged cycle yet (near the boundary, or raise iterations)";
        }
    }
    match crate::discover::deep_nucleus_log10(c, log10_span, 0, period, cancel) {
        Ok((nuc, p, size_l)) => {
            let map_n = limbs_for_log10(size_l - 12.);
            let dist = (|| -> Option<f64> {
                let dr = Big::parse(&nuc[0], map_n).ok()?.sub(&Big::parse(&c[0], map_n).ok()?, map_n);
                let di = Big::parse(&nuc[1], map_n).ok()?.sub(&Big::parse(&c[1], map_n).ok()?, map_n);
                let (mr, er) = dr.to_floatexp();
                let (mi, ei) = di.to_floatexp();
                let e = er.max(ei);
                let h = (mr * ((er - e) as f64).exp2()).hypot(mi * ((ei - e) as f64).exp2());
                Some(if h == 0. { f64::NEG_INFINITY } else { h.log10() + e as f64 * std::f64::consts::LOG10_2 })
            })();
            out += &format!("\nnucleus (period {p}): size {}", sci(size_l));
            if let Some(d) = dist {
                out += &format!(", distance {} = {:.3} sizes", sci(d), 10f64.powf(d - size_l));
            }
            out += &format!("\n  re {}\n  im {}", short(&nuc[0], size_l - 6.), short(&nuc[1], size_l - 6.));
        }
        Err(e) => out += &format!("\nnucleus: {e}"),
    }
    out
}
fn orbit_points(c: &[String; 2], log10_span: f64, count: usize) -> Vec<[String; 2]> {
    let n = limbs_for_log10(log10_span - 12.);
    let (Ok(cr), Ok(ci)) = (Big::parse(&c[0], n), Big::parse(&c[1], n)) else { return vec![] };
    let digits = crate::big::digits_for_log10(log10_span - 4.);
    let (mut zr, mut zi) = (Big::zero(), Big::zero());
    let mut out = vec![["0".to_string(), "0".to_string()]];
    for _ in 0..count {
        let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
        let ri = zr.mul(&zi, n);
        zr = sq.add(&cr, n);
        zi = ri.add(&ri, n).add(&ci, n);
        out.push([zr.decimal(digits), zi.decimal(digits)]);
        if zr.to_f64().hypot(zi.to_f64()) > 4. {
            break;
        }
    }
    out
}

/// External angle of c (in turns) by unwrapping arg zₙ back from escape, and its potential.
/// Returns None for points that do not escape.
pub fn external_angle(c: num_complex::Complex64) -> Option<(f64, f64)> {
    use num_complex::Complex64 as Cx;
    let er2 = 1e20f64; // large escape radius: zₙ ≈ Φ(c)^(2ⁿ)
    let mut z = Cx::new(0., 0.);
    let mut args = vec![];
    for _ in 0..4000 {
        z = z * z + c;
        args.push(z.arg() / std::f64::consts::TAU);
        if z.norm_sqr() > er2 {
            break;
        }
    }
    if z.norm_sqr() <= er2 {
        return None;
    }
    let n = args.len();
    // t = angle of Φ(c)^(2^(n-1)) = arg z_n; walk back halving, picking the half that agrees
    // with the observed arg z_k at each level.
    let mut t = args[n - 1].rem_euclid(1.);
    for k in (0..n - 1).rev() {
        let a = args[k].rem_euclid(1.);
        let (h0, h1) = (t / 2., t / 2. + 0.5);
        let dist = |x: f64| { let d = (x - a).rem_euclid(1.); d.min(1. - d) };
        t = if dist(h0) <= dist(h1) { h0 } else { h1 };
    }
    // zₙ ≈ Φ(c)^(2^(n−1)) (z₁ = c ≈ Φ(c) far out), so G = ln|zₙ| / 2^(n−1).
    let potential = z.norm().ln() / 2f64.powi(n as i32 - 1);
    Some((t, potential))
}
/// Trace the external ray of angle θ (turns) inward from radius ~2^16 (ray-in: Newton on
/// z_{k+1}(c) = r·e^{2πi·2^k θ} with radii shrinking by a 1/2^(1/s) power per step).
pub fn ray_in(theta: f64, steps: usize) -> Vec<[f64; 2]> {
    use num_complex::Complex64 as Cx;
    let (er, sharp) = (65536f64, 8usize);
    let mut c = Cx::from_polar(er, std::f64::consts::TAU * theta);
    let mut pts = vec![[c.re, c.im]];
    let (mut k, mut j, mut ang) = (0usize, 0usize, theta);
    for _ in 0..steps {
        j += 1;
        if j > sharp {
            j = 1;
            k += 1;
            ang = (ang * 2.).rem_euclid(1.);
        }
        let r = er.powf(0.5f64.powf(j as f64 / sharp as f64));
        let target = Cx::from_polar(r, std::f64::consts::TAU * ang);
        for _ in 0..32 {
            let (mut z, mut dz) = (Cx::new(0., 0.), Cx::new(0., 0.));
            for _ in 0..=k {
                dz = 2. * z * dz + 1.;
                z = z * z + c;
            }
            let next = c - (z - target) / dz;
            if !next.re.is_finite() {
                return pts;
            }
            let done = (next - c).norm() < 1e-14 * next.norm().max(1e-300);
            c = next;
            if done {
                break;
            }
        }
        pts.push([c.re, c.im]);
        if k > 52 {
            break;
        }
    }
    pts
}
/// The equipotential curve |Φ(c)| = e^G through every external angle: for each θ, Newton on
/// z_n(c) = R·e^{2πi·2ⁿθ} with R = e^{G·2ⁿ} (n chosen so R ≳ 1e3, where Φ ≈ z_n^(1/2ⁿ)
/// holds very accurately), continued from the previous angle's solution.
pub fn equipotential(potential: f64, theta0: f64, c0: num_complex::Complex64, samples: usize) -> Vec<[f64; 2]> {
    use num_complex::Complex64 as Cx;
    let n = ((1e3f64.ln() / potential.max(1e-300)).log2().ceil().max(0.)) as i32;
    if n > 60 {
        return vec![];
    }
    let r = (potential * 2f64.powi(n)).exp();
    let mut c = c0;
    let mut pts = Vec::with_capacity(samples + 1);
    for s in 0..=samples {
        let theta = theta0 + s as f64 / samples as f64;
        let target = Cx::from_polar(r, std::f64::consts::TAU * (theta * 2f64.powi(n)).rem_euclid(1.));
        for _ in 0..40 {
            let (mut z, mut dz) = (Cx::new(0., 0.), Cx::new(0., 0.));
            for _ in 0..=n {
                dz = 2. * z * dz + 1.;
                z = z * z + c;
            }
            let step = (z - target) / dz;
            if !step.re.is_finite() {
                return pts;
            }
            c -= step;
            if step.norm() < 1e-15 * c.norm().max(1e-300) {
                break;
            }
        }
        pts.push([c.re, c.im]);
    }
    pts
}
fn equipotential_mark(c: &[String; 2]) -> (String, Vec<[f64; 2]>) {
    let (Ok(x), Ok(y)) = (c[0].parse::<f64>(), c[1].parse::<f64>()) else { return ("invalid point".into(), vec![]) };
    let cc = num_complex::Complex64::new(x, y);
    let Some((theta, pot)) = external_angle(cc) else { return ("inside the set (no potential); try a point outside".into(), vec![]) };
    // Finer sampling closer to the set, where the curve wiggles more.
    let samples = ((4000. / pot.max(1e-6).sqrt()) as usize).clamp(720, 20000);
    let pts = equipotential(pot, theta, cc, samples);
    let rel = pts.iter().map(|p| [p[0] - x, p[1] - y]).collect();
    (format!("equipotential G = {pot:.4e} ({samples} angles)\nthe ring |Φ(c)| = e^G of the Böttcher grid, solved at every angle"), rel)
}
/// For the Ray tool: angle, binary expansion, potential, and the ray as offsets from c.
fn external_ray(c: &[String; 2]) -> (String, Vec<[f64; 2]>) {
    let (Ok(x), Ok(y)) = (c[0].parse::<f64>(), c[1].parse::<f64>()) else { return ("invalid point".into(), vec![]) };
    let cc = num_complex::Complex64::new(x, y);
    let Some((theta, pot)) = external_angle(cc) else { return ("inside the set (no external ray); try a point outside".into(), vec![]) };
    let mut bits = String::new();
    let mut t = theta;
    for _ in 0..40 {
        t *= 2.;
        bits.push(if t >= 1. { '1' } else { '0' });
        t = t.rem_euclid(1.);
    }
    let pts = ray_in(theta, 3000);
    let rel: Vec<[f64; 2]> = pts.iter().map(|p| [p[0] - x, p[1] - y]).collect();
    let land = pts.last().copied().unwrap_or([x, y]);
    (format!("θ = {theta:.10} turns  (binary .{bits}…)\npotential G = {pot:.3e}\nray traced {} steps, ends near {:.6} {:+.6}i", pts.len(), land[0], land[1]), rel)
}
/// Fraction of non-escaping samples of the retained field inside a screen box.
fn box_fraction(app: &App, i: usize, map: &Map, a: &[String; 2], b: &[String; 2]) -> Option<(f64, usize)> {
    let state = &app.panels[i].detail;
    let field = state.field.as_ref()?;
    let req = state.last.as_ref()?;
    let fmap = Map::new(&req.config.center, req.config.log10_span(), egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(field.size[0] as f32, field.size[1] as f32)))?;
    let _ = map;
    let (pa, pb) = (fmap.to_screen(a)?, fmap.to_screen(b)?);
    let (x0, x1) = (pa.x.min(pb.x).max(0.) as usize, (pa.x.max(pb.x).ceil() as usize).min(field.size[0]));
    let (y0, y1) = (pa.y.min(pb.y).max(0.) as usize, (pa.y.max(pb.y).ceil() as usize).min(field.size[1]));
    let per = field.samples.max(1);
    let (mut inside, mut total) = (0usize, 0usize);
    for y in y0..y1 {
        for x in x0..x1 {
            for s in &field.data[(y * field.size[0] + x) * per..(y * field.size[0] + x + 1) * per] {
                total += 1;
                inside += s.value.is_nan() as usize;
            }
        }
    }
    (total > 0).then(|| (inside as f64 / total as f64, total))
}

fn view_map(app: &App, i: usize, rect: egui::Rect) -> Option<Map> {
    let d = &app.experiment.views[i].detail;
    Map::new(&d.center, d.log10_span(), rect)
}

/// Toolbar, input handling and drawing for panel `i`. Returns true when a tool other than
/// Navigate is active (the caller then disables drag-panning).
pub fn panel(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, response: &egui::Response, rect: egui::Rect, i: usize) {
    let Some(map) = view_map(app, i, rect) else { return };
    poll(app, i, ctx);
    let tool = app.panels[i].tools.tool;
    // Input.
    if tool != Tool::Navigate && response.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let pointer = ctx.input(|s| s.pointer.interact_pos());
    step_dive(app, i, ctx);
    match tool {
        Tool::Navigate => {}
        Tool::Dive => {
            if response.clicked() && app.panels[i].tools.dive.running.is_none() {
                if let Some(p) = pointer {
                    app.panels[i].tools.dive.target = Some(map.screen_to_plane(p));
                }
            }
            if let Some(p) = app.panels[i].tools.dive.target.as_ref().and_then(|c| map.to_screen(c)) {
                let painter = ui.painter_at(rect);
                let s = Stroke::new(1.5, Color32::from_rgb(90, 200, 255));
                painter.circle_stroke(p, 9., s);
                painter.line_segment([p - Vec2::X * 14., p + Vec2::X * 14.], s);
                painter.line_segment([p - Vec2::Y * 14., p + Vec2::Y * 14.], s);
            }
            show_cached(app, ui, ctx, rect, i);
            dive_popup(app, ui, rect, i);
        }
        Tool::Point | Tool::Orbit | Tool::Ray | Tool::Contour => {
            if response.clicked() {
                if let Some(p) = pointer {
                    let a = map.screen_to_plane(p);
                    let kind = match tool { Tool::Point => MarkKind::Point, Tool::Orbit => MarkKind::Orbit, Tool::Contour => MarkKind::Contour, _ => MarkKind::Ray };
                    add_mark(app, i, Mark { kind, a, b: None, info: "computing…".into(), note: String::new() });
                }
            }
        }
        Tool::Ruler | Tool::Box => {
            if response.drag_started() {
                app.panels[i].tools.drag_from = pointer;
            }
            if response.drag_stopped() {
                if let (Some(from), Some(to)) = (app.panels[i].tools.drag_from.take(), pointer) {
                    if from.distance(to) > 3. {
                        let (a, b) = (map.screen_to_plane(from), map.screen_to_plane(to));
                        let kind = if tool == Tool::Ruler { MarkKind::Ruler } else { MarkKind::Box };
                        add_mark(app, i, Mark { kind, a, b: Some(b), info: String::new(), note: String::new() });
                    }
                }
            }
        }
    }
    paint(app, i, ui.painter_at(rect), &map, pointer);
    toolbar(app, ui, rect, i);
}

fn add_mark(app: &mut App, i: usize, mut m: Mark) {
    let v = &app.experiment.views[i];
    let l = v.detail.log10_span();
    let iterations = v.detail.iterations;
    let k = v.marks.len();
    match m.kind {
        MarkKind::Point => {
            let (tx, rx) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let (c, flag) = (m.a.clone(), cancel.clone());
            std::thread::spawn(move || {
                let _ = tx.send(analyse(&c, l, iterations, &flag));
            });
            app.panels[i].tools.jobs.push((k, rx, cancel));
        }
        MarkKind::Orbit | MarkKind::Ray | MarkKind::Contour => {
            let (tx, rx) = mpsc::channel();
            let c = m.a.clone();
            let ray = m.kind != MarkKind::Orbit;
            let contour = m.kind == MarkKind::Contour;
            let (itx, irx) = mpsc::channel();
            std::thread::spawn(move || {
                if ray {
                    let (info, pts) = if contour { equipotential_mark(&c) } else { external_ray(&c) };
                    let _ = itx.send(info);
                    // Same form as orbits (exact decimals); offsets are taken when they arrive.
                    let (x, y) = (c[0].parse::<f64>().unwrap_or(0.), c[1].parse::<f64>().unwrap_or(0.));
                    let _ = tx.send(pts.iter().map(|d| [format!("{:.17e}", x + d[0]), format!("{:.17e}", y + d[1])]).collect());
                } else {
                    let _ = tx.send(orbit_points(&c, l, 2000));
                }
            });
            if ray {
                let cancel = Arc::new(AtomicBool::new(false));
                app.panels[i].tools.jobs.push((k, irx, cancel));
            }
            app.panels[i].tools.orbit_jobs.push((k, rx));
            m.info = String::new();
        }
        _ => {}
    }
    app.experiment.views[i].marks.push(m);
}

fn poll(app: &mut App, i: usize, ctx: &egui::Context) {
    let mut done = vec![];
    for (k, rx, _) in &app.panels[i].tools.jobs {
        if let Ok(s) = rx.try_recv() {
            done.push((*k, s));
        }
    }
    let busy = !app.panels[i].tools.jobs.is_empty() || !app.panels[i].tools.orbit_jobs.is_empty();
    app.panels[i].tools.jobs.retain(|(k, _, _)| !done.iter().any(|d| d.0 == *k));
    for (k, s) in done {
        if let Some(m) = app.experiment.views[i].marks.get_mut(k) {
            m.info = s;
        }
    }
    let mut orbits = vec![];
    for (k, rx) in &app.panels[i].tools.orbit_jobs {
        if let Ok(o) = rx.try_recv() {
            orbits.push((*k, o));
        }
    }
    app.panels[i].tools.orbit_jobs.retain(|(k, _)| !orbits.iter().any(|d| d.0 == *k));
    for (k, o) in orbits {
        let n = limbs_for_log10(app.experiment.views[i].detail.log10_span() - 12.);
        let Some(m) = app.experiment.views[i].marks.get_mut(k) else { continue };
        if m.kind == MarkKind::Orbit {
            m.info = format!("{} points{}", o.len(), if o.len() < 2001 { " (escapes)" } else { "" });
        }
        let (Ok(cr), Ok(ci)) = (Big::parse(&m.a[0], n), Big::parse(&m.a[1], n)) else { continue };
        let offsets: Vec<[f64; 2]> = o.iter().filter_map(|p| Some([Big::parse(&p[0], n).ok()?.sub(&cr, n).to_f64(), Big::parse(&p[1], n).ok()?.sub(&ci, n).to_f64()])).collect();
        app.panels[i].tools.orbits.retain(|x| x.0 != k);
        app.panels[i].tools.orbits.push((k, offsets));
    }
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

const MARK: Color32 = Color32::from_rgb(255, 214, 90);

fn label(painter: &egui::Painter, at: Pos2, text: &str) {
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::monospace(11.), Color32::WHITE);
    let r = egui::Rect::from_min_size(at, galley.size()).expand(4.);
    let r = r.translate(Vec2::new((painter.clip_rect().right() - r.right()).min(0.), (painter.clip_rect().bottom() - r.bottom()).min(0.)));
    painter.rect_filled(r, 4., Color32::from_black_alpha(190));
    painter.galley(r.min + Vec2::splat(4.), galley, Color32::WHITE);
}

fn paint(app: &mut App, i: usize, painter: egui::Painter, map: &Map, pointer: Option<Pos2>) {
    let v = &app.experiment.views[i];
    let l = v.detail.log10_span();
    let st = &app.panels[i].tools;
    let stroke = Stroke::new(1.5, MARK);
    for (k, m) in v.marks.iter().enumerate() {
        let Some(a) = map.to_screen(&m.a) else { continue };
        let b = m.b.as_ref().and_then(|b| map.to_screen(b));
        let tag = format!("{}", k + 1);
        match (m.kind, b) {
            (MarkKind::Point, _) => {
                painter.circle_stroke(a, 5., stroke);
                painter.line_segment([a - Vec2::X * 9., a + Vec2::X * 9.], stroke);
                painter.line_segment([a - Vec2::Y * 9., a + Vec2::Y * 9.], stroke);
                let first = m.info.lines().next().unwrap_or("");
                label(&painter, a + Vec2::new(10., 6.), &format!("{tag}  {}\n    {}\n{first}", short(&m.a[0], l), short(&m.a[1], l)));
            }
            (MarkKind::Ruler, Some(b)) => {
                painter.line_segment([a, b], Stroke::new(2., MARK));
                for p in [a, b] {
                    painter.circle_filled(p, 3., MARK);
                }
                let text = measure_ruler(map, &m.a, m.b.as_ref().unwrap());
                label(&painter, a.lerp(b, 0.5) + Vec2::new(8., 8.), &format!("{tag}  {text}"));
            }
            (MarkKind::Box, Some(b)) => {
                let r = egui::Rect::from_two_pos(a, b);
                painter.rect_stroke(r, 0., stroke, egui::StrokeKind::Middle);
                let frac = box_fraction(app, i, map, &m.a, m.b.as_ref().unwrap());
                label(&painter, r.right_top() + Vec2::new(6., 0.), &format!("{tag}  {}", measure_box(map, &m.a, m.b.as_ref().unwrap(), frac)));
            }
            (MarkKind::Contour, _) => {
                painter.circle_filled(a, 4., Color32::from_rgb(255, 230, 120));
                if let Some((_, pts)) = st.orbits.iter().find(|o| o.0 == k) {
                    let ppu = map.rect.width() as f64 * 10f64.powf(-map.log10_span);
                    let line: Vec<Pos2> = pts.iter().map(|d| a + Vec2::new((d[0] * ppu) as f32, -(d[1] * ppu) as f32)).filter(|p| p.x.abs() < 1e6 && p.y.abs() < 1e6).collect();
                    painter.add(egui::Shape::closed_line(line, Stroke::new(1.5, Color32::from_rgb(255, 230, 120))));
                }
                label(&painter, a + Vec2::new(8., 6.), &format!("{tag}  {}", m.info.lines().next().unwrap_or("computing…")));
            }
            (MarkKind::Ray, _) => {
                painter.circle_filled(a, 4., Color32::from_rgb(255, 150, 220));
                if let Some((_, pts)) = st.orbits.iter().find(|o| o.0 == k) {
                    let ppu = map.rect.width() as f64 * 10f64.powf(-map.log10_span);
                    let line: Vec<Pos2> = pts.iter().map(|d| a + Vec2::new((d[0] * ppu) as f32, -(d[1] * ppu) as f32)).filter(|p| p.x.abs() < 1e6 && p.y.abs() < 1e6).collect();
                    painter.add(egui::Shape::line(line, Stroke::new(1.5, Color32::from_rgb(255, 150, 220))));
                }
                label(&painter, a + Vec2::new(8., 6.), &format!("{tag}  {}", m.info.lines().next().unwrap_or("computing…")));
            }
            (MarkKind::Orbit, _) => {
                painter.circle_filled(a, 4., Color32::from_rgb(120, 220, 255));
                if let Some((_, pts)) = st.orbits.iter().find(|o| o.0 == k) {
                    // Pixels per plane unit; points far outside the view are skipped.
                    let ppu = map.rect.width() as f64 * 10f64.powf(-map.log10_span);
                    let clip = painter.clip_rect().expand(200.);
                    let screen: Vec<Option<Pos2>> = pts.iter().map(|d| {
                        let (x, y) = (d[0] * ppu, d[1] * ppu);
                        (x.abs() < 1e6 && y.abs() < 1e6).then(|| a + Vec2::new(x as f32, -y as f32)).filter(|p| clip.contains(*p))
                    }).collect();
                    for w in screen.windows(2) {
                        if let (Some(p), Some(q)) = (w[0], w[1]) {
                            painter.line_segment([p, q], Stroke::new(1., Color32::from_rgba_unmultiplied(120, 220, 255, 150)));
                        }
                    }
                    for p in screen.iter().flatten() {
                        painter.circle_filled(*p, 2., Color32::from_rgb(120, 220, 255));
                    }
                }
                label(&painter, a + Vec2::new(8., 6.), &format!("{tag}  orbit {}", m.info));
            }
            _ => {}
        }
    }
    // Rubber band while dragging.
    if let (Some(from), Some(to)) = (st.drag_from, pointer) {
        let (a, b) = (map.screen_to_plane(from), map.screen_to_plane(to));
        match st.tool {
            Tool::Ruler => {
                painter.line_segment([from, to], Stroke::new(1.5, MARK.gamma_multiply(0.8)));
                label(&painter, to + Vec2::new(12., 12.), &measure_ruler(map, &a, &b));
            }
            Tool::Box => {
                painter.rect_stroke(egui::Rect::from_two_pos(from, to), 0., Stroke::new(1., MARK.gamma_multiply(0.8)), egui::StrokeKind::Middle);
                label(&painter, to + Vec2::new(12., 12.), &measure_box(map, &a, &b, None));
            }
            _ => {}
        }
    }
}

fn toolbar(app: &mut App, ui: &mut egui::Ui, rect: egui::Rect, i: usize) {
    // Below the panel's header, which has two rows in a small panel, and above its status line.
    // Buttons that do not fit in one column continue in the next.
    let at = rect.left_top() + Vec2::new(8., if rect.width() < 420. { 80. } else { 44. });
    let rows = ((rect.bottom() - at.y - 52.) / 30.).floor() as usize;
    if rows < 2 {
        return tool_keys(app, ui, i);
    }
    let columns = (TOOLS.len() + 3).div_ceil(rows);
    let area = egui::Area::new(egui::Id::new(("tools", i))).fixed_pos(at).order(egui::Order::Middle).constrain_to(rect);
    area.show(ui.ctx(), |ui| {
        egui::Frame::new().fill(Color32::from_black_alpha(170)).corner_radius(6.).inner_margin(4.).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(2.);
            let mut at = 0;
            egui::Grid::new(("tool-strip", i)).num_columns(columns).spacing(Vec2::splat(2.)).min_col_width(0.).show(ui, |ui| {
                let mut next = |ui: &mut egui::Ui| {
                    at += 1;
                    if at % columns == 0 {
                        ui.end_row();
                    }
                };
                let st = &mut app.panels[i].tools;
                for (t, icon, tip) in TOOLS {
                    let b = egui::Button::selectable(st.tool == t, egui::RichText::new(icon).size(16.)).min_size(Vec2::splat(28.));
                    if ui.add(b).on_hover_text(tip).clicked() {
                        st.tool = t;
                    }
                    next(ui);
                }
                let b = egui::Button::selectable(st.tool == Tool::Dive, " ").min_size(Vec2::splat(28.));
                let r = ui.add(b).on_hover_text("Dive (Z): zoom in by an exact factor in scientific notation (e.g. 1e50), straight away or animated, towards the centre or a clicked point");
                let col = ui.style().interact_selectable(&r, st.tool == Tool::Dive).fg_stroke.color;
                dive_icon(ui.painter(), r.rect.center(), col);
                if r.clicked() {
                    st.tool = if st.tool == Tool::Dive { Tool::Navigate } else { Tool::Dive };
                }
                next(ui);
                if columns == 1 {
                    ui.separator();
                    ui.end_row();
                }
                let marks = app.experiment.views[i].marks.len();
                if ui.add_enabled(marks > 0, egui::Button::new(egui::RichText::new("🗐").size(16.)).min_size(Vec2::splat(28.))).on_hover_text(format!("Measurements ({marks}): list, copy, export CSV")).clicked() {
                    app.tools_window = Some(i);
                }
                next(ui);
                if ui.add_enabled(marks > 0, egui::Button::new(egui::RichText::new("🗑").size(16.)).min_size(Vec2::splat(28.))).on_hover_text("Clear all marks on this panel (Ctrl+Z undoes)").clicked() {
                    app.experiment.views[i].marks.clear();
                    app.panels[i].tools = State { tool: app.panels[i].tools.tool, ..Default::default() };
                }
            });
        });
    });
    tool_keys(app, ui, i);
}
fn tool_keys(app: &mut App, ui: &egui::Ui, i: usize) {
    // Keyboard shortcuts while the panel is active and no text field has focus.
    if app.active == i && !ui.ctx().egui_wants_keyboard_input() {
        let keys = [(egui::Key::N, Tool::Navigate), (egui::Key::P, Tool::Point), (egui::Key::R, Tool::Ruler), (egui::Key::B, Tool::Box), (egui::Key::O, Tool::Orbit), (egui::Key::Y, Tool::Ray), (egui::Key::E, Tool::Contour), (egui::Key::Z, Tool::Dive)];
        for (k, t) in keys {
            if ui.ctx().input(|s| s.key_pressed(k) && s.modifiers.is_none()) {
                app.panels[i].tools.tool = t;
            }
        }
    }
}

/// A diving mask (two lenses in one frame) with a snorkel.
fn dive_icon(p: &egui::Painter, c: Pos2, col: Color32) {
    let s = Stroke::new(1.6, col);
    let c = c + Vec2::new(-2., 2.);
    p.rect_stroke(egui::Rect::from_center_size(c, Vec2::new(16., 9.)), 4., s, egui::StrokeKind::Middle);
    p.line_segment([c + Vec2::new(0., -4.), c + Vec2::new(0., 4.)], s);
    p.rect_filled(egui::Rect::from_center_size(c + Vec2::new(-4., 0.), Vec2::new(5., 5.)), 2., col.gamma_multiply(0.35));
    p.rect_filled(egui::Rect::from_center_size(c + Vec2::new(4., 0.), Vec2::new(5., 5.)), 2., col.gamma_multiply(0.35));
    // Snorkel: up the right side with a bent mouthpiece at the top.
    p.line_segment([c + Vec2::new(9., 3.), c + Vec2::new(10., -9.)], s);
    p.line_segment([c + Vec2::new(10., -9.), c + Vec2::new(7., -11.)], s);
}
/// CSV of a panel's marks (exact coordinates and measurement text).
pub fn csv(app: &App, i: usize) -> String {
    let mut s = String::from("index,kind,re,im,re2,im2,measurement\n");
    let q = |x: &str| format!("\"{}\"", x.replace('"', "\"\"").replace('\n', "; "));
    for (k, m) in app.experiment.views[i].marks.iter().enumerate() {
        let (b0, b1) = m.b.as_ref().map_or((String::new(), String::new()), |b| (b[0].clone(), b[1].clone()));
        s += &format!("{},{:?},{},{},{},{},{}\n", k + 1, m.kind, m.a[0], m.a[1], b0, b1, q(&m.info));
    }
    s
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(i) = app.tools_window else { return };
    if i >= app.experiment.views.len() {
        app.tools_window = None;
        return;
    }
    let mut open = true;
    let mut remove = None;
    let rect = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(app.panels[i].canvas[0] as f32, app.panels[i].canvas[1] as f32));
    let map = view_map(app, i, rect);
    egui::Window::new(format!("Measurements — {}", app.panel_name(i))).open(&mut open).default_width(460.).show(ctx, |ui| {
        ui.horizontal(|ui| {
            if ui.button("Copy CSV").clicked() {
                ctx.copy_text(csv(app, i));
            }
            if ui.button("Save CSV…").on_hover_text("desktop/exports/measurements-<panel>.csv").clicked() {
                let path = crate::root().join(format!("measurements-panel{}.csv", i + 1));
                match std::fs::write(&path, csv(app, i)) {
                    Ok(()) => app.toast(format!("Saved {}", path.display())),
                    Err(e) => app.toast_error(e.to_string()),
                }
            }
        });
        theme::note(ui, "Coordinates are exact (full precision); measurements use the current view.");
        egui::ScrollArea::vertical().max_height(480.).show(ui, |ui| {
            let marks = app.experiment.views[i].marks.clone();
            for (k, m) in marks.iter().enumerate() {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("{} · {:?}", k + 1, m.kind)).strong());
                    if ui.small_button("Copy").clicked() {
                        ctx.copy_text(format!("{} {}\n{}", m.a[0], m.a[1], m.info));
                    }
                    if ui.small_button("Go").on_hover_text("Centre the view here").clicked() {
                        app.experiment.views[i].detail.center = m.a.clone();
                        app.panels[i].detail.force = true;
                    }
                    if ui.small_button("✕").clicked() {
                        remove = Some(k);
                    }
                });
                ui.monospace(format!("re {}\nim {}", m.a[0], m.a[1]));
                let text = match (m.kind, &m.b, &map) {
                    (MarkKind::Ruler, Some(b), Some(map)) => measure_ruler(map, &m.a, b),
                    (MarkKind::Box, Some(b), Some(map)) => measure_box(map, &m.a, b, box_fraction(app, i, map, &m.a, b)),
                    _ => m.info.clone(),
                };
                ui.monospace(text);
                let mut note = m.note.clone();
                if ui.add(egui::TextEdit::singleline(&mut note).hint_text("note").desired_width(f32::INFINITY)).changed() {
                    app.experiment.views[i].marks[k].note = note;
                }
            }
        });
    });
    if let Some(k) = remove {
        app.experiment.views[i].marks.remove(k);
        app.panels[i].tools.orbits.retain(|o| o.0 != k);
        for o in &mut app.panels[i].tools.orbits {
            if o.0 > k {
                o.0 -= 1;
            }
        }
    }
    if !open {
        app.tools_window = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dive_zoom_out_applies_to_jump_live_and_cached() {
        for (animate, cache) in [(false, false), (true, false), (true, true)] {
            let mut app = App::default();
            app.experiment.views[0].detail.set_log10_span(-6.);
            app.panels[0].canvas = [32, 32];
            let initial = app.experiment.views[0].detail.log10_span();
            let st = &mut app.panels[0].tools.dive;
            st.depth = "1e3".into();
            st.zoom_out = true;
            st.animate = animate;
            st.cache = cache;
            st.fps = 1;
            st.seconds = 0.5;
            start_dive(&mut app, 0);
            if cache {
                let c = app.panels[0].tools.dive.cached.as_ref().unwrap();
                assert!((c.end.1 - initial - 3.).abs() < 1e-10);
            } else if animate {
                assert_eq!(app.panels[0].tools.dive.running.as_ref().unwrap().remaining, -3.);
                assert!(app.panels[0].detail.dive_cache.is_some());
                stop_dive(&mut app,0);
                assert!(app.panels[0].detail.dive_cache.is_none());
            } else {
                assert!((app.experiment.views[0].detail.log10_span() - initial - 3.).abs() < 1e-10);
            }
        }
        assert_eq!(directed_dive_decades("1e-3", true).unwrap(), -3.);
    }
    #[test]
    fn dive_cached_deep_frames_preserve_live_iterations_and_pixels() {
        let mut app = App::default();
        app.panels[0].canvas = [32, 32];
        app.panels[0].tools.dive.fps = 1;
        let cfg = &mut app.experiment.views[0].detail;
        cfg.center = ["-0.7436438870371588707780645434936425750476099631645".into(), "0.1318259042053122928210973548747672652629886004964".into()];
        cfg.set_log10_span(-15.);
        cfg.iterations = 20_000;
        cfg.auto_iterations = true;
        cfg.gpu = false;
        cfg.supersample = 1;
        let original = cfg.clone();
        start_cache(&mut app, 0, 0.1, 0.2, false, None);
        let cached = app.panels[0].tools.dive.cached.as_ref().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while cached.built() < 2 {
            assert!(cached.error.lock().unwrap().is_empty());
            assert!(std::time::Instant::now() < deadline, "cache timed out");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        for k in 0..2 {
            let cap = cached.iterations.lock().unwrap()[k];
            assert!(cap >= original.iterations, "cached frame lost live iteration cap");
            let mut cfg = original.clone();
            cfg.set_log10_span(original.log10_span() - 0.1 * k as f64);
            cfg.iterations = cap;
            let direct = crate::detail::render(crate::detail::request(&cfg, [32, 32], app.experiment.views[0].settings.source, app.experiment.views[0].settings.c, 1), &AtomicBool::new(false), &std::sync::atomic::AtomicUsize::new(0)).unwrap();
            assert!(direct.escaped_iterations.is_some(), "fixture must contain escaped pixels");
            assert_eq!(cached.frames.lock().unwrap()[k].pixels, direct.image.pixels);
        }
    }
    #[test]
    fn map_round_trips_and_measures_at_depth() {
        let rect = egui::Rect::from_min_size(Pos2::new(10., 20.), Vec2::new(800., 450.));
        for l in [0f64, -30., -300., -1000.] {
            let map = Map::new(&["-0.75".into(), "0.1".into()], l, rect).unwrap();
            let p = Pos2::new(610., 120.);
            let c = map.screen_to_plane(p);
            let back = map.to_screen(&c).unwrap();
            assert!(back.distance(p) < 1e-3, "depth {l}: {back:?}");
        }
        // Ruler across half the width at span 1e-300: length 5e-301.
        let map = Map::new(&["0".into(), "0".into()], -300., rect).unwrap();
        let a = map.plane(-0.25, 0.);
        let b = map.plane(0.25, 0.);
        let text = measure_ruler(&map, &a, &b);
        assert!(text.starts_with("length 5.0000e-301"), "{text}");
        assert!(text.contains("angle 0.00°"));
    }
    #[test]
    fn dive_factors_parse_in_scientific_notation() {
        for (s, d) in [("1e12", 12.), ("2.5e300", 300. + 2.5f64.log10()), ("10^50", 50.), ("1000", 3.), ("1e-3", -3.), (" 3 x10^4", 4. + 3f64.log10())] {
            assert!((dive_decades(s).unwrap() - d).abs() < 1e-12, "{s}");
        }
        for s in ["", "abc", "0", "-5e3", "1"] {
            assert!(dive_decades(s).is_err(), "{s}");
        }
    }
    #[test]
    fn equipotentials_are_closed_curves_of_constant_potential() {
        use num_complex::Complex64 as Cx;
        let c0 = Cx::new(0.3, 0.8);
        let (theta, pot) = external_angle(c0).unwrap();
        let pts = equipotential(pot, theta, c0, 1440);
        assert_eq!(pts.len(), 1441);
        // Every point has the same potential, and the curve closes on itself.
        for p in pts.iter().step_by(37) {
            let (_, g) = external_angle(Cx::new(p[0], p[1])).unwrap();
            assert!((g / pot - 1.).abs() < 1e-6, "{g} vs {pot}");
        }
        let (a, b) = (pts[0], pts[1440]);
        assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9, "not closed");
        // It encloses the whole set: it crosses the negative real axis left of the tip −2.
        assert!(pts.iter().any(|p| p[1].abs() < 0.01 && p[0] < -2.));
    }
    #[test]
    fn external_angles_and_rays_land_where_theory_says() {
        use num_complex::Complex64 as Cx;
        let (t0, _) = external_angle(Cx::new(1., 0.)).unwrap();
        assert!(t0.min(1. - t0) < 1e-9, "{t0}");
        // Far out, Φ(c) = c + ½ + O(1/c), so the potential is ≈ ln|c + ½|.
        let (_, g) = external_angle(Cx::new(30., 40.)).unwrap();
        assert!((g - Cx::new(30.5, 40.).norm().ln()).abs() < 1e-3, "{g}");
        let (th, _) = external_angle(Cx::new(-2.5, 0.)).unwrap();
        assert!((th - 0.5).abs() < 1e-9, "{th}");
        // A point just above the ray of angle 1/3 has angle ≈ 1/3 …
        let ray = ray_in(1. / 3., 4000);
        let mid = ray[ray.len() / 3];
        let (t, _) = external_angle(Cx::new(mid[0], mid[1])).unwrap();
        assert!((t - 1. / 3.).abs() < 1e-6, "{t}");
        // … and the ray lands at the period-2 root c = −3/4.
        // (Parabolic landing points are approached slowly, ~1/depth, so within f64's 52
        // doublings the ray ends close to, not at, the root.)
        let d = |p: &[f64; 2]| (p[0] + 0.75).hypot(p[1]);
        let end = ray.last().unwrap();
        assert!(d(end) < 0.08 && d(end) < d(&ray[ray.len() / 2]), "{end:?}");
        assert!(external_angle(Cx::new(-0.1, 0.1)).is_none());
    }
    #[test]
    fn point_analysis_finds_known_nuclei() {
        let stop = AtomicBool::new(false);
        // Inside the period-3 minibrot near −1.7549: interior, period 3, nucleus found.
        let s = analyse(&["-1.7549".into(), "0".into()], -3., 5000, &stop);
        assert!(s.contains("bounded") && s.contains("period 3"), "{s}");
        assert!(s.contains("re -1.75487766"), "{s}");
        // Outside: escapes.
        let s = analyse(&["0.5".into(), "0.5".into()], -3., 1000, &stop);
        assert!(s.starts_with("escapes at iteration"), "{s}");
    }
}
