//! Render task files: a JSON list of renders (zoom videos, stills, timelines, PNG sequences)
//! written outside the editor, checked up front and rendered one after another as ordinary
//! restartable render jobs. Used from File → Render tasks, MCP (`render_tasks`) and the
//! command line (`--render FILE`, which hands the file to a running app when there is one).
//!
//! ```json
//! { "output_dir": "renders",
//!   "tasks": [
//!     { "name": "seahorse", "type": "zoom", "output": "seahorse.mp4",
//!       "center": ["-0.75", "0"], "span": 3.5,
//!       "target": ["-0.7436438870371587", "0.1318259042053120"], "zoom": "1e12",
//!       "seconds": 20, "fps": 30, "size": [1920, 1080], "supersample": 2,
//!       "detail": { "palette": "Carnival", "relief": 0.6 } },
//!     { "type": "still", "output": "poster.png", "size": [3840, 2160],
//!       "view": { "detail": { "center": ["-0.75", "0"], "span": 3 } } },
//!     { "type": "timeline", "output": "tour.mp4", "project": "tour.mdyn.json",
//!       "frames": [0, 299], "size": [1280, 720] } ] }
//! ```
use crate::*;
use serde_json::Value;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct TaskFile {
    /// Folder for relative outputs (relative to the task file); default: the task file's folder.
    pub output_dir: Option<String>,
    /// Start from this project / configuration (views, timeline) instead of the editor's state.
    pub project: Option<String>,
    pub tasks: Vec<Task>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Task {
    pub name: Option<String>,
    /// zoom | still | timeline | sequence
    #[serde(rename = "type")]
    pub kind: String,
    pub output: String,
    pub size: Option<[usize; 2]>,
    pub fps: Option<usize>,
    pub seconds: Option<f64>,
    /// Zoom factor in scientific notation ("1e12"); or give target_span.
    pub zoom: Option<String>,
    pub target_span: Option<f64>,
    pub center: Option<[String; 2]>,
    pub span: Option<f64>,
    pub target: Option<[String; 2]>,
    pub iterations: Option<usize>,
    pub auto_iterations: Option<bool>,
    pub supersample: Option<usize>,
    /// Which panel's view to start from (0-based; default the active one).
    pub panel: Option<usize>,
    /// Patch merged into that panel's view (settings, detail, visual, …).
    pub view: Option<Value>,
    /// Patch merged into the view's `detail` (pixel image settings).
    pub detail: Option<Value>,
    /// Timeline/still: a project or configuration file to render instead of the base state.
    pub project: Option<String>,
    /// Timeline: inclusive frame range [first, last] (default the whole timeline).
    pub frames: Option<[usize; 2]>,
    /// Timeline: replace the keyframes: [{ "frame": N, "views": [view patch per panel] }].
    pub keyframes: Option<Vec<Value>>,
    /// Timeline: patch merged into the timeline (fps, end, interpolate, audio, …).
    pub timeline: Option<Value>,
    /// Timeline/still: render these panels side by side (default all), or the layout.
    pub panels: Option<Vec<usize>>,
    pub layout: Option<bool>,
}
/// One checked task, ready to become a render job.
pub struct Queued {
    pub name: String,
    pub recipe: render_jobs::Recipe,
    pub destination: PathBuf,
}
/// Read an experiment from a project document or a plain configuration file.
fn read_experiment(path: &std::path::Path) -> Result<Experiment, String> {
    let v: Value = serde_json::from_slice(&fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?).map_err(|e| format!("{}: {e}", path.display()))?;
    let inner = if v["format"] == "dynamics-lab-project" { v["experiment"].clone() } else { v };
    let mut e: Experiment = serde_json::from_value(inner).map_err(|e| format!("{}: not a project or configuration: {e}", path.display()))?;
    e.normalize();
    control::validate(&e)?;
    Ok(e)
}
fn patched<T: Serialize + serde::de::DeserializeOwned>(base: &T, patch: &Value, what: &str) -> Result<T, String> {
    let mut v = serde_json::to_value(base).map_err(|e| e.to_string())?;
    control::merge(&mut v, patch);
    serde_json::from_value(v).map_err(|e| format!("{what}: {e}"))
}
/// `p` relative to `base`, with `.` and `..` folded away (so outputs print cleanly).
fn resolve(base: &std::path::Path, p: &str) -> PathBuf {
    let p = PathBuf::from(p);
    let joined = if p.is_absolute() { p } else { base.join(p) };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}
/// Parse and check a task file against the editor's current state; every task is validated
/// before anything is queued, so a typo in task 7 does not leave tasks 1–6 half-started.
pub fn load(path: &std::path::Path, current: &Experiment, active: usize) -> Result<Vec<Queued>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file: TaskFile = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let dir = if dir.is_absolute() { dir } else { std::env::current_dir().map_err(|e| e.to_string())?.join(dir) };
    let out_dir = file.output_dir.as_deref().map_or(dir.clone(), |o| resolve(&dir, o));
    let base = match &file.project {
        Some(p) => read_experiment(&resolve(&dir, p))?,
        None => current.clone(),
    };
    if file.tasks.is_empty() {
        return Err("The task file has no tasks".into());
    }
    let mut out = vec![];
    for (k, t) in file.tasks.iter().enumerate() {
        let label = t.name.clone().unwrap_or_else(|| format!("task {}", k + 1));
        let q = task(t, &base, active, &dir, &out_dir).map_err(|e| format!("{label}: {e}"))?;
        out.push(Queued { name: label, ..q });
    }
    Ok(out)
}
fn task(t: &Task, base: &Experiment, active: usize, dir: &std::path::Path, out_dir: &std::path::Path) -> Result<Queued, String> {
    if t.output.trim().is_empty() {
        return Err("output is required".into());
    }
    let mut destination = resolve(out_dir, t.output.trim());
    let exp = match &t.project {
        Some(p) => read_experiment(&resolve(dir, p))?,
        None => base.clone(),
    };
    let panel = t.panel.unwrap_or(active.min(exp.views.len().saturating_sub(1)));
    let mut view = exp.views.get(panel).cloned().ok_or_else(|| format!("there is no panel {panel}"))?;
    if let Some(p) = &t.view {
        view = patched(&view, p, "view")?;
    }
    if let Some(p) = &t.detail {
        view.detail = patched(&view.detail, p, "detail")?;
    }
    let d = &mut view.detail;
    if let Some(c) = &t.center {
        d.center = c.clone();
    }
    if let Some(s) = t.span {
        d.set_log10_span(s.log10());
    }
    if let Some(n) = t.iterations {
        d.iterations = n;
    }
    if let Some(a) = t.auto_iterations {
        d.auto_iterations = a;
        d.flight_auto_iterations = a;
    }
    if let Some(s) = t.supersample {
        d.supersample = s.clamp(1, detail::MAX_SAMPLES);
    }
    let size = t.size.unwrap_or([1920, 1080]);
    let target = match (&t.panels, t.layout) {
        (_, Some(true)) => render_png::Target::Layout(exp.layout.clone()),
        (Some(p), _) => render_png::Target::Panels(p.clone()),
        _ => render_png::Target::Panels((0..exp.views.len()).collect()),
    };
    let recipe = match t.kind.as_str() {
        "zoom" | "sequence" => {
            if !view.detail.enabled {
                view.detail.enabled = true;
            }
            if !inspector::dense_applies(&view) {
                return Err("zoom renders need a Mandelbrot or Julia pixel-image view".into());
            }
            let d = &mut view.detail;
            if let Some(c) = &t.target {
                d.target = c.clone();
            } else {
                d.target = d.center.clone();
            }
            d.target_span = match (&t.zoom, t.target_span) {
                (Some(z), _) => d.span / 10f64.powf(crate::tools::dive_decades(z)?),
                (None, Some(s)) => s,
                (None, None) => return Err("give zoom (e.g. \"1e12\") or target_span".into()),
            };
            d.output_size = size;
            d.validate()?;
            let fps = t.fps.unwrap_or(30);
            let seconds = t.seconds.unwrap_or(10.);
            if !(1..=120).contains(&fps) || !(0.5..=3600.).contains(&seconds) {
                return Err("fps must be 1–120 and seconds 0.5–3600".into());
            }
            let frames = ((seconds * fps as f64).round() as usize).max(2);
            if t.kind == "sequence" {
                d.flight_frames = frames;
                destination.set_extension("");
                render_jobs::Recipe::DenseSequence { start: d.clone(), source: view.settings.source, julia: view.settings.c, frames }
            } else {
                render_png::check_video_size(size)?;
                destination.set_extension("mp4");
                render_jobs::Recipe::Zoom { start: d.clone(), source: view.settings.source, julia: view.settings.c, panel, frames, size, fps }
            }
        }
        "still" => {
            let mut views = exp.views.clone();
            views[panel] = view;
            destination.set_extension("png");
            let target = if t.panels.is_none() && t.layout != Some(true) { render_png::Target::Panels(vec![panel]) } else { target };
            render_jobs::Recipe::Still { views, target, size }
        }
        "timeline" => {
            let mut timeline = exp.timeline.clone();
            let mut views = exp.views.clone();
            views[panel] = view;
            if let Some(p) = &t.timeline {
                timeline = patched(&timeline, p, "timeline")?;
            }
            if let Some(keys) = &t.keyframes {
                // Serialise each base view once, not once per keyframe (song videos have
                // thousands of keys).
                let bases = views.iter().map(|v| serde_json::to_value(v).map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>()?;
                timeline.keys = keys
                    .iter()
                    .map(|k| {
                        let frame = k["frame"].as_u64().ok_or("each keyframe needs a frame")? as usize;
                        let patches = k["views"].as_array().map(Vec::as_slice).unwrap_or_default();
                        let views = views
                            .iter()
                            .zip(&bases)
                            .enumerate()
                            .map(|(i, (v, base))| match patches.get(i) {
                                None => Ok(v.clone()),
                                Some(p) => {
                                    let mut merged = base.clone();
                                    control::merge(&mut merged, p);
                                    serde_json::from_value(merged).map_err(|e| format!("keyframe view: {e}"))
                                }
                            })
                            .collect::<Result<Vec<_>, String>>()?;
                        Ok(timeline::Key { frame, views })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                timeline.keys.sort_by_key(|k| k.frame);
                // The animation ends at the last keyframe unless the file sets an end.
                if let Some(last) = timeline.keys.last() {
                    let explicit = t.timeline.as_ref().is_some_and(|p| p.get("end").is_some());
                    timeline.end = if explicit { timeline.end.max(last.frame) } else { last.frame };
                }
            }
            if let Some(f) = t.fps {
                timeline.fps = f;
            }
            if timeline.keys.is_empty() {
                return Err("the timeline has no keyframes".into());
            }
            let [first, last] = t.frames.unwrap_or([0, timeline.end]);
            destination.set_extension("mp4");
            render_jobs::Recipe::Timeline { timeline, views, target, size, first, last }
        }
        other => return Err(format!("unknown type \"{other}\" (zoom, still, timeline or sequence)")),
    };
    recipe.validate()?;
    Ok(Queued { name: String::new(), recipe, destination })
}
/// An example task file to start from.
pub fn example() -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "output_dir": "renders",
        "tasks": [
            {"name": "seahorse dive", "type": "zoom", "output": "seahorse.mp4",
             "center": ["-0.75", "0"], "span": 3.5,
             "target": ["-0.743643887037158704752191506114774", "0.131825904205311970493132056385139"],
             "zoom": "1e12", "seconds": 20, "fps": 30, "size": [1920, 1080], "supersample": 1, "auto_iterations": true,
             "detail": {"palette": "Carnival", "palette_scale": 0.025, "relative_colour": true, "relief": 0.6, "edges": 0.35}},
            {"name": "poster", "type": "still", "output": "poster.png", "size": [3840, 2160],
             "view": {"settings": {"source": "Mandelbrot"}, "detail": {"enabled": true, "center": ["-0.75", "0"], "span": 3.2}}},
            {"name": "frames for compositing", "type": "sequence", "output": "elephant-frames",
             "target": ["0.2925755", "-0.0149977"], "center": ["-0.75", "0"], "span": 3.5, "zoom": "1e6", "seconds": 4, "fps": 24, "size": [1280, 720]}
        ]
    }))
    .unwrap()
}

