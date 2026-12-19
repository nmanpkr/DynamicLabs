//! Restartable exports: immutable render recipes and lossless committed frame checkpoints.
use crate::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone, Serialize, Deserialize)]
pub enum Recipe {
    Timeline {
        timeline: timeline::Timeline,
        views: Vec<View>,
        target: render_png::Target,
        size: [usize; 2],
        first: usize,
        last: usize,
    },
    Zoom {
        start: detail::Config,
        source: Source,
        julia: [f64; 2],
        panel: usize,
        frames: usize,
        size: [usize; 2],
        fps: usize,
    },
    Still {
        views: Vec<View>,
        target: render_png::Target,
        size: [usize; 2],
    },
    DenseSequence {
        start: detail::Config,
        source: Source,
        julia: [f64; 2],
        frames: usize,
    },
    OrbitSequence {
        view: View,
        frames: usize,
    },
}
impl Recipe {
    /// Render frame `k` (for network farm helpers).
    pub(crate) fn render_frame(&self, k: usize, cache: &mut Vec<Option<(Settings, Dataset)>>, cancel: &AtomicBool, log: &mut detail::DiagnosticsLog) -> Result<egui::ColorImage, String> {
        self.render(k, cache, cancel, log)
    }
    /// The editor state this render was made from, applied over `current` views: all views
    /// (and the timeline) for timeline/still renders, the rendered panel's view otherwise.
    /// Returns (views, timeline, panel to make active).
    pub fn setup(&self, current: &[View]) -> (Vec<View>, Option<timeline::Timeline>, usize) {
        let mut views = current.to_vec();
        let put = |views: &mut Vec<View>, i: usize, start: &detail::Config, source: Source, julia: [f64; 2]| {
            while views.len() <= i {
                views.push(views.last().cloned().unwrap_or_default());
            }
            let v = &mut views[i];
            v.detail = start.clone();
            v.detail.enabled = true;
            v.settings.source = source;
            v.settings.c = julia;
        };
        match self {
            Self::Timeline { timeline, views: v, .. } => (v.clone(), Some(timeline.clone()), 0),
            Self::Still { views: v, .. } => (v.clone(), None, 0),
            Self::Zoom { start, source, julia, panel, .. } => {
                put(&mut views, *panel, start, *source, *julia);
                (views, None, *panel)
            }
            Self::DenseSequence { start, source, julia, .. } => {
                put(&mut views, 0, start, *source, *julia);
                (views, None, 0)
            }
            Self::OrbitSequence { view, .. } => {
                if views.is_empty() {
                    views.push(view.clone());
                } else {
                    views[0] = view.clone();
                }
                (views, None, 0)
            }
        }
    }
    pub fn count(&self) -> usize {
        match self {
            Self::Timeline { first, last, .. } => last.saturating_sub(*first) + 1,
            Self::Zoom { frames, .. }
            | Self::DenseSequence { frames, .. }
            | Self::OrbitSequence { frames, .. } => *frames,
            Self::Still { .. } => 1,
        }
    }
    pub fn size(&self) -> [usize; 2] {
        match self {
            Self::Timeline { target, size, .. } | Self::Still { target, size, .. } => {
                target.output_size(*size)
            }
            Self::Zoom { size, .. } => *size,
            Self::DenseSequence { start, .. } => start.output_size,
            Self::OrbitSequence { view, .. } => view.detail.output_size,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Timeline { .. } => "Timeline MP4",
            Self::Zoom { .. } => "Zoom MP4",
            Self::Still { .. } => "PNG",
            Self::DenseSequence { .. } => "Zoom PNG sequence",
            Self::OrbitSequence { .. } => "Orbit PNG sequence",
        }
    }
    pub fn fps(&self) -> Option<usize> {
        match self {
            Self::Timeline { timeline, .. } => Some(timeline.fps),
            Self::Zoom { fps, .. } => Some(*fps),
            _ => None,
        }
    }
    fn sequence(&self) -> bool {
        matches!(
            self,
            Self::DenseSequence { .. } | Self::OrbitSequence { .. }
        )
    }
    fn sequence_metadata(&self, k: usize) -> Result<serde_json::Value, String> {
        match self {
            Self::DenseSequence {
                start,
                source,
                julia,
                frames,
            } => {
                let config = if *frames == 1 {
                    start.clone()
                } else {
                    detail::Plan {
                        start: start.clone(),
                        frames: *frames,
                    }
                    .sample(k)?
                };
                Ok(serde_json::to_value(detail::request(
                    &config,
                    config.output_size,
                    *source,
                    *julia,
                    config.supersample,
                ))
                .map_err(|e| e.to_string())?)
            }
            Self::OrbitSequence { view, frames } => {
                let mut view = view.clone();
                view.yaw +=
                    std::f64::consts::TAU * k as f64 / frames.saturating_sub(1).max(1) as f64;
                serde_json::to_value(view).map_err(|e| e.to_string())
            }
            _ => Err("Not a sequence recipe".into()),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        let count = self.count();
        let [w, h] = self.size();
        if count == 0
            || count > 72000
            || w < 1
            || h < 1
            || w > 16384
            || h > 8192
            || w.saturating_mul(h) > 40_000_000
        {
            return Err("Invalid render checkpoint dimensions/count".into());
        }
        if self.fps().is_some() {
            render_png::check_video_size([w, h])?;
        }
        match self {
            Self::Timeline {
                timeline,
                views,
                target,
                first,
                last,
                ..
            } => {
                timeline.validate()?;
                if first >= last || *last > timeline.end {
                    return Err("Invalid timeline frame range".into());
                }
                if timeline.keys.iter().any(|k| k.views.len() != views.len()) {
                    return Err("Timeline checkpoint panel count mismatch".into());
                }
                target.validate(views.len())?;
                views.iter().try_for_each(control::validate_view)?;
            }
            Self::Still { views, target, .. } => {
                target.validate(views.len())?;
                views.iter().try_for_each(control::validate_view)?;
            }
            Self::Zoom { start, .. } | Self::DenseSequence { start, .. } => start.validate()?,
            Self::OrbitSequence { view, .. } => control::validate_view(view)?,
        }
        Ok(())
    }
    fn render(
        &self,
        k: usize,
        cache: &mut Vec<Option<(Settings, Dataset)>>,
        cancel: &AtomicBool,
        log: &mut detail::DiagnosticsLog,
    ) -> Result<egui::ColorImage, String> {
        match self {
            Self::Timeline {
                timeline,
                views,
                target,
                size,
                first,
                ..
            } => {
                crate::nodes::set_time((first + k) as f64 / timeline.fps.max(1) as f64);
                let sampled = timeline.sample(first + k, views)?;
                render_panels(&sampled, target, *size, cache, cancel, log, first + k)
            }
            Self::Still {
                views,
                target,
                size,
            } => render_panels(views, target, *size, cache, cancel, log, k),
            Self::Zoom {
                start,
                source,
                julia,
                panel,
                frames,
                size,
                ..
            } => {
                if start.exp_strip && matches!(*source, Source::Mandelbrot | Source::Julia) {
                    return strip_frame(start, *source, *julia, *frames, *size, k, cancel);
                }
                let cfg = detail::Plan {
                    start: start.clone(),
                    frames: *frames,
                }
                .sample(k)?;
                Ok(log
                    .render(
                        detail::request(&cfg, *size, *source, *julia, cfg.supersample),
                        k,
                        *panel,
                        cancel,
                    )?
                    .image)
            }
            Self::DenseSequence {
                start,
                source,
                julia,
                frames,
            } => {
                let cfg = if *frames == 1 {
                    start.clone()
                } else {
                    detail::Plan {
                        start: start.clone(),
                        frames: *frames,
                    }
                    .sample(k)?
                };
                Ok(log
                    .render(
                        detail::request(&cfg, cfg.output_size, *source, *julia, cfg.supersample),
                        k,
                        0,
                        cancel,
                    )?
                    .image)
            }
            Self::OrbitSequence { view, frames } => {
                let mut v = view.clone();
                v.yaw += std::f64::consts::TAU * k as f64 / frames.saturating_sub(1).max(1) as f64;
                if cache.is_empty() {
                    cache.push(None);
                }
                timeline::panel_image(&v, v.detail.output_size, &mut cache[0], cancel)
            }
        }
    }
}
fn render_panels(
    views: &[View],
    target: &render_png::Target,
    size: [usize; 2],
    cache: &mut Vec<Option<(Settings, Dataset)>>,
    cancel: &AtomicBool,
    log: &mut detail::DiagnosticsLog,
    frame: usize,
) -> Result<egui::ColorImage, String> {
    cache.resize_with(views.len(), || None);
    render_png::compose(target, size, |i, s| {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        timeline::panel_image_logged(&views[i], s, &mut cache[i], cancel, Some((log, frame, i)))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Validating,
    Rendering,
    Encoding,
    Paused,
    Cancelled,
    Failed,
    Complete,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub schema: u32,
    pub renderer: String,
    pub recipe: Recipe,
    pub destination: PathBuf,
    pub completed: usize,
    pub status: Status,
    pub error: Option<String>,
    /// Total time spent rendering (frames + encoding) across every session of this run, in
    /// seconds. Saved after every frame, so pauses, cancels and restarts keep the total.
    #[serde(default)]
    pub render_seconds: f64,
    /// Number of times this run was started or resumed.
    #[serde(default)]
    pub sessions: u32,
}
/// "1h 02m 03s" style duration.
pub fn hms(secs: f64) -> String {
    let s = secs.max(0.).round() as u64;
    if s >= 3600 {
        format!("{}h {:02}m {:02}s", s / 3600, s % 3600 / 60, s % 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{:.1}s", secs.max(0.))
    }
}
impl Checkpoint {
    /// "total render time 1h 02m 03s over 3 sessions"
    pub fn time_summary(&self) -> String {
        format!("total render time {} over {} session{}", hms(self.render_seconds), self.sessions.max(1), if self.sessions == 1 { "" } else { "s" })
    }
}
/// Render jobs in a scratch folder: (checkpoint path, frames on disk, total frames).
pub fn scratch_jobs(scratch: &std::path::Path) -> Vec<(PathBuf, usize, usize)> {
    let Ok(entries) = fs::read_dir(scratch) else { return Vec::new() };
    let mut jobs: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path().join("checkpoint.json");
            let cp = Checkpoint::read(&path).ok()?;
            let done = fs::read_dir(e.path()).ok()?.flatten().filter(|f| {
                let n = f.file_name();
                let n = n.to_string_lossy();
                n.starts_with("frame-") && n.ends_with(".png") && !n.ends_with(".partial.png")
            }).count();
            Some((path, done, cp.recipe.count()))
        })
        .collect();
    jobs.sort();
    jobs
}
impl Checkpoint {
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        let c: Self = serde_json::from_slice(
            &fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?,
        )
        .map_err(|e| e.to_string())?;
        if c.schema != 1 || c.renderer != disk_cache::RENDER_VERSION {
            return Err(
                "Checkpoint uses an incompatible renderer/schema; retain it and start a new render"
                    .into(),
            );
        }
        c.recipe.validate()?;
        if c.completed > c.recipe.count() {
            return Err("Invalid checkpoint progress".into());
        }
        Ok(c)
    }
}
pub fn default_scratch() -> PathBuf {
    crate::storage::cache_dir().join("render-jobs")
}
pub fn create(
    scratch: &std::path::Path,
    recipe: Recipe,
    destination: PathBuf,
) -> Result<PathBuf, String> {
    recipe.validate()?;
    if !scratch.is_absolute() || !destination.is_absolute() {
        return Err("Scratch and output paths must be absolute".into());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    fs::create_dir_all(scratch).map_err(|e| format!("Cannot create scratch folder: {e}"))?;
    let dir = scratch.join(format!("job-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("checkpoint.json");
    project::atomic_json(
        &path,
        &Checkpoint {
            schema: 1,
            renderer: disk_cache::RENDER_VERSION.into(),
            recipe,
            destination,
            completed: 0,
            status: Status::Paused,
            error: None,
            render_seconds: 0.,
            sessions: 0,
        },
    )?;
    Ok(path)
}
pub struct Worker {
    pub checkpoint: PathBuf,
    pub cancel: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
    pub progress: Arc<AtomicUsize>,
    pub preview: timeline::Preview,
    pub rx: mpsc::Receiver<Result<String, String>>,
    pub total: usize,
    pub destination: PathBuf,
    pub label: String,
}
// One worker across processes: Windows denies a second open, other systems use an advisory file
// lock. Process death releases either one.
fn lease_file(path: &std::path::Path) -> Result<fs::File, String> {
    let busy = |e: &dyn std::fmt::Display| format!("Render checkpoint/output is already in use or unavailable: {e}");
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
        options.open(path).map_err(|e| busy(&e))
    }
    #[cfg(not(windows))]
    loop {
        let file = options.open(path).map_err(|e| busy(&e))?;
        file.try_lock().map_err(|e| busy(&e))?;
        // A finishing worker may have deleted the file between our open and our lock. That lock
        // would guard nothing, so make sure the path still names the file we hold.
        use std::os::unix::fs::MetadataExt;
        let held = file.metadata().map_err(|e| busy(&e))?;
        if fs::metadata(path).is_ok_and(|m| (m.dev(), m.ino()) == (held.dev(), held.ino())) {
            return Ok(file);
        }
    }
}
fn lease(path: &std::path::Path) -> Result<fs::File, String> {
    lease_file(&path.with_file_name("worker.lock"))
}
pub fn spawn(path: PathBuf) -> Result<Worker, String> {
    let guard = lease(&path)?;
    let checkpoint = Checkpoint::read(&path)?;
    if checkpoint.status == Status::Complete {
        return Err("This render is already complete".into());
    }
    let output_lock = checkpoint.destination.with_file_name(format!(
        "{}.render.lock",
        checkpoint
            .destination
            .file_name()
            .ok_or("Output needs a file/folder name")?
            .to_string_lossy()
    ));
    if let Some(parent) = output_lock.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let output_guard = lease_file(&output_lock)?;
    let cancel = Arc::new(AtomicBool::new(false));
    let pause = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(AtomicUsize::new(checkpoint.completed));
    let preview = timeline::Preview::default();
    let (tx, rx) = mpsc::channel();
    let worker = Worker {
        checkpoint: path.clone(),
        cancel: cancel.clone(),
        pause: pause.clone(),
        progress: progress.clone(),
        preview: preview.clone(),
        rx,
        total: checkpoint.recipe.count(),
        destination: checkpoint.destination.clone(),
        label: checkpoint.recipe.label().into(),
    };
    std::thread::spawn(move || {
        let _guard = guard;
        let result = run(&path, checkpoint, &cancel, &pause, &progress, &preview);
        drop(_guard);
        // The lease only matters while this worker runs; don't leave empty lock files beside
        // finished outputs. Windows can only delete the file once it is closed, and refuses if
        // another worker holds it by then. Elsewhere delete it while still locked, so that it
        // cannot be another worker's.
        #[cfg(windows)]
        drop(output_guard);
        let _ = fs::remove_file(&output_lock);
        #[cfg(not(windows))]
        drop(output_guard);
        let _ = tx.send(result);
    });
    Ok(worker)
}
pub(crate) fn frame_path(dir: &std::path::Path, k: usize) -> PathBuf {
    dir.join(format!("frame-{k:06}.png"))
}
/// Only expose fully committed checkpoint frames, never a worker's partial output.
pub(crate) fn read_completed_frame(path: &std::path::Path, ordinal: usize) -> Result<egui::ColorImage, String> {
    let cp = Checkpoint::read(path)?;
    if ordinal >= cp.completed { return Err("That render frame has not completed yet".into()); }
    read_image(&frame_path(path.parent().ok_or("Checkpoint has no folder")?, ordinal), cp.recipe.size())
}
fn read_image(path: &std::path::Path, size: [usize; 2]) -> Result<egui::ColorImage, String> {
    let im = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    if [im.width() as usize, im.height() as usize] != size {
        return Err("Saved render frame has incorrect dimensions".into());
    }
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, im.as_raw()))
}
pub(crate) fn save_image(image: &egui::ColorImage, path: &std::path::Path) -> Result<(), String> {
    // A temporary name unique to this writer: two farm workers that both took over the same
    // abandoned claim may render the same frame, and must not trip over each other's file.
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tmp = path.with_extension(format!("{}-{:?}-{stamp}.partial.png", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    bookmarks::save_png(image, &tmp)?;
    fs::OpenOptions::new()
        .write(true)
        .open(&tmp)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}
/// Seconds without a heartbeat after which a claim from a machine that stopped responding may
/// be taken over. Holders refresh their claim every CLAIM_HEARTBEAT_SECONDS.
const CLAIM_STALE_SECONDS: u64 = 120;
const CLAIM_HEARTBEAT_SECONDS: u64 = 20;
fn host_name() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default()
}
/// Whether a process on this machine is still running (used to free claims left by a crash).
#[cfg(not(windows))]
fn process_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(windows)]
    let out = std::process::Command::new("tasklist").args(["/NH", "/FI", &format!("PID eq {pid}")]).output();
    #[cfg(not(windows))]
    let out = std::process::Command::new("kill").args(["-0", &pid.to_string()]).output();
    match out {
        #[cfg(windows)]
        Ok(o) => String::from_utf8_lossy(&o.stdout).split_whitespace().any(|w| w == pid.to_string()),
        #[cfg(not(windows))]
        Ok(o) => o.status.success(),
        Err(_) => true,
    }
}
/// Ownership of one frame between machines sharing a scratch folder; refreshed by a heartbeat
/// thread and removed on drop.
/// Ownership of one frame between workers sharing a scratch folder; refreshed by a heartbeat
/// thread and removed on drop. On Windows the holder keeps the claim file open without write
/// sharing, so "can someone else open it for writing?" reliably means "the holder has exited"
/// (no process-id guessing, which breaks when Windows reuses a crashed process's id).
pub(crate) struct Claim {
    path: PathBuf,
    done: std::sync::Arc<AtomicBool>,
    /// The open claim file, shared with the heartbeat thread (one handle, closed on drop).
    file: std::sync::Arc<std::sync::Mutex<Option<fs::File>>>,
}
fn open_claim(path: &std::path::Path) -> std::io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(1); // FILE_SHARE_READ only: others may read the owner, not write/delete
    }
    o.open(path)
}
/// Whether the claim's holder is gone (crashed or exited without cleaning up).
fn claim_abandoned(path: &std::path::Path, age: Option<std::time::Duration>) -> bool {
    #[cfg(windows)]
    {
        // Opening for writing only succeeds once no live holder keeps it locked.
        let _ = age;
        fs::OpenOptions::new().write(true).open(path).is_ok()
    }
    #[cfg(not(windows))]
    {
        fs::read_to_string(path).ok().is_some_and(|s| {
            if s.is_empty() {
                return age.is_some_and(|a| a.as_secs() >= 5);
            }
            let mut lines = s.lines();
            lines.next() == Some(host_name().as_str())
                && lines.next().and_then(|p| p.trim().parse().ok()).is_some_and(|pid| !process_alive(pid))
        })
    }
}
impl Claim {
    pub(crate) fn take(dir: &std::path::Path, k: usize) -> Option<Self> {
        let path = dir.join(format!("frame-{k:06}.claim"));
        let create = || {
            use std::io::Write;
            open_claim(&path).map(|mut f| {
                let _ = write!(f, "{}\n{}", host_name(), std::process::id());
                f
            })
        };
        let file = match create() {
            Ok(f) => f,
            Err(_) => {
                let age = fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                let stale = age.is_some_and(|a| a.as_secs() > CLAIM_STALE_SECONDS);
                if !(stale || claim_abandoned(&path, age)) || fs::remove_file(&path).is_err() {
                    return None;
                }
                create().ok()?
            }
        };
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let file = std::sync::Arc::new(std::sync::Mutex::new(Some(file)));
        let (flag, beat) = (done.clone(), file.clone());
        std::thread::spawn(move || {
            let mut ticks = 0;
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(250));
                ticks += 1;
                if ticks % (CLAIM_HEARTBEAT_SECONDS * 4) == 0 {
                    if let Some(f) = beat.lock().unwrap().as_ref() {
                        let _ = f.set_modified(std::time::SystemTime::now());
                    }
                }
            }
        });
        Some(Self { path, done, file })
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        // Close our handle first (it forbids deletion while open), then remove the file.
        self.file.lock().unwrap().take();
        let _ = fs::remove_file(&self.path);
    }
}
/// Farm worker: renders unclaimed frames of a checkpoint in a shared scratch folder until none
/// are left. The machine that owns the job keeps the checkpoint and encodes the result.
/// `rendered` counts frames finished here, for progress display.
pub fn farm(path: &std::path::Path, cancel: &AtomicBool, rendered_here: &AtomicUsize) -> Result<usize, String> {
    let cp = Checkpoint::read(path)?;
    let dir = path.parent().ok_or("Checkpoint has no directory")?;
    let log_dest = dir.join(format!("farm-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let mut log = detail::DiagnosticsLog::create(&log_dest)?;
    let mut cache = Vec::new();
    let mut rendered = 0;
    for k in 0..cp.recipe.count() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let frame = frame_path(dir, k);
        if frame.exists() {
            continue;
        }
        let Some(claim) = Claim::take(dir, k) else { continue };
        if frame.exists() {
            continue;
        }
        let image = cp.recipe.render(k, &mut cache, cancel, &mut log)?;
        save_image(&image, &frame)?;
        drop(claim);
        rendered += 1;
        rendered_here.store(rendered, Ordering::Relaxed);
        eprintln!("farm: frame {k} done ({rendered} rendered here)");
    }
    Ok(rendered)
}
fn run(
    path: &std::path::Path,
    mut cp: Checkpoint,
    cancel: &AtomicBool,
    pause: &AtomicBool,
    progress: &AtomicUsize,
    preview: &timeline::Preview,
) -> Result<String, String> {
    let dir = path.parent().ok_or("Checkpoint has no directory")?;
    let mut log = match detail::DiagnosticsLog::create(&cp.destination) {
        Ok(log) => log,
        Err(error) => {
            cp.status = Status::Failed;
            cp.error = Some(error.clone());
            project::atomic_json(path, &cp)?;
            return Err(error);
        }
    };
    cp.sessions += 1;
    let result = (|| {
        cp.status = Status::Validating;
        project::atomic_json(path, &cp)?;
        // Only a contiguous, decodable prefix is reusable. A torn/corrupt frame is recomputed.
        for k in 0..cp.completed {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            if read_image(&frame_path(dir, k), cp.recipe.size()).is_err() {
                cp.completed = k;
                break;
            }
        }
        progress.store(cp.completed, Ordering::Relaxed);
        cp.status = Status::Rendering;
        cp.error = None;
        project::atomic_json(path, &cp)?;
        let mut cache = Vec::new();
        // Progress is saved after every frame unless a save is slow (>20 ms) and would cost more than ~5% of the time: a
        // long timeline's checkpoint holds every keyframe (megabytes). A resume re-finds
        // finished frames on disk anyway, so a skipped save only loses bookkeeping.
        let (mut saved, mut save_cost) = (std::time::Instant::now(), std::time::Duration::ZERO);
        // Frames may also be rendered by farm workers (`--farm`) sharing this scratch folder:
        // each frame is claimed with an atomically created claim file, so skip frames that
        // already exist or that another machine is working on, then wait for those.
        let mut pending: Vec<usize> = (cp.completed..cp.recipe.count()).collect();
        while !pending.is_empty() {
            let mut waiting = Vec::new();
            for &k in &pending {
                if cancel.load(Ordering::Relaxed) {
                    project::atomic_json(path, &cp)?;
                    return Err("Cancelled".into());
                }
                let frame = frame_path(dir, k);
                if read_image(&frame, cp.recipe.size()).is_ok() {
                    continue;
                }
                let Some(claim) = Claim::take(dir, k) else {
                    waiting.push(k);
                    continue;
                };
                // A farm worker may have finished between the check and the claim.
                if read_image(&frame, cp.recipe.size()).is_ok() {
                    continue;
                }
                log.write(serde_json::json!({"event":"frame_sample","frame":k}))?;
                let frame_started = std::time::Instant::now();
                let image = cp.recipe.render(k, &mut cache, cancel, &mut log);
                // Time spent counts even if this frame was interrupted.
                cp.render_seconds += frame_started.elapsed().as_secs_f64();
                let image = match image {
                    Ok(image) => image,
                    Err(e) => {
                        project::atomic_json(path, &cp)?;
                        return Err(e);
                    }
                };
                if cancel.load(Ordering::Relaxed) {
                    project::atomic_json(path, &cp)?;
                    return Err("Cancelled".into());
                }
                save_image(&image, &frame)?;
                drop(claim);
                if let Ok(mut slot) = preview.lock() {
                    let w = 320.min(image.size[0]);
                    *slot = Some(render_png::resize(
                        &image,
                        [w, (image.size[1] * w / image.size[0]).max(1)],
                    ));
                }
                // Advance the contiguous prefix (counting frames from other machines too).
                while cp.completed < cp.recipe.count() && frame_path(dir, cp.completed).exists() {
                    cp.completed += 1;
                }
                if save_cost < std::time::Duration::from_millis(20) || saved.elapsed() >= save_cost * 20 {
                    let started = std::time::Instant::now();
                    project::atomic_json(path, &cp)?;
                    save_cost = started.elapsed();
                    saved = std::time::Instant::now();
                }
                progress.store(cp.completed, Ordering::Relaxed);
            }
            if !waiting.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            pending = waiting;
            while cp.completed < cp.recipe.count() && read_image(&frame_path(dir, cp.completed), cp.recipe.size()).is_ok() {
                cp.completed += 1;
            }
            progress.store(cp.completed, Ordering::Relaxed);
        }
        cp.completed = cp.recipe.count();
        project::atomic_json(path, &cp)?;
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        if let Some(fps) = cp.recipe.fps() {
            cp.status = Status::Encoding;
            project::atomic_json(path, &cp)?;
            let encode_started = std::time::Instant::now();
            let encoded = timeline::encode_video(
                &cp.destination,
                cp.recipe.size(),
                fps,
                cp.recipe.count(),
                cancel,
                &AtomicUsize::new(0),
                Some(preview),
                |k| read_image(&frame_path(dir, k), cp.recipe.size()),
            );
            cp.render_seconds += encode_started.elapsed().as_secs_f64();
            match (encoded, &cp.recipe) {
                (Ok(msg), Recipe::Timeline { timeline: t, first, .. }) if t.audio.is_some() => {
                    crate::audio::mux(&cp.destination.with_extension("mp4"), std::path::Path::new(t.audio.as_ref().unwrap()), *first as f64 / fps as f64).map(|()| format!("{msg} (with audio)"))
                }
                (r, _) => r,
            }
        } else if cp.recipe.sequence() {
            fs::create_dir_all(&cp.destination).map_err(|e| e.to_string())?;
            for k in 0..cp.recipe.count() {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled".into());
                }
                let dest = cp.destination.join(format!("frame-{k:05}.png"));
                let tmp = dest.with_extension("partial.png");
                fs::copy(frame_path(dir, k), &tmp).map_err(|e| e.to_string())?;
                fs::rename(tmp, &dest).map_err(|e| e.to_string())?;
                project::atomic_json(
                    &dest.with_extension("json"),
                    &cp.recipe.sequence_metadata(k)?,
                )?;
            }
            project::atomic_json(
                &cp.destination.join("render.json"),
                &serde_json::json!({"recipe":cp.recipe,"frames":cp.completed,"renderer":cp.renderer,"render_seconds":cp.render_seconds,"sessions":cp.sessions}),
            )?;
            Ok(format!(
                "Rendered {} frames to {}",
                cp.completed,
                cp.destination.display()
            ))
        } else {
            if let Some(parent) = cp.destination.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let image = read_image(&frame_path(dir, 0), cp.recipe.size())?;
            // Embed exactly how the image was made, so it can be reproduced or cited.
            let meta = [
                ("Software", format!("Dynamics Lab {}", env!("CARGO_PKG_VERSION"))),
                ("dynamics-lab:renderer", disk_cache::RENDER_VERSION.to_string()),
                ("dynamics-lab:recipe", serde_json::to_string(&cp.recipe).map_err(|e| e.to_string())?),
            ];
            let tmp = cp.destination.with_extension("partial.png");
            crate::bookmarks::save_png_with_metadata(&image, &tmp, &meta)?;
            fs::rename(&tmp, &cp.destination).map_err(|e| e.to_string())?;
            let [w, h] = image.size;
            Ok(format!("Saved {w}×{h} PNG to {}", cp.destination.display()))
        }
    })();
    cp.status = if result.is_ok() {
        Status::Complete
    } else if cancel.load(Ordering::Relaxed) {
        if pause.load(Ordering::Relaxed) {
            Status::Paused
        } else {
            Status::Cancelled
        }
    } else {
        Status::Failed
    };
    cp.error = result.as_ref().err().cloned();
    project::atomic_json(path, &cp)?;
    // The output is written: drop the scratch frames (gigabytes for long videos). The
    // checkpoint stays, so the setup can still be reopened.
    if cp.status == Status::Complete && !cfg!(test) {
        for k in 0..cp.recipe.count() {
            let _ = fs::remove_file(frame_path(dir, k));
        }
    }
    let result = if cp.status == Status::Paused {
        Ok(format!(
            "Render paused; {}/{} frames saved; {} so far",
            cp.completed,
            cp.recipe.count(),
            cp.time_summary()
        ))
    } else if cp.status == Status::Complete {
        result.map(|m| format!("{m} ({})", cp.time_summary()))
    } else {
        result
    };
    log.finish(result)
}

