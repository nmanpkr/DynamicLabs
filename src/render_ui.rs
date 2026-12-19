//! File → Render: one dialog for still images, video (timeline or zoom flight) and PNG sequences.
//! The viewport is a preview; "final quality" recomputes everything at the requested resolution.
use super::*;
use crate::theme;
use render_png::Target;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
/// Open a finished render with the system's default app.
pub fn open_file(path: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd").args(["/C", "start", ""]).arg(path.to_string_lossy().replace('/', "\\")).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}
/// Show a file selected in the system file manager (its folder for directories / missing files).
pub fn reveal(path: &std::path::Path) {
    #[cfg(windows)]
    {
        // Explorer only understands backslashes ("E:/a/b" opens a default folder instead).
        let fixed = std::path::PathBuf::from(path.to_string_lossy().replace('/', "\\"));
        let path = fixed.as_path();
        if path.is_file() {
            let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
        } else {
            let _ = std::process::Command::new("explorer").arg(if path.is_dir() { path } else { path.parent().unwrap_or(path) }).spawn();
        }
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
}
/// Open a folder in the system file manager.
fn open_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    let _ = std::process::Command::new(program).arg(dir).spawn();
}
/// "Open" and "Show in folder" buttons for a render destination.
fn file_buttons(ui: &mut egui::Ui, path: &std::path::Path) {
    let video = path.with_extension("mp4");
    let target = if path.exists() { path.to_path_buf() } else if video.exists() { video } else { path.to_path_buf() };
    if ui.add_enabled(target.is_file(), egui::Button::new("⏵ Open").small()).on_hover_text(target.display().to_string()).clicked() {
        open_file(&target);
    }
    if ui.small_button("📂 Show in folder").on_hover_text(target.display().to_string()).clicked() {
        reveal(&target);
    }
}
/// Antialiasing choices (samples per pixel axis) shared by image and video renders.
const AA_CHOICES: [(usize, &str); 6] = [(1, "Off"), (2, "2×2"), (3, "3×3"), (4, "4×4"), (6, "6×6"), (8, "8×8")];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Tab {
    Image,
    Video,
    Sequence,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Quality {
    AsDisplayed,
    Final,
}
/// What a render covers, as chosen in the dialog.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Pick {
    Active,
    Layout,
    Chosen,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum VideoSource {
    Timeline,
    ZoomFlight,
}
pub struct Job {
    pub checkpoint: PathBuf,
    pub pause: Arc<AtomicBool>,
    pub rx: mpsc::Receiver<Result<String, String>>,
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<AtomicUsize>,
    pub total: usize,
    pub label: String,
    pub preview: timeline::Preview,
    pub started: std::time::Instant,
    pub destination: PathBuf,
}
impl Job {
    pub fn from_worker(w: render_jobs::Worker) -> Self {
        Self { checkpoint:w.checkpoint, pause:w.pause, rx:w.rx, cancel:w.cancel, progress:w.progress, total:w.total, label:w.label, preview:w.preview, started:std::time::Instant::now(), destination:w.destination }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub jobs_open: bool,
    pub keep_awake: bool,
    pub follow_editor: bool,
    #[serde(skip)]
    pub awake: crate::keep_awake::Inhibitor,
    #[serde(skip)]
    pub follow: crate::render_follow::Follow,
    #[serde(skip)]
    pub follow_checkpoint: Option<PathBuf>,
    #[serde(skip)]
    jobs_textures: std::collections::HashMap<&'static str, egui::TextureHandle>,
    pub open: bool,
    pub tab: Tab,
    pub pick: Pick,
    pub chosen: Vec<bool>,
    pub quality: Quality,
    pub size: [usize; 2],
    pub supersample: usize,
    pub png_path: String,
    #[serde(skip)]
    pub job: Option<Job>,
    pub status: String,
    #[serde(skip)]
    pub ffmpeg: Option<mpsc::Receiver<bool>>,
    #[serde(skip)]
    pub ffmpeg_ok: Option<bool>,
    pub video_source: VideoSource,
    pub zoom_seconds: f64,
    pub zoom_fps: usize,
    pub zoom_size: [usize; 2],
    /// Antialiasing for zoom videos (samples per pixel axis); 0 = the panel's own setting.
    pub zoom_supersample: usize,
    pub zoom_path: String,
}
impl Default for State {
    fn default() -> Self {
        Self {
            jobs_open: false,
            keep_awake: true,
            follow_editor: false,
            awake: Default::default(),
            follow: Default::default(),
            follow_checkpoint: None,
            jobs_textures: Default::default(),
            open: false,
            tab: Tab::Image,
            pick: Pick::Active,
            chosen: vec![],
            quality: Quality::Final,
            size: [1600, 1000],
            supersample: 1,
            png_path: root().join("render.png").display().to_string(),
            job: None,
            status: String::new(),
            ffmpeg: None,
            ffmpeg_ok: None,
            video_source: VideoSource::Timeline,
            zoom_seconds: 12.,
            zoom_fps: 30,
            zoom_size: [1280, 720],
            zoom_supersample: 0,
            zoom_path: root().join("zoom.mp4").display().to_string(),
        }
    }
}
impl State {
    /// Open the dialog on a tab, preselecting a target.
    pub fn open(&mut self, tab: Tab, target: Target) {
        self.open = true;
        self.tab = tab;
        match target {
            Target::Layout(_) => self.pick = Pick::Layout,
            Target::Panels(p) if p.len() == 1 => {
                self.pick = Pick::Chosen;
                self.chosen = vec![false; p[0] + 1];
                self.chosen[p[0]] = true;
            }
            Target::Panels(p) => {
                self.pick = Pick::Chosen;
                let n = p.iter().max().map_or(0, |m| m + 1);
                self.chosen = (0..n).map(|k| p.contains(&k)).collect();
            }
        }
        if self.ffmpeg_ok.is_none() && self.ffmpeg.is_none() {
            let (tx, rx) = mpsc::channel();
            self.ffmpeg = Some(rx);
            std::thread::spawn(move || {
                let mut c = std::process::Command::new("ffmpeg");
                c.arg("-hide_banner")
                    .arg("-version")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    c.creation_flags(0x08000000);
                }
                let _ = tx.send(c.status().is_ok_and(|s| s.success()));
            });
        }
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    fn target(&self, app: &App) -> Target {
        match self.pick {
            Pick::Active => Target::Panels(vec![app.active]),
            Pick::Layout => Target::Layout(app.experiment.layout.clone()),
            Pick::Chosen => Target::Panels(
                (0..app.panel_count())
                    .filter(|k| self.chosen.get(*k).copied().unwrap_or(false))
                    .collect(),
            ),
        }
    }
}

impl App {
    /// Restore the editor state a render job was made from (undoable with Ctrl+Z).
    pub fn open_job_setup(&mut self, checkpoint: &std::path::Path) -> Result<String, String> {
        let cp = render_jobs::Checkpoint::read(checkpoint)?;
        self.render_ui.follow_checkpoint = Some(checkpoint.to_path_buf());
        self.history.observe(&self.experiment, true, self.now, "Before opening render setup");
        let (views, timeline, panel) = cp.recipe.setup(&self.experiment.views);
        let mut e = self.experiment.clone();
        e.views = views;
        if let Some(t) = timeline {
            e.timeline = t;
        }
        // Name the rendered panel after the render, not whatever the old panel was called.
        let stem = cp.destination.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        e.names.resize(e.views.len(), String::new());
        if let Some(n) = e.names.get_mut(panel) {
            *n = stem;
        }
        self.restore_experiment(e);
        self.active = panel.min(self.panel_count().saturating_sub(1));
        Ok(format!("Opened the setup of {} to {} (Ctrl+Z returns to what you had)", cp.recipe.label(), cp.destination.display()))
    }
    /// Checkpoints of this project and the scratch folder, newest first.
    pub fn recent_job_checkpoints(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = self.project.jobs.clone();
        for (p, _, _) in render_jobs::scratch_jobs(&self.scratch_path()) {
            if !all.contains(&p) {
                all.push(p);
            }
        }
        let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        all.sort_by_key(|p| std::cmp::Reverse(modified(p)));
        all
    }
    pub fn start_final_png(&mut self, target: Target, size: [usize;2], samples: usize, path: PathBuf) -> Result<(),String> {
        target.validate(self.panel_count())?;
        let out = target.output_size(size);
        if size.iter().any(|n| !(32..=detail::MAX_TILED_SIDE).contains(n)) || out[0].saturating_mul(out[1]) > detail::MAX_TILED_PIXELS { return Err(format!("Choose 32–{} pixels per side; images are limited to {} megapixels (frames past 4096 px render by tiles)", detail::MAX_TILED_SIDE, detail::MAX_TILED_PIXELS / 1_000_000)); }
        let mut views = self.experiment.views.clone();
        for v in &mut views { v.detail.supersample = samples.clamp(1, detail::MAX_SAMPLES); }
        self.start_persistent_render(render_jobs::Recipe::Still { views, target, size }, path)
    }
    /// `supersample` 0 keeps the panel's antialiasing.
    pub fn start_zoom_video(&mut self, panel: usize, seconds: f64, fps: usize, size: [usize;2], supersample: usize, mut path: PathBuf) -> Result<(),String> {
        let v = self.experiment.views.get(panel).ok_or("No such panel")?;
        if !(v.detail.enabled && inspector::dense_applies(v)) { return Err("Zoom videos need a dense Mandelbrot or Julia panel".into()); }
        if !(0.5..=600.).contains(&seconds) || !(1..=120).contains(&fps) { return Err("Choose 0.5?600 seconds at 1?120 fps".into()); }
        render_png::check_video_size(size)?;
        let frames = ((seconds * fps as f64).round() as usize).max(2);
        let mut start = v.detail.clone(); start.output_size = size;
        if supersample > 0 { start.supersample = supersample.min(detail::MAX_SAMPLES); }
        start.validate()?; path.set_extension("mp4");
        self.start_persistent_render(render_jobs::Recipe::Zoom { start, source:v.settings.source, julia:v.settings.c, panel, frames, size, fps }, path)
    }
    pub fn poll_render_jobs(&mut self, ctx: &egui::Context) {
        let r = &mut self.render_ui;
        if let Some(rx) = &r.ffmpeg {
            if let Ok(ok) = rx.try_recv() {
                r.ffmpeg_ok = Some(ok);
                r.ffmpeg = None;
            }
        }
        let mut finished = None;
        if let Some(job) = &r.job {
            match job.rx.try_recv() {
                Ok(result) => finished = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished = Some(Err("Render worker stopped unexpectedly".into()))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100))
                }
            }
        }
        if let Some(result) = finished {
            r.job = None;
            let next = true;
            match result {
                Ok(m) => {
                    r.status = m.clone();
                    self.toast(m);
                }
                Err(e) => {
                    r.status = e.clone();
                    self.toast_error(e);
                }
            }
            if next {
                self.start_next_queued();
            }
        }
    }
}

