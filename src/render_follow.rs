//! Follow the latest committed export PNG in the editor without mutating the editor's math
//! or the immutable render recipe. Loading happens off the UI thread, one image at a time.
use crate::*;
use std::sync::atomic::Ordering;

pub struct Loaded {
    pub ordinal: usize,
    pub image: egui::ColorImage,
    pub caption: String,
}
#[derive(Default)]
pub struct Follow {
    source: Option<PathBuf>,
    pub panel: usize,
    requested: Option<usize>,
    pending: Option<mpsc::Receiver<Result<Loaded, String>>>,
    pub image: Option<egui::ColorImage>,
    texture: Option<egui::TextureHandle>,
    pub ordinal: Option<usize>,
    pub caption: String,
    pub error: String,
}
impl Follow {
    fn source(&mut self, path: &std::path::Path, panel: usize) {
        if self.source.as_deref() != Some(path) {
            *self = Self { source: Some(path.to_path_buf()), panel, ..Default::default() };
        }
    }
    fn request(&mut self, path: PathBuf, count: usize) {
        if self.pending.is_some() || count == 0 || self.requested == Some(count - 1) { return; }
        let ordinal = count - 1;
        self.requested = Some(ordinal);
        let (tx, rx) = mpsc::channel(); self.pending = Some(rx);
        std::thread::spawn(move || { let _ = tx.send(load(&path, ordinal)); });
    }
    fn receive(&mut self, ctx: &egui::Context) {
        let result = self.pending.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Render frame loader stopped".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        });
        if let Some(result) = result {
            self.pending = None;
            match result {
                Ok(frame) => {
                    if let Some(texture) = &mut self.texture {
                        texture.set(frame.image.clone(), crate::sphere::texture_options());
                    } else {
                        self.texture = Some(ctx.load_texture("render-follow", frame.image.clone(), crate::sphere::texture_options()));
                    }
                    self.image = Some(frame.image); self.ordinal = Some(frame.ordinal);
                    self.caption = frame.caption; self.error.clear();
                }
                Err(error) => self.error = error,
            }
        }
        if self.pending.is_some() { ctx.request_repaint_after(std::time::Duration::from_millis(33)); }
    }
}
fn load(path: &std::path::Path, ordinal: usize) -> Result<Loaded, String> {
    let cp = render_jobs::Checkpoint::read(path)?;
    let image = render_jobs::read_completed_frame(path, ordinal)?;
    let position = match &cp.recipe {
        render_jobs::Recipe::Timeline { first, timeline, .. } => format!(" | {:.2}s", (*first + ordinal) as f64 / timeline.fps as f64),
        render_jobs::Recipe::Zoom { fps, .. } => format!(" | {:.2}s", ordinal as f64 / *fps as f64),
        _ => String::new(),
    };
    let caption = format!("Following render | frame {} / {}{} | {}x{}", ordinal + 1, cp.recipe.count(), position, image.size[0], image.size[1]);
    Ok(Loaded { ordinal, image, caption })
}
pub fn sync_awake(app: &mut App) {
    let rendering = app.render_ui.job.is_some() || app.timeline_runtime.rx.is_some()
        || app.panels.iter().any(|p| p.detail.batch_busy);
    app.render_ui.awake.update(app.render_ui.keep_awake, rendering);
}
pub fn poll(app: &mut App, ctx: &egui::Context) {
    sync_awake(app);
    if !app.render_ui.follow_editor {
        app.render_ui.follow = Follow::default(); return;
    }
    let active = app.render_ui.job.as_ref().map(|j| (j.checkpoint.clone(), j.progress.load(Ordering::Relaxed)));
    let source = active.as_ref().map(|(p, _)|p.clone()).or_else(||app.render_ui.follow_checkpoint.clone());
    let Some(source) = source else { return; };
    let follow = &mut app.render_ui.follow;
    follow.source(&source, app.active);
    follow.receive(ctx);
    let count = active.map(|(_, count)| count).or_else(|| {
        // A paused/finished checkpoint is stable: only load it once, rather than rereading it
        // every UI tick. Active jobs supply their atomic progress without filesystem work.
        if follow.requested.is_none() { render_jobs::Checkpoint::read(&source).ok().map(|cp|cp.completed) } else { None }
    });
    if let Some(count) = count { follow.request(source, count); }
    if follow.pending.is_some() { ctx.request_repaint_after(std::time::Duration::from_millis(33)); }
}
pub fn draw(app: &App, painter: &egui::Painter, rect: egui::Rect, panel: usize) -> bool {
    if !app.render_ui.follow_editor || app.render_ui.follow.source.is_none() || app.render_ui.follow.panel != panel { return false; }
    let follow = &app.render_ui.follow;
    painter.rect_filled(rect, 4., egui::Color32::from_rgb(2,4,12));
    if let (Some(texture), Some(image)) = (&follow.texture, &follow.image) {
        let scale = (rect.width() / image.size[0] as f32).min(rect.height() / image.size[1] as f32);
        let display = egui::Rect::from_center_size(rect.center(), egui::vec2(image.size[0] as f32 * scale, image.size[1] as f32 * scale));
        painter.image(texture.id(), display, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.,1.)), Color32::WHITE);
    }
    let caption = if !follow.error.is_empty() { format!("Render follow: {}", follow.error) }
        else if follow.image.is_none() { "Following render | waiting for a completed frame".into() }
        else { follow.caption.clone() };
    let galley = painter.layout_no_wrap(caption, egui::FontId::proportional(12.), Color32::WHITE);
    let pos = rect.left_bottom() + egui::vec2(8., -galley.size().y - 8.);
    painter.rect_filled(egui::Rect::from_min_size(pos - egui::vec2(4.,2.),galley.size()+egui::vec2(8.,4.)), 4.,Color32::from_black_alpha(220));
    painter.galley(pos, galley, Color32::WHITE);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checkpoint(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = root().join(format!("test-smoke/follow-{name}-{stamp}"));
        let timeline = timeline::Timeline { end: 2, ..Default::default() };
        let recipe = render_jobs::Recipe::Timeline { timeline, views: vec![View::default()], target: render_png::Target::Panels(vec![0]), size: [64,36], first: 0, last: 2 };
        render_jobs::create(&dir.join("scratch"), recipe, dir.join("video.mp4")).unwrap()
    }
    fn commit(path: &std::path::Path, ordinal: usize, colour: Color32) {
        let image = egui::ColorImage::filled([64,36], colour);
        bookmarks::save_png(&image, &path.parent().unwrap().join(format!("frame-{ordinal:06}.png"))).unwrap();
        let mut cp = render_jobs::Checkpoint::read(path).unwrap(); cp.completed = ordinal + 1;
        project::atomic_json(path, &cp).unwrap();
    }
    fn wait(app: &mut App, ctx: &egui::Context, ordinal: usize) {
        let start = std::time::Instant::now();
        while app.render_ui.follow.ordinal != Some(ordinal) {
            poll(app, ctx);
            assert!(start.elapsed().as_secs() < 3, "follow stalled: {}", app.render_ui.follow.error);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    #[test]
    fn follows_new_committed_frames_and_toggle_restores_editor_without_changing_math() {
        let path = checkpoint("live");
        commit(&path, 0, Color32::RED);
        let mut app = App::default(); app.render_ui.keep_awake = false;
        app.render_ui.follow_editor = true; app.render_ui.follow_checkpoint = Some(path.clone());
        let before = serde_json::to_string(&app.experiment).unwrap();
        let ctx = egui::Context::default();
        // Paused frames can be followed immediately, before resuming a worker.
        wait(&mut app, &ctx, 0);
        assert_eq!(app.render_ui.follow.image.as_ref().unwrap().size, [64,36]);
        assert_eq!(app.render_ui.follow.image.as_ref().unwrap().pixels[0], Color32::RED);
        let (_tx, rx) = mpsc::channel();
        let progress = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(1));
        app.render_ui.job = Some(render_ui::Job {
            checkpoint: path.clone(), pause: Default::default(), rx, cancel: Default::default(),
            progress: progress.clone(), total: 3, label: "test".into(), preview: Default::default(),
            started: std::time::Instant::now(), destination: path.with_extension("mp4"),
        });
        commit(&path, 1, Color32::GREEN); progress.store(2, Ordering::Relaxed);
        wait(&mut app, &ctx, 1);
        assert_eq!(app.render_ui.follow.image.as_ref().unwrap().pixels[0], Color32::GREEN);
        assert_eq!(serde_json::to_string(&app.experiment).unwrap(), before);
        app.render_ui.follow_editor = false; poll(&mut app, &ctx);
        assert!(app.render_ui.follow.image.is_none());
        assert_eq!(serde_json::to_string(&app.experiment).unwrap(), before);
        app.render_ui.follow_editor = true; wait(&mut app, &ctx, 1);
    }
    #[test]
    fn checkpoint_switch_discards_stale_loading_frame_and_uncommitted_frames_are_rejected() {
        let first = checkpoint("first"); let second = checkpoint("second");
        commit(&first, 0, Color32::RED); commit(&second, 0, Color32::BLUE);
        assert!(render_jobs::read_completed_frame(&first, 1).is_err());
        let mut follow = Follow::default();
        follow.source(&first, 0); follow.request(first, 1);
        follow.source(&second, 0); follow.request(second, 1);
        let ctx = egui::Context::default(); let start = std::time::Instant::now();
        while follow.image.is_none() {
            follow.receive(&ctx);
            assert!(start.elapsed().as_secs() < 3, "{}", follow.error);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(follow.image.as_ref().unwrap().pixels[0], Color32::BLUE);
    }
    #[test]
    fn render_options_persist_without_live_handles_or_preview_payloads() {
        let mut state: render_ui::State = serde_json::from_str("{}").unwrap();
        assert!(state.keep_awake); assert!(!state.follow_editor);
        state.keep_awake = false; state.follow_editor = true;
        let value = serde_json::to_value(&state).unwrap();
        assert!(value.get("awake").is_none() && value.get("follow").is_none());
        let restored: render_ui::State = serde_json::from_value(value).unwrap();
        assert!(!restored.keep_awake && restored.follow_editor);
        assert!(!restored.awake.active() && restored.follow.image.is_none());
    }
}