/// One frame of an exponential-strip zoom. The strip (with its band cache) persists across
/// frames of the same flight; a different flight replaces it.
fn strip_frame(start: &detail::Config, source: Source, julia: [f64; 2], frames: usize, size: [usize; 2], k: usize, cancel: &AtomicBool) -> Result<egui::ColorImage, String> {
    static STRIP: std::sync::Mutex<Option<(String, crate::expmap::Strip)>> = std::sync::Mutex::new(None);
    let key = format!("{}|{frames}|{size:?}", serde_json::to_string(start).unwrap_or_default());
    let mut slot = STRIP.lock().map_err(|_| "Strip cache poisoned")?;
    if slot.as_ref().is_none_or(|(k2, _)| *k2 != key) {
        *slot = Some((key, crate::expmap::Strip::new(start, source, julia, frames, size)?));
    }
    slot.as_mut().unwrap().1.frame(k, cancel)
}
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    /// A small dense-sequence job (96×64) in `dir/scratch`, for farm tests.
    pub fn small_job(dir: &std::path::Path, frames: usize) -> PathBuf {
        let mut start = detail::Config { enabled: true, iterations: 256, output_size: [96, 64], flight_auto_iterations: false, ..Default::default() };
        start.target = start.center.clone();
        start.target_span = start.span;
        create(&dir.join("scratch"), Recipe::DenseSequence { start, source: Source::Mandelbrot, julia: [0., 0.], frames }, dir.join("sequence")).unwrap()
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
        let p = root().join(format!("test-smoke/resume-{name}-{stamp}"));
        fs::create_dir_all(&p).unwrap();
        p
    }
    fn recipe(frames: usize) -> Recipe {
        let mut start = detail::Config {
            enabled: true,
            iterations: 256,
            output_size: [96, 64],
            flight_auto_iterations: false,
            ..Default::default()
        };
        start.target = start.center.clone();
        start.target_span = start.span;
        Recipe::DenseSequence {
            start,
            source: Source::Mandelbrot,
            julia: [0., 0.],
            frames,
        }
    }
    #[test]
    fn subprocess_render_worker() {
        let Some(path) = std::env::var_os("DYNAMICS_TEST_CRASH_CHECKPOINT") else {
            return;
        };
        let worker = spawn(PathBuf::from(path)).unwrap();
        let started = std::time::Instant::now();
        while worker.progress.load(Ordering::Relaxed) < 2 {
            assert!(started.elapsed().as_secs() < 120);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // Abrupt child process exit: no worker join or orderly manifest/status update.
        std::process::exit(0);
    }
    /// One-off: build the full-set → 1e-277 minibrot zoom job (5:00 at 640×480, 30 fps).
    #[test]
    #[ignore]
    fn make_2010_match_job() {
        let tgt: serde_json::Value = serde_json::from_str(&fs::read_to_string(std::env::var("TARGET_IN").unwrap()).unwrap()).unwrap();
        let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|s| s.parse().ok()).unwrap_or(d);
        let (w, h, frames, ss) = (env("W", 640), env("H", 480), env("FRAMES", 9000), env("SS", 1));
        let mut start = detail::Config {
            enabled: true,
            iterations: 2000,
            output_size: [w, h],
            supersample: ss,
            flight_auto_iterations: true,
            palette: detail::Palette::Aurora,
            log_colour: true,
            relief: 0.5,
            edges: 0.3,
            palette_scale: 0.05,
            ..Default::default()
        };
        start.reset_full_view(w as f64 / h as f64, false);
        start.target = [tgt["re"].as_str().unwrap().into(), tgt["im"].as_str().unwrap().into()];
        start.target_span = 10f64.powf(tgt["size_log10"].as_f64().unwrap() + 6f64.log10());
        let recipe = Recipe::Zoom { start, source: Source::Mandelbrot, julia: [0., 0.], panel: 0, frames, size: [w, h], fps: 30 };
        let path = create(&default_scratch(), recipe, PathBuf::from(std::env::var("DEST").unwrap())).unwrap();
        println!("CHECKPOINT {}", path.display());
    }
    #[test]
    #[ignore]
    fn preview_job_frames() {
        let cp = Checkpoint::read(std::path::Path::new(&std::env::var("CP").unwrap())).unwrap();
        let out = PathBuf::from(std::env::var("OUT").unwrap());
        let mut log = detail::DiagnosticsLog::create(&out.join("preview")).unwrap();
        for k in std::env::var("FRAMES").unwrap().split(',').map(|s| s.parse::<usize>().unwrap()) {
            let t = std::time::Instant::now();
            let img = cp.recipe.render(k, &mut Vec::new(), &AtomicBool::new(false), &mut log).unwrap();
            eprintln!("frame {k}: {:?}", t.elapsed());
            crate::bookmarks::save_png(&img, &out.join(format!("preview-{k}.png"))).unwrap();
        }
    }
    #[test]
    #[ignore]
    fn truth_pixel() {
        use crate::big::Big;
        let cp = Checkpoint::read(std::path::Path::new(&std::env::var("CP").unwrap())).unwrap();
        let Recipe::Zoom { start, frames, .. } = &cp.recipe else { panic!() };
        let k: usize = std::env::var("FRAME").unwrap().parse().unwrap();
        let cfg = detail::Plan { start: start.clone(), frames: *frames }.sample(k).unwrap();
        let l = cfg.log10_span();
        let n = crate::big::limbs_for_log10(l - 12.);
        for (px, py) in [(500usize, 400usize), (100, 100), (600, 300)] {
            let span = 10f64.powf(l);
            let dx = ((px as f64 + 0.5) / 640. - 0.5) * span;
            let dy = (0.5 - (py as f64 + 0.5) / 480.) * span * 0.75;
            let cr = Big::parse(&cfg.center[0], n).unwrap().add(&Big::from_f64(dx, n), n);
            let ci = Big::parse(&cfg.center[1], n).unwrap().add(&Big::from_f64(dy, n), n);
            let (mut zr, mut zi) = (Big::zero(), Big::zero());
            let mut esc = None;
            for it in 0..200_000 {
                let (r, i) = (zr.to_f64(), zi.to_f64());
                if r * r + i * i > 4. { esc = Some(it); break; }
                let nr = zr.mul(&zr, n).sub(&zi.mul(&zi, n), n).add(&cr, n);
                zi = zr.mul(&zi, n).mul_pow2(1, n).add(&ci, n);
                zr = nr;
            }
            eprintln!("frame {k} pixel ({px},{py}): escape {esc:?}");
        }
    }
    #[test]
    fn png_metadata_round_trips() {
        let img = egui::ColorImage::new([3, 2], vec![egui::Color32::RED; 6]);
        let dir = directory("pngmeta");
        let p = dir.join("m.png");
        crate::bookmarks::save_png_with_metadata(&img, &p, &[("dynamics-lab:recipe", "{\"center\":[\"-0.75\",\"0.1\"]}".into()), ("Software", "x".into())]).unwrap();
        let bytes = fs::read(&p).unwrap();
        let text = crate::bookmarks::png_text(&bytes);
        assert_eq!(text[0], ("dynamics-lab:recipe".into(), "{\"center\":[\"-0.75\",\"0.1\"]}".into()));
        // Still a valid PNG with the same pixels.
        assert_eq!(read_image(&p, [3, 2]).unwrap().pixels, img.pixels);
    }
    #[test]
    fn job_setup_restores_the_rendered_view() {
        let mut start = detail::Config { enabled: true, ..Default::default() };
        start.center = ["-0.75".into(), "0.1".into()];
        start.target = ["-0.7436".into(), "0.1318".into()];
        let r = Recipe::Zoom { start: start.clone(), source: Source::Julia, julia: [0.3, 0.5], panel: 2, frames: 10, size: [64, 48], fps: 30 };
        let (views, timeline, panel) = r.setup(&[View::default()]);
        assert_eq!((views.len(), panel, timeline.is_none()), (3, 2, true));
        assert_eq!(views[2].detail.target, start.target);
        assert_eq!((views[2].settings.source, views[2].settings.c), (Source::Julia, [0.3, 0.5]));
    }
    /// One-off: audio-reactive Sierpinski zoom driven by a song (SONG, POINT file, W/H/SS env).
    /// PREVIEW=frames renders those frames as PNGs instead of creating a job.
    #[test]
    #[ignore]
    fn make_audio_demo_job() {
        let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|s| s.parse().ok()).unwrap_or(d);
        let song = std::env::var("SONG").unwrap();
        let koch = std::env::var("SOURCE").is_ok_and(|s| s == "koch");
        let lace = std::env::var("SOURCE").is_ok_and(|s| s == "lace");
        let (w, h, ss) = (env("W", 1280), env("H", 720), env("SS", 2));
        let mut v = View::default();
        if lace {
            // Lace snowflake: 7-copy IFS with equal weights, zooming into its centre (the central
            // copy's fixed point), rendered by the deep chaos game.
            crate::presets::select_source(&mut v, Source::Mandelbrot);
            let mut s = crate::ifs::preset("Koch snowflake (7 copies)").unwrap();
            s.density = env("DENSITY", 50) as f64;
            s.smooth = env("SMOOTH", 5) as f64;
            s.gamma = 1.4;
            s.background = [2, 4, 12];
            v.detail.ifs = Some(s);
            v.detail.enabled = true;
            v.detail.center = ["0".into(), "0".into()];
            v.detail.set_log10_span(3.9f64.log10());
        } else if koch {
            crate::presets::select_source(&mut v, Source::KochSnowflake);
            v.detail.center = crate::koch::target_point(160);
            v.detail.set_log10_span(1.9f64.log10());
        } else {
            let point = fs::read_to_string(std::env::var("POINT").unwrap()).unwrap();
            let mut lines = point.lines();
            let (px, py) = (lines.next().unwrap().trim().to_string(), lines.next().unwrap().trim().to_string());
            crate::presets::select_source(&mut v, Source::SierpinskiTriangle);
            v.detail.center = [px, py];
            v.detail.set_log10_span(0.2f64.log10());
        }
        v.detail.iterations = 100_000;
        v.detail.output_size = [w, h];
        v.detail.supersample = ss;
        v.detail.palette = detail::Palette::Aurora;
        if koch {
            // Icy blues only, so every level and the audio colour drift stay blue.
            let s = |at: f64, rgb: [u8; 3]| detail::Stop { at, rgb };
            v.detail.palette = detail::Palette::Custom;
            v.detail.gradient = vec![s(0., [6, 14, 48]), s(0.25, [24, 78, 170]), s(0.5, [90, 175, 240]), s(0.72, [215, 240, 255]), s(0.88, [60, 130, 215])];
        }
        let f = crate::audio::features(std::path::Path::new(&song), 30).unwrap();
        let frames = (f.seconds * 30.).floor() as usize;
        let mut timeline = timeline::Timeline { fps: 30, end: frames - 1, audio: Some(song.clone()), ..Default::default() };
        let m = |source, target, amount, offset, release| crate::audio::Modulator { source, target, amount, offset, release, ..Default::default() };
        use crate::audio::{Signal::*, Target::*};
        // Steady zoom (≈ 33 decades over the song); audio drives a beat kick and light/colour
        // effects; the palette drifts slowly.
        timeline.mods = vec![
            // Steady zoom; audio only moves colour, smoothly.
            // Steady zoom; each band colours its own part of the image (by brightness) and
            // lingers differently: bass swells slowly in the dark pools, treble sparkles fast.
            // Whole snowflake first: a very slow drift for ~20 s, then ease into the normal zoom.
            m(Time, ZoomSpeed, 0., 0.02, 0.),
            crate::audio::Modulator { from: 20., ease: 4., ..m(Time, ZoomSpeed, 0., 0.25, 0.) },
            // Bass and mids send waves of colour out through the lace; treble tings flash the
            // brightest points briefly.
            crate::audio::Modulator { attack: 0.05, speed: 0.3, fade: 2.0, ..m(Bass, RippleLow, 0.8, 0., 0.4) },
            crate::audio::Modulator { attack: 0.03, speed: 0.55, fade: 1.0, ..m(Mid, RippleMid, 0.6, 0., 0.25) },
            crate::audio::Modulator { attack: 0., gate: 0.25, curve: 1.5, ..m(Treble, GlowHigh, 0.9, 0., 0.12) },
        ];
        if let Ok(name) = std::env::var("PRESET") {
            timeline.mods = crate::audio::presets().into_iter().find(|(n, _)| n.to_lowercase().contains(&name.to_lowercase())).expect("preset").1;
        }
        let views = vec![v];
        let last = timeline.sample(frames - 1, &views).unwrap();
        println!("{frames} frames; final span 1e{:.1}", last[0].detail.log10_span());
        if let Ok(list) = std::env::var("PREVIEW") {
            let out = PathBuf::from(std::env::var("OUT").unwrap());
            for k in list.split(',').map(|s| s.parse::<usize>().unwrap()) {
                let sv = timeline.sample(k, &views).unwrap();
                let t0 = std::time::Instant::now();
                // Same path as the real render (panel image + post effects), so previews cannot
                // differ from the job.
                let mut pv = sv[0].clone();
                pv.detail.supersample = ss;
                let img = timeline::panel_image(&pv, [w, h], &mut None, &AtomicBool::new(false)).unwrap();
                println!("frame {k}: span 1e{:.2} in {:?}", sv[0].detail.log10_span(), t0.elapsed());
                crate::bookmarks::save_png(&img, &out.join(format!("audio-demo-{k}.png"))).unwrap();
            }
            return;
        }
        let last = env("LAST", frames - 1).min(frames - 1);
        let recipe = Recipe::Timeline { timeline, views, target: render_png::Target::Panels(vec![0]), size: [w, h], first: 0, last };
        let path = create(&default_scratch(), recipe, PathBuf::from(std::env::var("DEST").unwrap())).unwrap();
        println!("CHECKPOINT {}", path.display());
    }
    #[test]
    fn farm_workers_share_frames_and_owner_finishes() {
        let dir = directory("farm");
        let path = create(&dir.join("scratch"), recipe(12), dir.join("sequence")).unwrap();
        let stop = AtomicBool::new(false);
        // A stale claim from a dead machine is taken over; a fresh foreign claim is left alone.
        let scratch = path.parent().unwrap();
        let stale = scratch.join("frame-000003.claim");
        fs::write(&stale, "dead").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(CLAIM_STALE_SECONDS + 5);
        fs::File::options().write(true).open(&stale).unwrap().set_modified(old).unwrap();
        let held = Claim::take(scratch, 7).unwrap();
        assert!(Claim::take(scratch, 7).is_none());
        let n = std::thread::scope(|s| {
            let a = s.spawn(|| farm(&path, &stop, &AtomicUsize::new(0)).unwrap());
            let b = s.spawn(|| farm(&path, &stop, &AtomicUsize::new(0)).unwrap());
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!(n.0 + n.1, 11, "every free frame rendered exactly once: {n:?}");
        assert!(!frame_path(scratch, 7).exists() && frame_path(scratch, 3).exists());
        // The owner waits for the held frame, then finishes once the claim goes away.
        let worker = spawn(path.clone()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        assert!(!dir.join("sequence/frame-00011.png").exists(), "owner must wait for the claimed frame");
        drop(held);
        worker.rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap().unwrap();
        assert!(dir.join("sequence/frame-00011.png").exists());
        let jobs = scratch_jobs(&dir.join("scratch"));
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].1, jobs[0].2), (12, 12));
        assert!(fs::read_dir(scratch).unwrap().all(|e| !e.unwrap().path().to_string_lossy().ends_with(".claim")));
    }
    #[test]
    fn restart_after_process_exit_repairs_torn_frame_and_reuses_prefix() {
        let dir = directory("crash");
        let path = create(&dir.join("scratch"), recipe(40), dir.join("sequence")).unwrap();
        // Hold the later frames, so the child cannot finish the job before it exits, however
        // late it notices that two frames are done.
        let held: Vec<_> = (10..40).map(|k| Claim::take(path.parent().unwrap(), k).unwrap()).collect();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "render_jobs::tests::subprocess_render_worker",
                "--nocapture",
            ])
            .env("DYNAMICS_TEST_CRASH_CHECKPOINT", &path)
            .status()
            .unwrap();
        assert!(status.success());
        drop(held);
        let cp = Checkpoint::read(&path).unwrap();
        // The first frame is always recorded; on a slow disk later saves may be skipped.
        assert!(
            (1..=10).contains(&cp.completed),
            "child must stop before completing ({} frames recorded)",
            cp.completed
        );
        assert_eq!(cp.status, Status::Rendering);
        // Time from the crashed session is already saved with its frames.
        let (crashed_time, crashed_sessions) = (cp.render_seconds, cp.sessions);
        assert!(crashed_time > 0. && crashed_sessions == 1, "{crashed_time} s, {crashed_sessions} sessions");
        let first = frame_path(path.parent().unwrap(), 0);
        let original = fs::read(&first).unwrap();
        let modified = fs::metadata(&first).unwrap().modified().unwrap();
        let broken = frame_path(path.parent().unwrap(), 1);
        fs::write(&broken, b"torn png").unwrap();
        let worker = spawn(path.clone()).unwrap();
        // Generous: the remaining frames render while the rest of the suite runs in parallel.
        worker
            .rx
            .recv_timeout(std::time::Duration::from_secs(120))
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&first).unwrap(), original);
        assert_eq!(
            fs::metadata(&first).unwrap().modified().unwrap(),
            modified,
            "completed frame was re-rendered"
        );
        let cp = Checkpoint::read(&path).unwrap();
        assert_eq!(cp.status, Status::Complete);
        assert_eq!(cp.completed, 40);
        // The total accumulates across the crash and the resumed session.
        assert_eq!(cp.sessions, 2);
        assert!(cp.render_seconds > crashed_time, "total {} did not grow past {crashed_time}", cp.render_seconds);
        let meta: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("sequence/render.json")).unwrap()).unwrap();
        assert_eq!(meta["sessions"], 2);
        assert!((meta["render_seconds"].as_f64().unwrap() - cp.render_seconds).abs() < 1e-9);
        assert!(read_image(&broken, [96, 64]).is_ok());
        assert!(dir.join("sequence/frame-00039.png").exists());
    }
    #[test]
    fn pause_is_durable_and_live_checkpoint_cannot_be_resumed_twice() {
        let dir = directory("pause");
        let path = create(&dir.join("scratch"), recipe(40), dir.join("sequence")).unwrap();
        let guard = lease(&path).unwrap();
        assert!(spawn(path.clone()).is_err());
        drop(guard);
        let output_guard = lease_file(&dir.join("sequence.render.lock")).unwrap();
        assert!(
            spawn(path.clone()).is_err(),
            "another worker must not write the same output"
        );
        drop(output_guard);
        let worker = spawn(path.clone()).unwrap();
        worker.pause.store(true, Ordering::Relaxed);
        worker.cancel.store(true, Ordering::Relaxed);
        let result = worker
            .rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap()
            .unwrap();
        assert!(result.contains("paused"));
        assert_eq!(Checkpoint::read(&path).unwrap().status, Status::Paused);
        let next = spawn(path.clone()).unwrap();
        next.rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        assert_eq!(Checkpoint::read(&path).unwrap().status, Status::Complete);
    }
    #[test]
    fn incompatible_checkpoint_preserves_existing_output() {
        let dir = directory("incompatible");
        let out = dir.join("existing.png");
        fs::write(&out, b"keep original").unwrap();
        let path = create(&dir.join("scratch"), recipe(2), out.clone()).unwrap();
        let mut cp = Checkpoint::read(&path).unwrap();
        cp.renderer = "old".into();
        project::atomic_json(&path, &cp).unwrap();
        assert!(spawn(path).is_err());
        assert_eq!(fs::read(out).unwrap(), b"keep original");
    }
    #[test]
    fn restart_during_encoding_reuses_frames_and_preserves_output_while_paused() {
        let dir = directory("encoding");
        let out = dir.join("finished.mp4");
        fs::write(&out, b"existing video").unwrap();
        let start = detail::Config {
            enabled: true,
            iterations: 64,
            output_size: [64, 48],
            ..Default::default()
        };
        let path = create(
            &dir.join("scratch"),
            Recipe::Zoom {
                start,
                source: Source::Mandelbrot,
                julia: [0., 0.],
                panel: 0,
                frames: 3,
                size: [64, 48],
                fps: 15,
            },
            out.clone(),
        )
        .unwrap();
        for k in 0..3 {
            save_image(
                &egui::ColorImage::filled([64, 48], Color32::from_rgb((k * 80) as u8, 120, 210)),
                &frame_path(path.parent().unwrap(), k),
            )
            .unwrap();
        }
        let mut cp = Checkpoint::read(&path).unwrap();
        cp.completed = 3;
        cp.status = Status::Encoding;
        project::atomic_json(&path, &cp).unwrap();
        let first = frame_path(path.parent().unwrap(), 0);
        let modified = fs::metadata(&first).unwrap().modified().unwrap();
        run(
            &path,
            cp,
            &AtomicBool::new(true),
            &AtomicBool::new(true),
            &AtomicUsize::new(3),
            &timeline::Preview::default(),
        )
        .unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"existing video");
        let worker = spawn(path.clone()).unwrap();
        worker
            .rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap()
            .unwrap();
        assert_eq!(&fs::read(out).unwrap()[4..8], b"ftyp");
        assert_eq!(fs::metadata(first).unwrap().modified().unwrap(), modified);
        assert_eq!(Checkpoint::read(&path).unwrap().status, Status::Complete);
    }
}