impl App {
    /// File → Render tasks: load a task file, see the queue and what happened.
    pub fn tasks_window(&mut self, ctx: &egui::Context) {
        if !self.tasks_open {
            return;
        }
        let mut open = true;
        let mut queue = false;
        let mut write_example = false;
        egui::Window::new("Render tasks").open(&mut open).default_width(560.).show(ctx, |ui| {
            theme::note(ui, "A task file lists renders to make: zoom videos, stills, timelines and PNG sequences, each with its output name, size, zoom, views and keyframes. Every task is checked before any is queued; they render one after another. From a terminal: dynamics-lab --render FILE (uses this app when it is open with MCP on).");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.tasks_path).hint_text("path to tasks.json").desired_width(360.));
                if ui.add_enabled(!self.tasks_path.trim().is_empty(), theme::action("⏵ Queue")).clicked() {
                    queue = true;
                }
            });
            if ui.button("Write an example task file…").on_hover_text("Saves tasks-example.json in exports and fills in its path").clicked() {
                write_example = true;
            }
            ui.separator();
            match &self.render_ui.job {
                Some(j) => {
                    ui.label(format!("Rendering: {} → {}", j.label, j.destination.display()));
                    ui.add(egui::ProgressBar::new(j.progress.load(std::sync::atomic::Ordering::Relaxed) as f32 / j.total.max(1) as f32));
                }
                None => {
                    ui.label("Nothing rendering.");
                }
            }
            if !self.render_queue.is_empty() {
                ui.label(egui::RichText::new(format!("Queued ({})", self.render_queue.len())).strong());
                let mut remove = None;
                for (k, q) in self.render_queue.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}. {} · {} · {} frames → {}", k + 1, q.name, q.recipe.label(), q.recipe.count(), q.destination.display()));
                        if ui.small_button("✕").clicked() {
                            remove = Some(k);
                        }
                    });
                }
                if let Some(k) = remove {
                    self.render_queue.remove(k);
                }
            }
            if !self.render_queue_log.is_empty() {
                ui.collapsing("History", |ui| {
                    for l in self.render_queue_log.iter().rev().take(50) {
                        ui.label(egui::RichText::new(l).small());
                    }
                });
            }
        });
        if write_example {
            let p = crate::root().join("tasks-example.json");
            match fs::create_dir_all(crate::root()).and_then(|_| fs::write(&p, example())) {
                Ok(()) => self.tasks_path = p.display().to_string(),
                Err(e) => self.toast_error(e.to_string()),
            }
        }
        if queue {
            let p = PathBuf::from(self.tasks_path.trim().trim_matches('"'));
            match self.queue_task_file(&p) {
                Ok(n) => self.toast(format!("Queued {n} render task(s)")),
                Err(e) => self.toast_error(e),
            }
        }
        if !open {
            self.tasks_open = false;
        }
    }
    /// Load a task file and queue its renders (they start one after another).
    pub fn queue_task_file(&mut self, path: &std::path::Path) -> Result<usize, String> {
        let tasks = load(path, &self.experiment, self.active)?;
        let n = tasks.len();
        self.render_queue.extend(tasks);
        self.start_next_queued();
        Ok(n)
    }
    /// Start the next queued render when nothing is rendering.
    pub fn start_next_queued(&mut self) {
        while self.render_ui.job.is_none() && !self.render_queue.is_empty() {
            let q = self.render_queue.remove(0);
            let name = q.name.clone();
            match self.start_persistent_render(q.recipe, q.destination) {
                Ok(()) => {
                    self.render_queue_log.push(format!("started: {name}"));
                    return;
                }
                Err(e) => {
                    self.render_queue_log.push(format!("failed: {name}: {e}"));
                    self.toast_error(format!("{name}: {e}"));
                }
            }
        }
    }
}
/// Run a task file without a window (no running app to hand it to): each task becomes a
/// render job processed here, with progress on stdout. Returns when all are done.
pub fn headless(path: &std::path::Path) -> Result<(), String> {
    let base = Experiment::default();
    let tasks = load(path, &base, 0)?;
    let scratch = render_jobs::default_scratch();
    let n = tasks.len();
    let mut failed = 0;
    for (k, q) in tasks.into_iter().enumerate() {
        println!("[{}/{n}] {} → {}", k + 1, q.name, q.destination.display());
        let checkpoint = render_jobs::create(&scratch, q.recipe, q.destination)?;
        let worker = render_jobs::spawn(checkpoint)?;
        let mut last = usize::MAX;
        let result = loop {
            match worker.rx.recv_timeout(std::time::Duration::from_millis(500)) {
                Ok(r) => break r,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let done = worker.progress.load(std::sync::atomic::Ordering::Relaxed);
                    if done != last {
                        last = done;
                        println!("    {done}/{} frames", worker.total);
                    }
                }
                Err(_) => break Err("render worker stopped unexpectedly".into()),
            }
        };
        match result {
            Ok(m) => println!("    {m}"),
            Err(e) => {
                failed += 1;
                eprintln!("    failed: {e}");
            }
        }
    }
    if failed > 0 { Err(format!("{failed} of {n} tasks failed")) } else { Ok(()) }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn documented_example_loads_every_type() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/render-tasks-example.json");
        let q = load(&path, &Experiment::default(), 0).unwrap();
        let kinds: Vec<&str> = q.iter().map(|q| q.recipe.label()).collect();
        assert_eq!(kinds, ["Zoom MP4", "PNG", "Zoom PNG sequence", "Timeline MP4"]);
        let render_jobs::Recipe::Timeline { timeline, first, last, .. } = &q[3].recipe else { panic!() };
        assert_eq!((timeline.keys.len(), *first, *last), (2, 0, 90));
    }
    #[test]
    fn example_task_file_parses_into_checked_jobs() {
        let dir = std::env::temp_dir().join(format!("dl-tasks-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tasks.json");
        fs::write(&path, example()).unwrap();
        let q = load(&path, &Experiment::default(), 0).unwrap();
        assert_eq!(q.len(), 3);
        assert!(matches!(q[0].recipe, render_jobs::Recipe::Zoom { frames: 600, .. }));
        assert_eq!(q[0].destination, dir.join("renders").join("seahorse.mp4"));
        assert!(matches!(q[1].recipe, render_jobs::Recipe::Still { .. }));
        assert!(matches!(q[2].recipe, render_jobs::Recipe::DenseSequence { frames: 96, .. }));
        // Errors name the task and stop everything being queued.
        fs::write(&path, r#"{"tasks":[{"type":"zoom","output":"a.mp4"},{"type":"warp","output":"b"}]}"#).unwrap();
        let e = load(&path, &Experiment::default(), 0).err().unwrap();
        assert!(e.starts_with("task 1:"), "{e}");
        let _ = fs::remove_dir_all(dir);
    }
}