fn target_picker(app: &mut App, ui: &mut egui::Ui) -> Target {
    let mut pick = app.render_ui.pick;
    ui.horizontal(|ui| {
        ui.label("Render");
        theme::segmented(
            ui,
            &mut pick,
            &[
                (
                    Pick::Active,
                    "Active panel",
                    "Only the panel the controls are editing",
                ),
                (
                    Pick::Layout,
                    "Layout as arranged",
                    "All visible cells with their sizes, like the workspace",
                ),
                (
                    Pick::Chosen,
                    "Choose panels",
                    "Selected panels placed side by side",
                ),
            ],
        );
    });
    app.render_ui.pick = pick;
    if pick == Pick::Chosen {
        let n = app.panel_count();
        app.render_ui.chosen.resize(n, false);
        if !app.render_ui.chosen.iter().any(|c| *c) {
            app.render_ui.chosen[app.active] = true;
        }
        ui.horizontal_wrapped(|ui| {
            for k in 0..n {
                let name = format!("{} {}", k + 1, app.panel_name(k));
                ui.checkbox(&mut app.render_ui.chosen[k], name);
            }
        });
    }
    let t = app.render_ui.target(app);
    theme::note(ui, format!("Target: {}", t.describe(app)));
    t
}
fn destination(ui: &mut egui::Ui, path: &mut String, extension: &str) -> PathBuf {
    ui.add(
        egui::TextEdit::singleline(path)
            .desired_width(f32::INFINITY)
            .font(egui::TextStyle::Monospace),
    )
    .on_hover_text("Destination file. The extension is set automatically.");
    let mut p = PathBuf::from(path.as_str());
    p.set_extension(extension);
    ui.horizontal(|ui| {
        if p.exists() {
            theme::warn(
                ui,
                "A file with this name exists and will be replaced when the render succeeds.",
            );
        } else if let Some(parent) = p.parent() {
            theme::note(ui, format!("Saves to {}", parent.display()));
        }
        if ui
            .small_button("🗁 Open folder")
            .on_hover_text("Show the destination folder in the file manager")
            .clicked()
        {
            if let Some(dir) = p.parent() {
                let _ = fs::create_dir_all(dir);
                open_folder(dir);
            }
        }
    });
    p
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.render_ui.open {
        return;
    }
    let mut open = true;
    egui::Window::new("Render")
        .id(egui::Id::new("render-dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(580.)
        .show(ctx, |ui| {
            let mut tab = app.render_ui.tab;
            theme::segmented(
                ui,
                &mut tab,
                &[
                    (Tab::Image, "🖼 Image (PNG)", "A still of the current frame"),
                    (
                        Tab::Video,
                        "🎞 Video (MP4)",
                        "A timeline range or a dense zoom flight, encoded with FFmpeg",
                    ),
                    (
                        Tab::Sequence,
                        "Sequences",
                        "Numbered PNG sequences: dense zoom flights and 3-D orbits",
                    ),
                ],
            );
            app.render_ui.tab = tab;
            ui.separator();
            match app.render_ui.tab {
                Tab::Image => image_tab(app, ui),
                Tab::Video => video_tab(app, ui),
                Tab::Sequence => sequence_tab(app, ui),
            }
        });
    if !open {
        app.render_ui.open = false;
    }
}

fn job_status(app: &App, ui: &mut egui::Ui) {
    if let Some(j) = &app.render_ui.job {
        let done = j.progress.load(Ordering::Relaxed);
        ui.add(
            egui::ProgressBar::new(done as f32 / j.total.max(1) as f32)
                .animate(true)
                .text(format!("{} — {done}/{}", j.label, j.total)),
        );
    } else if !app.render_ui.status.is_empty() {
        let s = &app.render_ui.status;
        if s.starts_with("Saved") || s.starts_with("Rendered") || s.starts_with("Complete") {
            ui.label(egui::RichText::new(s).small().color(theme::OK));
        } else {
            theme::warn(ui, s.clone());
        }
    }
}

fn image_tab(app: &mut App, ui: &mut egui::Ui) {
    let target = target_picker(app, ui);
    let r = &mut app.render_ui;
    ui.horizontal(|ui| {
        ui.label("Quality");
        theme::segmented(ui, &mut r.quality, &[
            (Quality::Final, "Final", "Recompute at the chosen resolution in the background; 3-D views are supersampled, dense images re-render every pixel."),
            (Quality::AsDisplayed, "As displayed", "Save exactly what the viewport shows, at screen size — including cached timeline previews."),
        ]);
    });
    let layout = matches!(target, Target::Layout(_));
    if r.quality == Quality::Final {
        ui.horizontal(|ui| {
            ui.label(if layout {
                "Image size"
            } else {
                "Size per panel"
            });
            ui.add(
                egui::DragValue::new(&mut r.size[0])
                    .range(32..=detail::MAX_TILED_SIDE)
                    .suffix(" px"),
            );
            ui.label("×");
            ui.add(
                egui::DragValue::new(&mut r.size[1])
                    .range(32..=detail::MAX_TILED_SIDE)
                    .suffix(" px"),
            );
            for (w, h, label) in [
                (1920, 1080, "HD"),
                (3840, 2160, "4K"),
                (7680, 4320, "8K"),
                (2048, 2048, "Square"),
            ] {
                if ui.small_button(label).clicked() {
                    r.size = [w, h];
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Dense antialiasing");
            for (n, label) in AA_CHOICES {
                ui.selectable_value(&mut r.supersample, n, label).on_hover_text("Samples per pixel axis for dense images (n² per pixel); 4×4 is 16 times the work but gives very clean edges, 8×8 is 64 times.");
            }
        });
        theme::note(
            ui,
            "3-D views use each panel's supersampling (Appearance › Final render quality).",
        );
        let out = target.output_size(r.size);
        if out[0] * out[1] > 40_000_000 {
            theme::warn(ui, "Images are limited to 40 megapixels.");
        }
    } else {
        theme::note(
            ui,
            "Uses the on-screen size of each panel (or of the whole workspace for the layout target).",
        );
    }
    ui.add_space(4.);
    ui.label("Destination");
    let path = destination(ui, &mut r.png_path, "png");
    ui.add_space(6.);
    job_status(app, ui);
    ui.horizontal(|ui| {
        let busy = app.render_ui.busy();
        if ui
            .add_enabled(
                !busy,
                egui::Button::new("Render PNG")
                    .fill(theme::ACCENT_DIM)
                    .min_size(egui::vec2(110., 28.)),
            )
            .clicked()
        {
            let r = &app.render_ui;
            let result = match r.quality {
                Quality::AsDisplayed => app
                    .render_png(&target, &path)
                    .map(|_| format!("Saved {}", path.display())),
                Quality::Final => {
                    let (s, ss) = (r.size, r.supersample);
                    app.start_final_png(target.clone(), s, ss, path.clone())
                        .map(|_| String::new())
                }
            };
            match result {
                Ok(m) if !m.is_empty() => {
                    app.render_ui.status = m.clone();
                    app.toast(m);
                }
                Ok(_) => {}
                Err(e) => app.render_ui.status = e,
            }
        }
        if busy && ui.button("Cancel").clicked() {
            if let Some(j) = &app.render_ui.job {
                j.cancel.store(true, Ordering::Relaxed);
            }
        }
    });
}

fn video_tab(app: &mut App, ui: &mut egui::Ui) {
    let mut source = app.render_ui.video_source;
    ui.horizontal(|ui| {
        ui.label("Source");
        theme::segmented(
            ui,
            &mut source,
            &[
                (
                    VideoSource::Timeline,
                    "Timeline",
                    "Render a frame range of the keyframed timeline (all panel types).",
                ),
                (
                    VideoSource::ZoomFlight,
                    "Zoom flight",
                    "Fly the active dense panel from its current view to its autopilot target.",
                ),
            ],
        );
    });
    app.render_ui.video_source = source;
    if app.render_ui.ffmpeg_ok == Some(false) {
        theme::warn(
            ui,
            "FFmpeg was not found on PATH. Install FFmpeg with libx264 to render MP4 files.",
        );
    }
    match source {
        VideoSource::Timeline => timeline_video(app, ui),
        VideoSource::ZoomFlight => zoom_video(app, ui),
    }
}

fn zoom_video(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let v = &app.experiment.views[i];
    let app_panel_ss = v.detail.supersample;
    if !(v.detail.enabled && inspector::dense_applies(v)) {
        theme::note(
            ui,
            format!(
                "{} is not showing a dense Mandelbrot/Julia image. Turn on Dense renderer › Pixel image, or make a dense panel active.",
                app.panel_name(i)
            ),
        );
        return;
    }
    let d = &v.detail;
    let depth = (d.span / d.target_span).log10();
    theme::note(
        ui,
        format!(
            "{}: from span {:.3e} at ({}, {}) to span {:.3e} at the autopilot target ({}, {}). Set the target with Alt-click or Dense renderer › Zoom autopilot.",
            app.panel_name(i),
            d.span,
            short(&d.center[0]),
            short(&d.center[1]),
            d.target_span,
            short(&d.target[0]),
            short(&d.target[1])
        ),
    );
    let r = &mut app.render_ui;
    ui.horizontal(|ui| {
        ui.label("Duration");
        ui.add(
            egui::DragValue::new(&mut r.zoom_seconds)
                .range(0.5..=600.)
                .speed(0.25)
                .suffix(" s"),
        );
        ui.label("at");
        ui.add(
            egui::DragValue::new(&mut r.zoom_fps)
                .range(1..=120)
                .suffix(" fps"),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Size");
        ui.add(
            egui::DragValue::new(&mut r.zoom_size[0])
                .range(32..=4096)
                .speed(2.)
                .suffix(" px"),
        );
        ui.label("×");
        ui.add(
            egui::DragValue::new(&mut r.zoom_size[1])
                .range(32..=4096)
                .speed(2.)
                .suffix(" px"),
        );
        for (w, h) in [(1280, 720), (1920, 1080), (1080, 1920)] {
            if ui.small_button(format!("{w}×{h}")).clicked() {
                r.zoom_size = [w, h];
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Antialiasing");
        let panel_ss = app_panel_ss;
        for (n, label) in AA_CHOICES {
            ui.selectable_value(&mut r.zoom_supersample, n, label).on_hover_text("Samples per pixel axis (n² per pixel). Render time grows with n²: 4×4 is 16× the work of Off. Without it, fine filaments alias and shimmer between frames.");
        }
        ui.selectable_value(&mut r.zoom_supersample, 0, format!("Panel ({})", if panel_ss <= 1 { "off".into() } else { format!("{panel_ss}×{panel_ss}") })).on_hover_text("Use the panel's own Antialiasing setting (dense render settings).");
    });
    let frames = ((r.zoom_seconds * r.zoom_fps as f64).round() as usize).max(2);
    let per_second = if depth.abs() > 1e-9 {
        10f64.powf(depth / r.zoom_seconds)
    } else {
        1.
    };
    theme::note(
        ui,
        format!(
            "{frames} frames · {:.1} decades of zoom ({}×{:.2} per second) · iteration cap {} rising automatically: {}. Antialiasing: {}×{} (Dense renderer › Final quality).",
            depth.abs(),
            if depth >= 0. { "" } else { "out " },
            per_second.max(1. / per_second),
            d.iterations,
            if d.flight_auto_iterations {
                "on"
            } else {
                "off"
            },
            d.supersample,
            d.supersample
        ),
    );
    if let Err(e) = render_png::check_video_size(r.zoom_size) {
        theme::warn(ui, e);
    }
    {
        let d = &app.experiment.views[i].detail;
        let estimate = crate::expmap::estimate(d, frames, app.render_ui.zoom_size);
        let mut on = d.exp_strip;
        let tip = "Render the whole zoom once as a log-polar strip centred on the target, then resample each frame from it (the Fraktaler 3 / zoomasm method). Pays off for slow zooms with heavily overlapping frames (below ~0.1 decade per frame); fast deep dives compute more pixels this way. Frames are resampled, so they are very slightly softer; per-frame relative colour does not apply.";
        let r = &mut app.render_ui;
        ui.horizontal(|ui| {
            if ui.checkbox(&mut on, "Exponential strip").on_hover_text(tip).changed() {
                app.experiment.views[i].detail.exp_strip = on;
            }
            if let Ok((strip, plain)) = estimate {
                let ratio = plain / strip.max(1.);
                let text = if ratio >= 1. { format!("≈ {ratio:.1}× fewer pixels than per-frame rendering") } else { format!("≈ {:.1}× more pixels than per-frame rendering", 1. / ratio) };
                ui.label(egui::RichText::new(text).small().color(if ratio >= 1. { theme::OK } else { theme::MUTED }));
            }
        });
        let _ = r;
    }
    let r = &mut app.render_ui;
    ui.label("Destination");
    let path = destination(ui, &mut r.zoom_path, "mp4");
    job_status(app, ui);
    ui.horizontal(|ui| {
        let busy = app.render_ui.busy();
        if ui
            .add_enabled(
                !busy && app.render_ui.ffmpeg_ok != Some(false),
                egui::Button::new("Render zoom MP4")
                    .fill(theme::ACCENT_DIM)
                    .min_size(egui::vec2(140., 28.)),
            )
            .clicked()
        {
            let r = &app.render_ui;
            let (s, f, z, ss) = (r.zoom_seconds, r.zoom_fps, r.zoom_size, r.zoom_supersample);
            if let Err(e) = app.start_zoom_video(i, s, f, z, ss, path.clone()) {
                app.render_ui.status = e;
            }
        }
        if busy
            && ui
                .button("Cancel")
                .on_hover_text("Stops after the current frame; an existing destination is kept.")
                .clicked()
        {
            if let Some(j) = &app.render_ui.job {
                j.cancel.store(true, Ordering::Relaxed);
            }
        }
    });
}
fn short(s: &str) -> String {
    if s.chars().count() > 16 {
        format!("{}…", s.chars().take(15).collect::<String>())
    } else {
        s.to_string()
    }
}

fn timeline_video(app: &mut App, ui: &mut egui::Ui) {
    let keys = app.experiment.timeline.keys.len();
    let end = app.experiment.timeline.end;
    let busy = app.timeline_runtime.rx.is_some();
    if keys < 2 {
        egui::Frame::new().fill(theme::RAISED).corner_radius(6).inner_margin(8).show(ui, |ui| {
            ui.label(egui::RichText::new("No animation yet").strong());
            theme::note(ui, "A timeline video needs at least two keyframes. Set a key (K), move the playhead, change the view and set another key. For a dense zoom, choose Zoom flight above.");
            if ui.button("Render the current frame as a PNG instead").clicked() {
                app.render_ui.tab = Tab::Image;
            }
        });
        return;
    }
    let target = target_picker(app, ui);
    let layout = matches!(target, Target::Layout(_));
    let rt = &mut app.timeline_runtime;
    ui.horizontal(|ui| {
        ui.label("Frames");
        ui.add(egui::DragValue::new(&mut rt.first).range(0..=end));
        ui.label("to");
        ui.add(egui::DragValue::new(&mut rt.last).range(0..=end));
        if ui.small_button("Whole timeline").clicked() {
            rt.first = 0;
            rt.last = end;
        }
        if let (Some(a), Some(b)) = (
            app.experiment.timeline.keys.first(),
            app.experiment.timeline.keys.last(),
        ) {
            if ui
                .small_button("Keyed range")
                .on_hover_text("From the first to the last keyframe")
                .clicked()
            {
                rt.first = a.frame;
                rt.last = b.frame;
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label(if layout {
            "Video size"
        } else {
            "Size per panel"
        });
        ui.add(
            egui::DragValue::new(&mut rt.size[0])
                .range(32..=7680)
                .speed(2.)
                .suffix(" px"),
        );
        ui.label("×");
        ui.add(
            egui::DragValue::new(&mut rt.size[1])
                .range(32..=4320)
                .speed(2.)
                .suffix(" px"),
        );
        for (w, h) in [(640, 480), (1280, 720), (1920, 1080)] {
            if ui.small_button(format!("{h}p")).clicked() {
                rt.size = [w, h];
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Frame rate");
        ui.add(
            egui::DragValue::new(&mut app.experiment.timeline.fps)
                .range(1..=120)
                .suffix(" fps"),
        )
        .on_hover_text("Shared with timeline playback.");
    });
    let rt = &app.timeline_runtime;
    let frames = rt.last.saturating_sub(rt.first) + 1;
    let out = target.output_size(rt.size);
    let mut problems = vec![];
    if rt.first >= rt.last {
        problems.push("The last frame must be after the first.".to_string());
    }
    if let Err(e) = render_png::check_video_size(out) {
        problems.push(e);
    }
    if let Err(e) = target.validate(app.panel_count()) {
        problems.push(e);
    }
    if app.render_ui.ffmpeg_ok == Some(false) {
        problems.push("FFmpeg is required.".into());
    }
    theme::note(
        ui,
        format!(
            "{frames} frames · {:.2} s at {} fps · output {}×{} · H.264. Every frame is recomputed at full size from the keyed settings (dense zooms keep the target in frame).",
            frames as f64 / app.experiment.timeline.fps as f64,
            app.experiment.timeline.fps,
            out[0],
            out[1]
        ),
    );
    ui.label("Destination");
    let mut path_text = app.timeline_runtime.video_path.clone();
    let path = destination(ui, &mut path_text, "mp4");
    app.timeline_runtime.video_path = path_text;
    for p in &problems {
        theme::warn(ui, p.clone());
    }
    if busy {
        let done = app.timeline_runtime.progress.load(Ordering::Relaxed);
        ui.add(
            egui::ProgressBar::new(done as f32 / frames.max(1) as f32)
                .text(format!("Frame {done}/{frames}"))
                .animate(true),
        );
    } else if !app.timeline_runtime.status.is_empty() {
        let s = &app.timeline_runtime.status;
        if s.starts_with("Rendered") {
            ui.label(egui::RichText::new(s).small().color(theme::OK));
        } else {
            theme::warn(ui, s.clone());
        }
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !busy && problems.is_empty(),
                egui::Button::new("Render MP4")
                    .fill(theme::ACCENT_DIM)
                    .min_size(egui::vec2(110., 28.)),
            )
            .clicked()
        {
            let rt = &app.timeline_runtime;
            let (f, l, s) = (rt.first, rt.last, rt.size);
            if let Err(e) = app.start_timeline_video(target.clone(), f, l, s, path.clone()) {
                app.timeline_runtime.status = e;
            }
        }
        if busy
            && ui
                .button("Cancel")
                .on_hover_text("Stops after the current frame; an existing destination is kept.")
                .clicked()
        {
            app.timeline_runtime.cancel.store(true, Ordering::Relaxed);
        }
    });
}

fn sequence_tab(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    ui.horizontal(|ui| {
        ui.label("Panel");
        ui.label(egui::RichText::new("⏺").color(theme::tint(i)));
        ui.label(app.panel_name(i));
        theme::note(ui, "(the active panel — click another viewport to change)");
    });
    let busy = app.render_ui.job.is_some();
    let v = &mut app.experiment.views[i];
    theme::note(ui, "Sequences use persistent scratch frames and can be paused in Jobs. Final PNG files are placed under desktop/exports.");
    ui.horizontal(|ui| { ui.label("Frame size"); for n in &mut v.detail.output_size { ui.add(egui::DragValue::new(n).range(32..=4096).suffix(" px")); } });
    let mut recipe = None;
    if inspector::dense_applies(v) && v.detail.enabled {
        ui.add(egui::Slider::new(&mut v.detail.supersample, 1..=detail::MAX_SAMPLES).text("samples per axis"));
        if ui.add_enabled(!busy, egui::Button::new("Render still")).clicked() {
            recipe = Some(render_jobs::Recipe::DenseSequence { start:v.detail.clone(), source:v.settings.source, julia:v.settings.c, frames:1 });
        }
        if ui.add_enabled(!busy, egui::Button::new(format!("Render zoom flight ({} frames)",v.detail.flight_frames))).clicked() {
            recipe = Some(render_jobs::Recipe::DenseSequence { start:v.detail.clone(), source:v.settings.source, julia:v.settings.c, frames:v.detail.flight_frames });
        }
    } else {
        ui.add(egui::Slider::new(&mut v.detail.flight_frames, 2..=1200).text("frames (one full turn)"));
        if ui.add_enabled(!busy, egui::Button::new("Render orbit sequence")).clicked() {
            recipe = Some(render_jobs::Recipe::OrbitSequence { view:v.clone(), frames:v.detail.flight_frames });
        }
    }
    if let Some(recipe) = recipe {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        if let Err(e) = app.start_persistent_render(recipe, root().join(format!("sequence-{stamp}"))) { app.toast_error(e); }
    }
    if !app.render_ui.status.is_empty() { theme::note(ui,&app.render_ui.status); }

}

#[cfg(test)]
mod tests {
    use super::*;
    fn two_panels() -> App {
        let mut app = App::default();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        app.prefs.scratch_location = root().join(format!("test-smoke/render-scratch-{stamp}")).display().to_string();
        app.duplicate_panel(0).unwrap();
        for i in 0..2 {
            let mut c = app.experiment.views[i].settings.clone();
            c.resolution = 16;
            app.experiment.views[i].settings = c.clone();
            app.panels[i].data = generate(&c).unwrap();
            app.panels[i].computed = Some(c);
        }
        // Dense panel uses the pixel renderer at the requested size, not the preview.
        app.experiment.views[1].settings.source = Source::Mandelbrot;
        app.experiment.views[1].detail.enabled = true;
        app.experiment.views[1].detail.iterations = 64;
        app
    }
    fn finish(app: &mut App) -> String {
        let job = app.render_ui.job.take().unwrap();
        job.rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap()
            .unwrap()
    }
    #[test]
    fn final_png_recomputes_at_requested_size_for_panels_and_layout() {
        let mut app = two_panels();
        let path = root().join("test-smoke/final-render.png");
        let _ = fs::remove_file(&path);
        app.start_final_png(Target::Panels(vec![0, 1]), [48, 40], 1, path.clone())
            .unwrap();
        assert!(
            app.start_final_png(Target::Panels(vec![0]), [48, 40], 1, path.clone())
                .is_err(),
            "one job at a time"
        );
        let message = finish(&mut app);
        assert!(message.contains("96×40"), "{message}");
        let png = image::open(&path).unwrap();
        assert_eq!((png.width(), png.height()), (96, 40));
        // The arranged layout renders at the overall size.
        app.experiment.layout = layout::Grid::new(2, 2, &[1, 0, 1]);
        app.experiment.layout.sanitize(2);
        app.start_final_png(
            Target::Layout(app.experiment.layout.clone()),
            [64, 48],
            2,
            path.clone(),
        )
        .unwrap();
        assert!(finish(&mut app).contains("64×48"));
        // Invalid requests are rejected before any work starts.
        assert!(
            app.start_final_png(Target::Panels(vec![0]), [8, 8], 1, path.clone())
                .is_err()
        );
        assert!(
            app.start_final_png(Target::Panels(vec![7]), [64, 64], 1, path)
                .is_err()
        );
    }
    #[test]
    fn zoom_flight_video_encodes_every_frame() {
        let mut app = two_panels();
        let v = &mut app.experiment.views[1].detail;
        v.span = 3.;
        v.target_span = 0.03;
        v.iterations = 64;
        v.flight_auto_iterations = false;
        let path = root().join("test-smoke/zoom.mp4");
        let _ = fs::remove_file(&path);
        assert!(
            app.start_zoom_video(0, 1., 4, [64, 48], 0, path.clone())
                .is_err(),
            "point panel cannot zoom-fly"
        );
        app.start_zoom_video(1, 1., 4, [64, 48], 0, path.clone())
            .unwrap();
        let message = finish(&mut app);
        assert!(message.contains("Rendered 4 frames"), "{message}");
        let diagnostics = message.split("; diagnostics: ").nth(1).unwrap();
        let rows: Vec<serde_json::Value> = fs::read_to_string(diagnostics).unwrap().lines()
            .map(|s| serde_json::from_str(s).unwrap()).collect();
        assert_eq!(rows.iter().filter(|r| r["event"] == "panel_rendered").count(), 4);
        assert_eq!(rows.last().unwrap()["event"], "finish");
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
    }
}

struct JobView {
    key: &'static str,
    title: String,
    done: usize,
    total: usize,
    started: Option<std::time::Instant>,
    destination: String,
    preview: Option<timeline::Preview>,
}
fn active_jobs(app: &App) -> Vec<JobView> {
    let mut v = vec![];
    if app.timeline_runtime.rx.is_some() {
        let r = &app.timeline_runtime;
        v.push(JobView {
            key: "timeline",
            title: "Timeline MP4".into(),
            done: r.progress.load(Ordering::Relaxed),
            total: r.last.saturating_sub(r.first) + 1,
            started: r.started,
            destination: r.video_path.clone(),
            preview: Some(r.preview.clone()),
        });
    }
    if let Some(j) = &app.render_ui.job {
        v.push(JobView {
            key: "render",
            title: j.label.clone(),
            done: j.progress.load(Ordering::Relaxed),
            total: j.total,
            started: Some(j.started),
            destination: j.destination.display().to_string(),
            preview: Some(j.preview.clone()),
        });
    }
    v
}
/// Overall progress of running jobs (0…1), for the toolbar chip.
pub fn overall_progress(app: &App) -> Option<f32> {
    let jobs = active_jobs(app);
    if jobs.is_empty() {
        return None;
    }
    let (d, t): (usize, usize) = jobs.iter().fold((0, 0), |a, j| (a.0 + j.done, a.1 + j.total.max(1)));
    Some((d as f32 / t.max(1) as f32).min(1.))
}
fn duration(secs: f64) -> String {
    let s = secs.max(0.).round() as u64;
    if s >= 3600 { format!("{}h {:02}m", s / 3600, s % 3600 / 60) } else { format!("{}m {:02}s", s / 60, s % 60) }
}
pub fn jobs_window(app: &mut App, ctx: &egui::Context) {
    if !app.render_ui.jobs_open {
        return;
    }
    let jobs = active_jobs(app);
    let mut open = true;
    let mut cancel: Option<&'static str> = None;
    let mut pause: Option<&'static str> = None;
    let mut resume = None;
    let mut open_setup: Option<PathBuf> = None;
    // Jobs of this project plus any in the scratch folder (e.g. made on another session).
    let recent = app.recent_job_checkpoints();
    let saved: Vec<_> = recent.iter().filter(|p| {
        !app.render_ui.job.as_ref().is_some_and(|j| &j.checkpoint == *p)
            && !(app.timeline_runtime.rx.is_some() && app.timeline_runtime.checkpoint.as_ref() == Some(*p))
    }).map(|p| (p.clone(),render_jobs::Checkpoint::read(p))).collect();
    let max_h = ctx.content_rect().height() * 0.75;
    egui::Window::new("Rendering jobs").id(egui::Id::new("jobs")).open(&mut open).default_width(380.).max_height(max_h).show(ctx, |ui| {
        ui.checkbox(&mut app.render_ui.keep_awake, "Keep system awake while rendering")
            .on_hover_text("Can be changed during a render. Prevents automatic system sleep through rendering and encoding; the screen may still turn off. Released when rendering stops.");
        ui.checkbox(&mut app.render_ui.follow_editor, "Follow rendered frames in editor")
            .on_hover_text("Continuously shows the latest completed full-quality frame in the active editor panel. Uncheck to return to editing. Does not change the render or your view settings.");
        if app.render_ui.awake.active() { theme::note(ui, "Keep awake is active"); }
        if !app.render_ui.awake.error.is_empty() { ui.colored_label(theme::WARN, format!("Keep awake unavailable: {}", app.render_ui.awake.error)); }
        ui.separator();
        // Scroll inside the window so its title bar always stays on screen.
        egui::ScrollArea::vertical().max_height(max_h - 40.).auto_shrink([false, true]).show(ui, |ui| {
        if jobs.is_empty() {
            theme::note(ui, "Nothing is rendering right now.");
            if !app.render_ui.status.is_empty() {
                theme::note(ui, format!("Last: {}", app.render_ui.status));
            }
            if !app.timeline_runtime.status.is_empty() {
                theme::note(ui, format!("Last video: {}", app.timeline_runtime.status));
            }
        }
        for j in &jobs {
            ui.label(egui::RichText::new(&j.title).strong());
            let frac = (j.done as f32 / j.total.max(1) as f32).min(1.);
            ui.add(egui::ProgressBar::new(frac).text(format!("{:.0}% — {} / {}", frac * 100., j.done, j.total)).animate(true));
            if let Some(start) = j.started {
                let el = start.elapsed().as_secs_f64();
                let eta = if j.done > 0 { el / j.done as f64 * (j.total - j.done.min(j.total)) as f64 } else { f64::NAN };
                let rate = j.done as f64 / el.max(1e-6);
                theme::note(ui, format!("Elapsed {} · {} remaining · {:.2} frames/s", duration(el), if eta.is_finite() { duration(eta) } else { "estimating".into() }, rate));
            }
            ui.horizontal(|ui| {
                theme::note(ui, format!("→ {}", j.destination));
                file_buttons(ui, std::path::Path::new(&j.destination));
            });
            if let Some(p) = &j.preview {
                if let Some(img) = p.lock().ok().and_then(|s| s.clone()) {
                    let tex = app.render_ui.jobs_textures.entry(j.key).or_insert_with(|| ctx.load_texture(format!("job-{}", j.key), img.clone(), egui::TextureOptions::LINEAR));
                    tex.set(img.clone(), egui::TextureOptions::LINEAR);
                    let w = ui.available_width().min(360.);
                    let h = w * img.size[1] as f32 / img.size[0].max(1) as f32;
                    ui.image((tex.id(), egui::vec2(w, h)));
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Pause and save progress").clicked() { pause = Some(j.key); }
                if ui.button("Cancel").on_hover_text("Keeps finished scratch frames and the existing destination.").clicked() { cancel = Some(j.key); }
            });
            let checkpoint = if j.key == "timeline" { app.timeline_runtime.checkpoint.as_ref() } else { app.render_ui.job.as_ref().map(|j| &j.checkpoint) };
            if let Some(path) = checkpoint {
                if let Ok(cp) = render_jobs::Checkpoint::read(path) {
                    if cp.status == render_jobs::Status::Validating { ui.label("Checking saved scratch frames before resuming..."); }
                    if cp.status == render_jobs::Status::Encoding { ui.label("Frames saved. Encoding video; pausing keeps all frames."); }
                    theme::note(ui, format!("Run so far: {} (saved after every frame)", cp.time_summary()));
                    ui.small(format!("Scratch: {}",path.parent().unwrap_or(path).display()));
                    if ui.small_button("Open setup").on_hover_text("Load the views/timeline this render was made from into the editor (Ctrl+Z undoes)").clicked() { open_setup = Some(path.clone()); }
                }
            }
            ui.separator();
        }
        let unfinished = saved.iter().filter(|(_, c)| c.as_ref().map_or(true, |c| c.status != render_jobs::Status::Complete)).count();
        if unfinished > 0 {
        egui::CollapsingHeader::new(format!("Saved / paused renders ({unfinished})")).id_salt("jobs-saved").default_open(jobs.is_empty()).show(ui, |ui| {
        for (path, checkpoint) in &saved {
            match checkpoint {
                Ok(cp) if cp.status != render_jobs::Status::Complete => {
                    ui.label(egui::RichText::new(cp.recipe.label()).strong());
                    ui.label(format!("Saved checkpoint: {} / {} frames ({:?}) · {}", cp.completed,cp.recipe.count(),cp.status,cp.time_summary()));
                    ui.horizontal(|ui| {
                        ui.small(cp.destination.display().to_string());
                        file_buttons(ui, &cp.destination);
                    });
                    if let Some(error) = &cp.error { ui.small(error); }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(app.render_ui.job.is_none() && !app.project.closing,egui::Button::new("Resume saved render")).clicked() { resume = Some(path.clone()); }
                        if ui.button("Open setup").on_hover_text("Load the views/timeline this render was made from into the editor (Ctrl+Z undoes)").clicked() { open_setup = Some(path.clone()); }
                    });
                    ui.separator();
                }
                Err(e) => { ui.colored_label(theme::ERROR,format!("Saved render unavailable: {e}")); ui.small(path.display().to_string()); }
                _ => {}
            }
        }
        });
        }
        // Finished renders: open the file or its folder, or reload the setup.
        let done: Vec<_> = saved.iter().filter_map(|(p, c)| c.as_ref().ok().filter(|c| c.status == render_jobs::Status::Complete).map(|c| (p, c))).take(8).collect();
        if !done.is_empty() {
            let n = done.len();
            egui::CollapsingHeader::new(format!("Finished renders ({n})")).id_salt("jobs-finished").default_open(false).show(ui, |ui| {
            for (path, cp) in done {
                ui.horizontal(|ui| {
                    let name = cp.destination.file_name().map_or_else(String::new, |n| n.to_string_lossy().into());
                    ui.label(format!("{} · {}", cp.recipe.label(), name)).on_hover_text(format!("{}\n{}", cp.destination.display(), cp.time_summary()));
                    file_buttons(ui, &cp.destination);
                    if ui.small_button("Open setup").clicked() { open_setup = Some((*path).clone()); }
                });
            }
            });
        }
        });
    });
    if let Some(p) = open_setup {
        match app.open_job_setup(&p) {
            Ok(m) => app.toast(m),
            Err(e) => app.toast_error(e),
        }
    }
    match cancel {
        Some("timeline") => app.timeline_runtime.cancel.store(true, Ordering::Relaxed),
        Some(_) => {
            if let Some(j) = &app.render_ui.job {
                j.cancel.store(true, Ordering::Relaxed);
            }
        }
        None => {}
    }
    match pause {
        Some("timeline") => { app.timeline_runtime.pause.store(true,Ordering::Relaxed); app.timeline_runtime.cancel.store(true,Ordering::Relaxed); }
        Some(_) => if let Some(j) = &app.render_ui.job { j.pause.store(true,Ordering::Relaxed); j.cancel.store(true,Ordering::Relaxed); },
        None => {}
    }
    if let Some(path) = resume { if let Err(e) = app.start_checkpoint(path) { app.toast_error(e); } }
    if !jobs.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    app.render_ui.jobs_open = open;
    crate::render_follow::poll(app, ctx);
}
