//! Full workspace documents and the close/save handshake.
use crate::*;
use std::io::Write;
use std::sync::atomic::Ordering;

#[derive(Default)]
pub struct State {
    pub path: Option<PathBuf>,
    pub jobs: Vec<PathBuf>,
    pub dialog: Option<bool>, // true = Save As, false = Open
    pub draft_path: String,
    pub scratch_draft: String,
    pub settings_open: bool,
    pub close_prompt: bool,
    pub closing: bool,
    pub close_without_save: bool,
    pub allow_close: bool,
    pub close_after_dialog: bool,
    pub error: String,
}
#[derive(Serialize, Deserialize)]
struct PanelUi {
    nav: nav::Mode,
    canvas: [usize; 2],
    editor_open: bool,
    editor_pan: [f32; 2],
    editor_selected: Option<u32>,
    selected: Option<usize>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    format: String,
    schema: u32,
    experiment: Experiment,
    prefs: prefs::Prefs,
    active: usize,
    focus: bool,
    inspector_filter: String,
    projection_window: bool,
    panels: Vec<PanelUi>,
    render_settings: serde_json::Value,
    timeline_settings: (usize, String, [usize; 2], usize, usize),
    bookmarks: serde_json::Value,
    #[serde(default)]
    bookmark_thumbnails: std::collections::BTreeMap<String, Vec<u8>>,
    jobs: Vec<PathBuf>,
}
pub fn atomic_json(path: &std::path::Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let tmp = path.with_extension(format!("{stamp}.partial.json"));
    let result = (|| {
        let f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        // Buffered: serde writes many tiny pieces, and unbuffered each is a system call (a
        // multi-megabyte render checkpoint took seconds per save on Windows).
        let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
        serde_json::to_writer(&mut w, value).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())?;
        let f = w.into_inner().map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        // Rename replaces atomically; a failed replacement never deletes the old document.
        fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
impl App {
    pub fn scratch_path(&self) -> PathBuf {
        if !self.prefs.scratch_location.trim().is_empty() {
            return PathBuf::from(&self.prefs.scratch_location);
        }
        self.project
            .path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.join(".scratch/render-jobs"))
            .unwrap_or_else(render_jobs::default_scratch)
    }
    pub fn save_project_at(&mut self, path: PathBuf) -> Result<(), String> {
        if !path.is_absolute() {
            return Err("Choose an absolute project path".into());
        }
        control::validate(&self.experiment)?;
        let base = path.parent().ok_or("Project path needs a folder")?;
        let r = &self.timeline_runtime;
        let bookmark_thumbnails = self
            .bookmarks
            .bookmarks
            .iter()
            .filter_map(|b| {
                let name = b.thumbnail.as_ref()?;
                let bytes = fs::read(self.bookmarks.thumbnail_path(b)?).ok()?;
                Some((name.clone(), bytes))
            })
            .collect();
        let snapshot = Snapshot {
            format: "dynamics-lab-project".into(),
            schema: 1,
            experiment: self.experiment.clone(),
            prefs: self.prefs.clone(),
            active: self.active,
            focus: self.focus,
            inspector_filter: self.inspector_filter.clone(),
            projection_window: self.projection_window,
            panels: self
                .panels
                .iter()
                .map(|p| PanelUi {
                    nav: p.nav_mode,
                    canvas: p.canvas,
                    editor_open: p.editor.open,
                    editor_pan: [p.editor.pan.x, p.editor.pan.y],
                    editor_selected: p.editor.selected,
                    selected: p.selected,
                })
                .collect(),
            render_settings: serde_json::to_value(&self.render_ui).map_err(|e| e.to_string())?,
            timeline_settings: (r.step, r.video_path.clone(), r.size, r.first, r.last),
            bookmarks: serde_json::to_value(&self.bookmarks).map_err(|e| e.to_string())?,
            bookmark_thumbnails,
            jobs: self
                .project
                .jobs
                .iter()
                .map(|p| p.strip_prefix(base).unwrap_or(p).to_path_buf())
                .collect(),
        };
        atomic_json(&path, &snapshot)?;
        self.remember_project(&path);
        self.project.path = Some(path);
        Ok(())
    }
    pub fn open_project(&mut self, path: PathBuf) -> Result<(), String> {
        if self.rendering_active() || self.project.closing {
            return Err("Pause active renders before opening another project".into());
        }
        let path = if path.is_absolute() {
            path
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(path)
        };
        let mut s: Snapshot = serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Not a project document: {e}"))?;
        if s.format != "dynamics-lab-project" || s.schema != 1 {
            return Err("Unsupported project format/schema".into());
        }
        s.experiment.normalize();
        control::validate(&s.experiment)?;
        let render_settings: render_ui::State =
            serde_json::from_value(s.render_settings).map_err(|e| e.to_string())?;
        let mut bookmarks: bookmarks::Library =
            serde_json::from_value(s.bookmarks).map_err(|e| e.to_string())?;
        if bookmarks.schema != 1
            || bookmarks.bookmarks.iter().any(|b| {
                b.views.is_empty()
                    || b.views.len() > MAX_PANELS
                    || b.views.iter().any(|v| control::validate_view(v).is_err())
            })
        {
            return Err("Invalid project bookmark library".into());
        }
        s.prefs.sanitize();
        let base = path.parent().ok_or("Project path needs a folder")?;
        let assets = base.join(format!(
            ".{}.assets",
            path.file_name().unwrap().to_string_lossy()
        ));
        bookmarks.path = assets.join("bookmarks.json");
        for (name, bytes) in s.bookmark_thumbnails {
            let name_path = std::path::Path::new(&name);
            if name_path.components().count() != 1
                || name_path.file_name().is_none()
                || name.contains(['/', '\\', ':'])
            {
                return Err("Invalid project thumbnail name".into());
            }
            let image = image::load_from_memory(&bytes)
                .map_err(|e| format!("Invalid bookmark thumbnail: {e}"))?;
            if image.width() > 4096 || image.height() > 4096 {
                return Err("Oversized project thumbnail".into());
            }
            let folder = assets.join("bookmark-thumbnails");
            fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            fs::write(folder.join(name), bytes).map_err(|e| e.to_string())?;
        }
        self.timeline_runtime = Default::default();
        self.experiment = s.experiment;
        self.panels = self
            .experiment
            .views
            .iter()
            .map(|_| Panel::default())
            .collect();
        for (p, saved) in self.panels.iter_mut().zip(s.panels) {
            p.nav_mode = saved.nav;
            p.canvas = saved.canvas.map(|n| n.clamp(1, 8192));
            p.editor.open = saved.editor_open;
            p.editor.pan = Vec2::from(saved.editor_pan.map(|n| if n.is_finite() { n } else { 0. }));
            p.editor.selected = saved.editor_selected;
            p.selected = saved.selected;
        }
        self.prefs = s.prefs;
        self.active = s.active.min(self.panel_count() - 1);
        self.focus = false;
        self.focus_request = Some(s.focus);
        self.inspector_filter = s.inspector_filter;
        self.projection_window = s.projection_window;
        self.render_ui = render_settings;
        let r = &mut self.timeline_runtime;
        (r.step, r.video_path, r.size, r.first, r.last) = s.timeline_settings;
        r.step = r.step.clamp(1, 1200);
        r.size = r.size.map(|n| n.clamp(32, 4096));
        r.first = r.first.min(self.experiment.timeline.end);
        r.last = r.last.clamp(r.first, self.experiment.timeline.end);
        self.bookmarks = bookmarks;
        self.project.jobs = s
            .jobs
            .into_iter()
            .map(|p| if p.is_absolute() { p } else { base.join(p) })
            .collect();
        self.remember_project(&path);
        self.project.path = Some(path);
        self.render_ui.jobs_open |= !self.project.jobs.is_empty();
        self.animate = false;
        self.after_load();
        Ok(())
    }
    /// Keep a short list of recent projects (for the Storage view).
    fn remember_project(&mut self, path: &std::path::Path) {
        if cfg!(test) {
            return;
        }
        let s = path.display().to_string();
        let r = &mut self.prefs.recent_projects;
        r.retain(|x| *x != s);
        r.insert(0, s);
        r.truncate(20);
        let _ = self.prefs.save();
    }
    pub fn project_dialog(&mut self, save: bool) {
        self.project.dialog = Some(save);
        self.project.error.clear();
        self.project.draft_path = self
            .project
            .path
            .clone()
            .unwrap_or_else(|| {
                crate::storage::data_dir().join("projects/Untitled.mdyn.json")
            })
            .display()
            .to_string();
    }
    pub fn rendering_active(&self) -> bool {
        self.render_ui.job.is_some()
            || self.timeline_runtime.rx.is_some()
            || self.timeline_runtime.cache_rx.is_some()
            || self.panels.iter().any(|p| p.detail.batch_busy)
    }
    pub fn pause_all_renders(&mut self) {
        if let Some(job) = &self.render_ui.job {
            job.pause.store(true, Ordering::Relaxed);
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.timeline_runtime.pause.store(true, Ordering::Relaxed);
        self.timeline_runtime.cancel.store(true, Ordering::Relaxed);
        self.timeline_runtime
            .cache_cancel
            .store(true, Ordering::Relaxed);
        for p in &self.panels {
            p.detail.batch_cancel.store(true, Ordering::Relaxed);
        }
    }
    pub fn guard_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.project.allow_close
            && (self.rendering_active()
                || self.project.closing
                || self.project.close_prompt
                || self.project.close_after_dialog)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.project.dialog.is_none() {
                self.project.close_prompt = true;
            }
        }
        if self.project.closing {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            if !self.rendering_active() {
                if self.project.close_without_save {
                    self.project.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                if let Some(path) = self.project.path.clone() {
                    match self.save_project_at(path) {
                        Ok(()) => {
                            self.project.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => {
                            self.project.error =
                                format!("Could not save project; window stays open: {e}");
                            self.project.closing = false;
                            self.project.close_prompt = true;
                        }
                    }
                }
            }
        }
    }
    pub fn attach_render_checkpoint(&mut self, path: PathBuf) -> Result<(), String> {
        if !self.project.jobs.contains(&path) {
            self.project.jobs.push(path);
        }
        if let Some(path) = self.project.path.clone() {
            self.save_project_at(path)?;
        }
        Ok(())
    }
    pub fn start_checkpoint(&mut self, path: PathBuf) -> Result<(), String> {
        if self.project.closing {
            return Err("Pausing and saving before closing; no new renders can start".into());
        }
        if self.render_ui.job.is_some() {
            return Err("Pause the current render before resuming another".into());
        }
        self.attach_render_checkpoint(path.clone())?;
        let worker = render_jobs::spawn(path.clone())?;
        self.render_ui.follow_checkpoint = Some(path);
        self.render_ui.job = Some(render_ui::Job::from_worker(worker));
        self.render_ui.status = "Rendering; frames are checkpointed to scratch".into();
        self.render_ui.jobs_open = true;
        crate::render_follow::sync_awake(self);
        Ok(())
    }
    pub fn start_persistent_render(
        &mut self,
        recipe: render_jobs::Recipe,
        destination: PathBuf,
    ) -> Result<(), String> {
        if self.project.closing {
            return Err("Pausing and saving before closing; no new renders can start".into());
        }
        if self.render_ui.job.is_some() {
            return Err("A render is already running".into());
        }
        let destination = if destination.is_absolute() {
            destination
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(destination)
        };
        let path = render_jobs::create(&self.scratch_path(), recipe, destination)?;
        self.start_checkpoint(path)
    }
    /// Find orphan checkpoints after an unsaved session; never starts workers automatically.
    pub fn recover_render_checkpoints(&mut self) {
        if let Ok(entries) = fs::read_dir(self.scratch_path()) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with("job-") {
                    let path = entry.path().join("checkpoint.json");
                    if render_jobs::Checkpoint::read(&path)
                        .is_ok_and(|c| c.status != render_jobs::Status::Complete)
                        && !self.project.jobs.contains(&path)
                    {
                        self.project.jobs.push(path);
                    }
                }
            }
        }
        self.render_ui.jobs_open |= !self.project.jobs.is_empty();
    }
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if app.project.settings_open {
        let mut open = true;
        let mut apply = false;
        egui::Window::new("Render scratch storage").open(&mut open).show(ctx, |ui| {
            ui.label("Scratch folder (empty = beside the saved project)");
            ui.text_edit_singleline(&mut app.project.scratch_draft);
            ui.small(format!("Current: {}",app.scratch_path().display()));
            ui.small("Unsaved projects default to this application's folder on E:. Completed frames and checkpoints are kept here across restarts. Existing jobs keep their original location; changing this path affects new jobs.");
            if ui.button("Apply scratch location").clicked() { apply = true; }
            if !app.project.error.is_empty() { ui.colored_label(theme::ERROR,&app.project.error); }
        });
        app.project.settings_open = open;
        if apply {
            let path = app.project.scratch_draft.trim();
            if !path.is_empty() && !std::path::Path::new(path).is_absolute() {
                app.project.error = "Choose an absolute folder path".into();
            } else {
                let previous = app.prefs.scratch_location.clone();
                app.prefs.scratch_location = path.into();
                let result = fs::create_dir_all(app.scratch_path())
                    .map_err(|e| e.to_string())
                    .and_then(|_| app.prefs.save())
                    .and_then(|_| {
                        if let Some(path) = app.project.path.clone() {
                            app.save_project_at(path)
                        } else {
                            Ok(())
                        }
                    });
                if let Err(e) = result {
                    app.prefs.scratch_location = previous;
                    app.project.error = e;
                } else {
                    app.project.error.clear();
                    app.toast("Scratch location saved; existing checkpoints stay where they are");
                }
            }
        }
    }
    if app.project.close_prompt {
        egui::Window::new("Rendering in progress").collapsible(false).resizable(false).show(ctx, |ui| {
            if app.project.closing {
                ui.spinner(); ui.label(if app.project.close_without_save { "Stopping render workers before closing…" } else { "Pausing render workers and saving project…" });
                ui.small("The interrupted frame may be repeated when you resume.");
                if ui.button("Keep window open").clicked() { app.project.closing = false; app.project.close_without_save = false; app.project.close_prompt = false; }
            } else {
                let saved = app.project.path.is_some();
                ui.label(if saved { "Rendering is in progress. Pause rendering and save this project before closing?" } else { "Rendering is in progress. Save a project with the workspace and paused render state before closing?" });
                if !app.project.error.is_empty() { ui.colored_label(theme::ERROR,&app.project.error); }
                ui.horizontal(|ui| {
                    if ui.button(if saved { "Pause, save and close" } else { "Save Project, pause and close…" }).clicked() {
                        app.project.close_without_save = false;
                        if saved { app.pause_all_renders(); app.project.closing = true; }
                        else { app.project.close_after_dialog = true; app.project_dialog(true); app.project.close_prompt = false; }
                    }
                    if ui.button("Close without saving render").on_hover_text("Stop rendering and close without saving the project. Existing scratch checkpoints are kept; no final video is produced.").clicked() {
                        app.pause_all_renders();
                        app.project.close_without_save = true;
                        app.project.closing = true;
                    }
                    if ui.button(if app.rendering_active() { "Keep rendering" } else { "Keep window open" }).clicked() { app.project.close_prompt = false; app.project.error.clear(); }
                });
            }
        });
    }
    if let Some(save) = app.project.dialog {
        let mut action = 0;
        egui::Window::new(if save { "Save Project As" } else { "Open Project" }).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label("Full workspace project (.mdyn.json)");
            ui.add(egui::TextEdit::singleline(&mut app.project.draft_path).desired_width(560.));
            ui.small("Includes all panels, layout, nodes, timeline, interface settings, bookmarks and render checkpoints. Scratch frames remain in their saved storage folders.");
            if save && std::path::Path::new(&app.project.draft_path).exists() { ui.colored_label(theme::MUTED,"This project file exists and will be replaced."); }
            if !app.project.error.is_empty() { ui.colored_label(theme::ERROR,&app.project.error); }
            ui.horizontal(|ui| {
                if ui.button(if save { "Save Project" } else { "Open Project" }).clicked() { action = 1; }
                if ui.button("Cancel").clicked() { action = 2; }
            });
        });
        if action == 1 {
            let path = PathBuf::from(app.project.draft_path.trim());
            let result = if save {
                app.save_project_at(path)
            } else {
                app.open_project(path)
            };
            match result {
                Ok(()) => {
                    app.project.dialog = None;
                    app.project.error.clear();
                    if app.project.close_after_dialog {
                        app.pause_all_renders();
                        app.project.close_prompt = true;
                        app.project.closing = true;
                        app.project.close_after_dialog = false;
                    } else {
                        app.toast(if save {
                            "Project saved"
                        } else {
                            "Project opened; saved renders can be resumed from Jobs"
                        });
                    }
                }
                Err(e) => app.project.error = e,
            }
        } else if action == 2 {
            app.project.dialog = None;
            app.project.close_after_dialog = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn directory(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = root().join(format!("test-smoke/project-{name}-{stamp}"));
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn full_workspace_roundtrip_and_render_resume_in_new_app() {
        let dir = directory("roundtrip");
        let file = dir.join("workspace.mdyn.json");
        let mut a = App::default();
        a.duplicate_panel(0).unwrap();
        a.active = 1;
        a.experiment.names[1] = "Deep panel".into();
        a.experiment.layout = layout::Grid::new(1, 2, &[1, 0]);
        a.prefs.sidebar_width = 410.;
        a.prefs.timeline_open = false;
        a.panels[1].nav_mode = nav::Mode::Pan;
        a.panels[1].editor.open = true;
        a.panels[1].editor.pan = Vec2::new(13., 29.);
        a.render_ui.zoom_seconds = 18.;
        a.timeline_runtime.step = 7;
        a.experiment.timeline.keys = vec![
            timeline::Key {
                frame: 0,
                views: a.experiment.views.clone(),
            },
            timeline::Key {
                frame: 10,
                views: a.experiment.views.clone(),
            },
        ];
        a.experiment.timeline.frame = 5;
        a.bookmarks.path = dir.join("live/bookmarks.json");
        fs::create_dir_all(dir.join("live/bookmark-thumbnails")).unwrap();
        bookmarks::save_png(
            &egui::ColorImage::filled([8, 8], Color32::RED),
            &dir.join("live/bookmark-thumbnails/marker.png"),
        )
        .unwrap();
        a.bookmarks.bookmarks.push(serde_json::from_value(serde_json::json!({"id":1,"name":"Saved marker","scope":"Panel","panel":1,"views":[a.experiment.views[1]],"created":1,"thumbnail":"marker.png"})).unwrap());
        a.save_project_at(file.clone()).unwrap();
        assert_eq!(a.scratch_path(), dir.join(".scratch/render-jobs"));
        let start = detail::Config {
            enabled: true,
            iterations: 128,
            output_size: [64, 48],
            flight_auto_iterations: false,
            ..Default::default()
        };
        a.start_persistent_render(
            render_jobs::Recipe::DenseSequence {
                start,
                source: Source::Mandelbrot,
                julia: [0., 0.],
                frames: 40,
            },
            dir.join("frames"),
        )
        .unwrap();
        a.pause_all_renders();
        let job = a.render_ui.job.take().unwrap();
        job.rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        a.experiment.views[1].detail.iterations = 4800;
        a.save_project_at(file.clone()).unwrap();
        let expected = serde_json::to_value(&a.experiment).unwrap();
        let saved_job = a.project.jobs[0].clone();
        drop(a);
        let mut b = App::default();
        b.open_project(file).unwrap();
        assert_eq!(b.active, 1);
        assert_eq!(b.experiment.names[1], "Deep panel");
        assert_eq!(b.experiment.layout.cols, 1);
        assert_eq!(b.prefs.sidebar_width, 410.);
        assert!(!b.prefs.timeline_open);
        assert!(b.panels[1].editor.open);
        assert_eq!(b.panels[1].editor.pan, Vec2::new(13., 29.));
        assert_eq!(b.panels[1].nav_mode, nav::Mode::Pan);
        assert_eq!(b.render_ui.zoom_seconds, 18.);
        assert_eq!(b.timeline_runtime.step, 7);
        assert_eq!(b.experiment.views[1].detail.iterations, 4800);
        assert_eq!(serde_json::to_value(&b.experiment).unwrap(), expected);
        assert_eq!(b.bookmarks.bookmarks[0].name, "Saved marker");
        assert!(
            b.bookmarks
                .thumbnail_path(&b.bookmarks.bookmarks[0])
                .unwrap()
                .exists()
        );
        assert!(b.project.jobs[0].is_absolute());
        let cp = render_jobs::Checkpoint::read(&saved_job).unwrap();
        if let render_jobs::Recipe::DenseSequence { start, .. } = cp.recipe {
            assert_eq!(start.iterations, 128);
        } else {
            panic!("wrong recipe");
        }
        b.start_checkpoint(b.project.jobs[0].clone()).unwrap();
        b.render_ui
            .job
            .take()
            .unwrap()
            .rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        assert_eq!(
            render_jobs::Checkpoint::read(&saved_job).unwrap().status,
            render_jobs::Status::Complete
        );
    }
    #[test]
    fn close_is_vetoed_until_save_succeeds_and_failure_keeps_window_open() {
        let mut app = App::default();
        let (_tx, rx) = mpsc::channel();
        app.timeline_runtime.rx = Some(rx);
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let output = ctx.run_ui(input, |_| app.guard_close(&ctx));
        assert!(app.project.close_prompt);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::CancelClose)
        );
        app.pause_all_renders();
        assert!(app.timeline_runtime.pause.load(Ordering::Relaxed));
        app.timeline_runtime.rx = None;
        let dir = directory("close");
        app.project.path = Some(dir.clone()); // replacing a directory must fail safely
        app.project.closing = true;
        let output = ctx.run_ui(Default::default(), |_| app.guard_close(&ctx));
        assert!(!app.project.allow_close);
        assert!(!app.project.error.is_empty());
        assert!(
            !output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
        app.project.path = Some(dir.join("saved.mdyn.json"));
        app.project.closing = true;
        let output = ctx.run_ui(Default::default(), |_| app.guard_close(&ctx));
        assert!(app.project.allow_close);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
        assert!(app.project.path.as_ref().unwrap().exists());
    }
    #[test]
    fn close_without_save_waits_for_workers_and_skips_project_write() {
        let mut app = App::default();
        let dir = directory("close-without-save");
        let path = dir.join("must-not-be-written.mdyn.json");
        app.project.path = Some(path.clone());
        app.project.closing = true;
        app.project.close_without_save = true;
        let (_tx, rx) = mpsc::channel();
        app.timeline_runtime.rx = Some(rx);
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |_| app.guard_close(&ctx));
        assert!(!app.project.allow_close);
        app.timeline_runtime.rx = None;
        let output = ctx.run_ui(Default::default(), |_| app.guard_close(&ctx));
        assert!(app.project.allow_close);
        assert!(!path.exists());
        assert!(output.viewport_output[&egui::ViewportId::ROOT].commands.contains(&egui::ViewportCommand::Close));
    }
    #[test]
    fn project_and_pause_dialogs_draw_with_saved_checkpoints() {
        let dir = directory("dialogs");
        let mut app = App::default();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let path = render_jobs::create(
            &dir.join("scratch"),
            render_jobs::Recipe::Still {
                views: app.experiment.views.clone(),
                target: render_png::Target::Panels(vec![0]),
                size: [64, 48],
            },
            dir.join("still.png"),
        )
        .unwrap();
        app.project.jobs.push(path);
        app.render_ui.jobs_open = true;
        for state in 0..5 {
            app.project.close_prompt = state < 3;
            app.project.closing = state == 2;
            if state > 0 {
                app.project.path = Some(dir.join("test.mdyn.json"));
            }
            if state == 3 {
                app.project_dialog(true);
            }
            if state == 4 {
                app.project.dialog = None;
                app.project.settings_open = true;
            }
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1500., 900.),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |_| {
                dialogs(&mut app, &ctx);
                render_ui::jobs_window(&mut app, &ctx);
            });
            assert!(!output.shapes.is_empty());
        }
    }
}
