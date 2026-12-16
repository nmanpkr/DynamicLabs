//! Lossless frame storage. Only marked, directly-owned frame directories may be removed.
use crate::*;
use std::{
    io::{Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
const OWNER: &str = "mathematical-dynamics-lab-frame-cache";
const VERSION: u32 = 1;
pub const RENDER_VERSION: &str = "dense-extended-scaling-2026-10-v2";
static IO_LOCK: Mutex<()> = Mutex::new(());
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum OnClose {
    #[default]
    Keep,
    OlderThan,
    All,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub location: String,
    pub ram_mib: usize,
    pub disk_gib: usize,
    pub older_days: u32,
    pub on_close: OnClose,
    pub automatic_temporary: bool,
    pub temporary_gib: usize,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            location: default_location().display().to_string(),
            ram_mib: 512,
            disk_gib: 50,
            older_days: 30,
            on_close: OnClose::Keep,
            automatic_temporary: false,
            temporary_gib: 5,
        }
    }
}
pub fn default_location() -> PathBuf {
    crate::storage::cache_dir().join("timeline-frames")
}
impl Settings {
    pub fn sanitize(&mut self) {
        self.ram_mib = self.ram_mib.clamp(64, 4096);
        self.disk_gib = self.disk_gib.clamp(1, 1024);
        self.temporary_gib = self.temporary_gib.clamp(1, 64);
        self.older_days = self.older_days.clamp(1, 36500);
        if self.location.trim().is_empty() {
            self.location = default_location().display().to_string();
        }
    }
    pub fn path(&self) -> Result<PathBuf, String> {
        let p = PathBuf::from(self.location.trim());
        if !p.is_absolute() {
            return Err("Choose an absolute cache folder path".into());
        }
        Ok(p)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub directory: PathBuf,
    pub signature: String,
    pub sizes: Vec<[usize; 2]>,
    pub bytes: u64,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    owner: String,
    version: u32,
    renderer: String,
    signature: String,
    sizes: Vec<[usize; 2]>,
    bytes: u64,
    created: u64,
}
#[derive(Clone, Debug)]
pub struct Store {
    pub base: PathBuf,
    pub limit: u64,
    pub protected: std::collections::BTreeSet<String>,
}
#[derive(Clone, Default, Debug, Serialize)]
pub struct Stats {
    pub entries: usize,
    pub bytes: u64,
    pub removed: usize,
    pub freed: u64,
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ *b as u64).wrapping_mul(0x100000001b3)
    })
}
fn entry_name(signature: &str, sizes: &[[usize; 2]]) -> String {
    let text = format!("{RENDER_VERSION}|{signature}|{sizes:?}");
    format!("frame-{:016x}", hash(text.as_bytes()))
}
fn marked_name(name: &str) -> bool {
    name.strip_prefix("frame-")
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn manifest(path: &std::path::Path) -> Option<Manifest> {
    if fs::symlink_metadata(path).ok()?.file_type().is_symlink() {
        return None;
    }
    let p = path.join("manifest.json");
    let m = fs::symlink_metadata(&p).ok()?;
    if !m.is_file() || m.file_type().is_symlink() || m.len() > 2_000_000 {
        return None;
    }
    let value: Manifest = serde_json::from_slice(&fs::read(p).ok()?).ok()?;
    if value.owner != OWNER {
        return None;
    }
    Some(value)
}
impl Store {
    pub fn new(base: PathBuf, limit: u64) -> Self {
        Self {
            base,
            limit,
            protected: Default::default(),
        }
    }
    pub fn protect(&mut self, signature: &str, sizes: &[[usize; 2]]) {
        self.protected.insert(entry_name(signature, sizes));
    }
    fn root(&self) -> PathBuf {
        self.base.join("frames-v1")
    }
    pub fn probe(&self, signature: &str, sizes: &[[usize; 2]]) -> Option<Entry> {
        let path = self.root().join(entry_name(signature, sizes));
        let m = manifest(&path)?;
        if m.version != VERSION
            || m.renderer != RENDER_VERSION
            || m.signature != signature
            || m.sizes != sizes
            || path.join("corrupt").exists()
        {
            return None;
        }
        for (i, [w, h]) in sizes.iter().enumerate() {
            if *w == 0 || *h == 0 || *w > 4096 || *h > 4096 || w * h > 9_000_000 {
                return None;
            }
            let p = path.join(format!("panel-{i:02}.rgba"));
            let meta = fs::symlink_metadata(p).ok()?;
            if !meta.is_file()
                || meta.file_type().is_symlink()
                || meta.len() != 24 + (w * h * 4) as u64
            {
                return None;
            }
        }
        Some(Entry {
            directory: path,
            signature: signature.into(),
            sizes: sizes.to_vec(),
            bytes: m.bytes,
        })
    }
    pub fn load(entry: &Entry) -> Result<Vec<egui::ColorImage>, String> {
        let mut images = Vec::new();
        for (i, [w, h]) in entry.sizes.iter().enumerate() {
            if *w == 0 || *h == 0 || *w > 4096 || *h > 4096 || w * h > 9_000_000 {
                return Err("Invalid cached dimensions".into());
            }
            let path = entry.directory.join(format!("panel-{i:02}.rgba"));
            let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if !meta.is_file()
                || meta.file_type().is_symlink()
                || meta.len() != 24 + (w * h * 4) as u64
            {
                return Err("Cache frame length mismatch".into());
            }
            let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
            let mut header = [0u8; 24];
            file.read_exact(&mut header).map_err(|e| e.to_string())?;
            if &header[..8] != b"MDLCACH1"
                || u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize != *w
                || u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize != *h
            {
                return Err("Cache frame header mismatch".into());
            }
            let mut data = vec![0; w * h * 4];
            file.read_exact(&mut data).map_err(|e| e.to_string())?;
            if hash(&data) != u64::from_le_bytes(header[16..24].try_into().unwrap()) {
                return Err("Cache frame checksum mismatch".into());
            }
            let pixels = data
                .chunks_exact(4)
                .map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]))
                .collect();
            images.push(egui::ColorImage::new([*w, *h], pixels));
        }
        let _ = fs::write(entry.directory.join("used"), now().to_string());
        Ok(images)
    }
    fn entries(&self) -> Vec<(PathBuf, Manifest, u64)> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(self.root()) else {
            return out;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(kind) = e.file_type() else { continue };
            if !kind.is_dir() || kind.is_symlink() || !marked_name(&e.file_name().to_string_lossy())
            {
                continue;
            }
            if let Some(m) = manifest(&path) {
                let used = fs::metadata(path.join("used"))
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(m.created);
                out.push((path, m, used));
            }
        }
        out
    }
    pub fn stats(&self) -> Stats {
        let entries = self.entries();
        let partials = self.partials();
        Stats {
            entries: entries.len() + partials.len(),
            bytes: entries.iter().map(|(_, m, _)| m.bytes).sum::<u64>()
                + partials.iter().map(|(_, b, _)| *b).sum::<u64>(),
            ..Default::default()
        }
    }
    pub fn cleanup(&self, older_days: Option<u32>) -> Result<Stats, String> {
        let _lock = IO_LOCK.lock().map_err(|e| e.to_string())?;
        self.cleanup_unlocked(older_days)
    }
    fn cleanup_unlocked(&self, older_days: Option<u32>) -> Result<Stats, String> {
        let threshold = older_days.map(|d| now().saturating_sub(d as u64 * 86400));
        let mut stats = Stats::default();
        for (path, m, used) in self.entries() {
            if threshold.is_none_or(|cutoff| used < cutoff) {
                fs::remove_dir_all(path).map_err(|e| e.to_string())?;
                stats.removed += 1;
                stats.freed += m.bytes;
            } else {
                stats.entries += 1;
                stats.bytes += m.bytes;
            }
        }
        for (path, bytes, used) in self.partials() {
            if threshold.is_none_or(|cutoff| used < cutoff) {
                fs::remove_dir_all(path).map_err(|e| e.to_string())?;
                stats.removed += 1;
                stats.freed += bytes;
            } else {
                stats.entries += 1;
                stats.bytes += bytes;
            }
        }
        Ok(stats)
    }
    fn partials(&self) -> Vec<(PathBuf, u64, u64)> {
        let Ok(entries) = fs::read_dir(self.root()) else {
            return vec![];
        };
        let mut out = vec![];
        for e in entries.flatten() {
            if !e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())
                || !e
                    .file_name()
                    .to_string_lossy()
                    .strip_prefix(".partial-")
                    .is_some_and(|s| {
                        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                    })
            {
                continue;
            }
            let path = e.path();
            let owner = path.join(".owner");
            if !fs::symlink_metadata(&owner).is_ok_and(|m| {
                m.is_file() && !m.file_type().is_symlink() && m.len() == OWNER.len() as u64
            }) || fs::read_to_string(owner).ok().as_deref() != Some(OWNER)
            {
                continue;
            }
            let bytes = fs::read_dir(&path)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|f| f.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum();
            let modified = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|t| t.as_secs())
                .unwrap_or(now());
            out.push((path, bytes, modified));
        }
        out
    }
    pub fn put(
        &self,
        signature: &str,
        images: &[egui::ColorImage],
        cancel: &AtomicBool,
    ) -> Result<Entry, String> {
        let sizes: Vec<_> = images.iter().map(|i| i.size).collect();
        let bytes = images
            .iter()
            .map(|i| (i.pixels.len() * 4 + 24) as u64)
            .sum::<u64>();
        if images.is_empty() || images.len() > 12 || bytes > self.limit {
            return Err("One frame exceeds the configured disk cache limit".into());
        }
        let _lock = IO_LOCK.lock().map_err(|e| e.to_string())?;
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        if let Some(entry) = self.probe(signature, &sizes) {
            return Ok(entry);
        }
        fs::create_dir_all(self.root()).map_err(|e| format!("Cannot create cache folder: {e}"))?;
        let mut old = self.entries();
        let mut used = old.iter().map(|(_, m, _)| m.bytes).sum::<u64>();
        old.sort_by_key(|(_, _, time)| *time);
        for (path, m, _) in old {
            if used.saturating_add(bytes) <= self.limit {
                break;
            }
            if path
                .file_name()
                .is_some_and(|n| self.protected.contains(n.to_string_lossy().as_ref()))
            {
                continue;
            }
            fs::remove_dir_all(path).map_err(|e| e.to_string())?;
            used = used.saturating_sub(m.bytes);
        }
        if used.saturating_add(bytes) > self.limit {
            return Err("The disk limit cannot fit the active timeline; increase the reusable cache limit or shorten the cached range".into());
        }
        let name = entry_name(signature, &sizes);
        let dest = self.root().join(&name);
        let tmp = self.root().join(format!(
            ".partial-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&tmp).map_err(|e| e.to_string())?;
        if let Err(e) = fs::write(tmp.join(".owner"), OWNER) {
            let _ = fs::remove_dir(&tmp);
            return Err(e.to_string());
        }
        let result = (|| -> Result<Entry, String> {
            for (i, image) in images.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled".into());
                }
                let raw: Vec<_> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
                let mut file = fs::File::create(tmp.join(format!("panel-{i:02}.rgba")))
                    .map_err(|e| e.to_string())?;
                file.write_all(b"MDLCACH1")
                    .and_then(|_| file.write_all(&(image.size[0] as u32).to_le_bytes()))
                    .and_then(|_| file.write_all(&(image.size[1] as u32).to_le_bytes()))
                    .and_then(|_| file.write_all(&hash(&raw).to_le_bytes()))
                    .and_then(|_| file.write_all(&raw))
                    .map_err(|e| format!("Cache write failed: {e}"))?;
                file.sync_all().map_err(|e| e.to_string())?;
            }
            let m = Manifest {
                owner: OWNER.into(),
                version: VERSION,
                renderer: RENDER_VERSION.into(),
                signature: signature.into(),
                sizes: sizes.clone(),
                bytes,
                created: now(),
            };
            fs::write(tmp.join("manifest.json"), serde_json::to_vec(&m).unwrap())
                .map_err(|e| e.to_string())?;
            fs::write(tmp.join("used"), now().to_string()).map_err(|e| e.to_string())?;
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            if dest.exists() {
                if manifest(&dest).is_some() {
                    fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
                } else {
                    return Err(
                        "Cache hash path occupied by unrelated data; refusing to replace it".into(),
                    );
                }
            }
            fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
            Ok(Entry {
                directory: dest,
                signature: signature.into(),
                sizes,
                bytes,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(tmp);
        }
        result
    }
}
pub struct Lifecycle {
    pub settings: Settings,
    pub temporary: PathBuf,
}
impl Lifecycle {
    pub fn new(settings: Settings) -> Result<Self, String> {
        let root = settings.path()?;
        let temporary = root.join("sessions").join(format!(
            "session-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Ok(Self {
            settings,
            temporary,
        })
    }
    pub fn persistent(&self) -> Store {
        Store::new(
            self.settings.path().unwrap(),
            self.settings.disk_gib as u64 * 1024 * 1024 * 1024,
        )
    }
    pub fn session(&self) -> Store {
        Store::new(
            self.temporary.clone(),
            self.settings.temporary_gib as u64 * 1024 * 1024 * 1024,
        )
    }
    pub fn close_temporary(&self) {
        let _ = self.session().cleanup(None);
        let _ = fs::remove_dir(self.temporary.join("frames-v1"));
        let _ = fs::remove_dir(&self.temporary);
        for root in session_roots(&self.settings) {
            let _ = Store::new(root.clone(), u64::MAX).cleanup(Some(self.settings.older_days));
            let _ = fs::remove_dir(root.join("frames-v1"));
            let _ = fs::remove_dir(root);
        }
    }
    pub fn close(&self) {
        self.close_temporary();
        match self.settings.on_close {
            OnClose::Keep => {}
            OnClose::OlderThan => {
                let _ = cleanup_location(&self.settings, Some(self.settings.older_days));
            }
            OnClose::All => {
                let _ = cleanup_location(&self.settings, None);
            }
        }
    }
}
#[derive(Default)]
pub struct SettingsUi {
    cleanup_pending: bool,
    pub open: bool,
    pub draft: Settings,
    pub status: String,
    pub stats: Stats,
    pub rx: Option<std::sync::mpsc::Receiver<Result<Stats, String>>>,
}
fn session_roots(settings: &Settings) -> Vec<PathBuf> {
    let Ok(root) = settings.path() else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(root.join("sessions")) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|f| f.is_dir() && !f.is_symlink())
                && e.file_name()
                    .to_string_lossy()
                    .strip_prefix("session-")
                    .is_some_and(|n| {
                        !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                    })
        })
        .map(|e| e.path())
        .collect()
}
pub fn usage(settings: &Settings) -> Result<Stats, String> {
    let root = settings.path()?;
    let mut stats = Store::new(root, u64::MAX).stats();
    for root in session_roots(settings) {
        let s = Store::new(root, u64::MAX).stats();
        stats.entries += s.entries;
        stats.bytes += s.bytes;
    }
    Ok(stats)
}
pub fn cleanup_location(settings: &Settings, days: Option<u32>) -> Result<Stats, String> {
    let root = settings.path()?;
    let mut stats = Store::new(root, u64::MAX).cleanup(days)?;
    for root in session_roots(settings) {
        let s = Store::new(root.clone(), u64::MAX).cleanup(days)?;
        stats.entries += s.entries;
        stats.bytes += s.bytes;
        stats.removed += s.removed;
        stats.freed += s.freed;
        let _ = fs::remove_dir(root.join("frames-v1"));
        let _ = fs::remove_dir(root);
    }
    Ok(stats)
}
pub fn begin_cleanup(app: &mut App, days: Option<u32>) -> Result<(), String> {
    if app.cache_settings_ui.rx.is_some() {
        return Err("Cache maintenance is already running".into());
    }
    let settings = app.prefs.cache.clone();
    settings.path()?;
    crate::timeline::clear_resident(&mut app.timeline_runtime);
    app.timeline_runtime.auto_done = crate::timeline::view_signature(&app.experiment.views);
    let jobs = std::mem::take(&mut app.timeline_runtime.cache_jobs);
    let (tx, rx) = std::sync::mpsc::channel();
    app.cache_settings_ui.rx = Some(rx);
    app.cache_settings_ui.cleanup_pending = true;
    app.cache_settings_ui.status = "Cleaning marked cache entries…".into();
    app.timeline_runtime
        .cache_jobs
        .push(std::thread::spawn(move || {
            for j in jobs {
                let _ = j.join();
            }
            let _ = tx.send(cleanup_location(&settings, days));
        }));
    Ok(())
}
pub fn apply_settings(app: &mut App, mut settings: Settings) -> Result<(), String> {
    settings.sanitize();
    let root = settings.path()?;
    fs::create_dir_all(&root).map_err(|e| format!("Cannot create cache location: {e}"))?;
    let probe = root.join(format!(
        ".viewer-write-probe-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(&probe, b"cache location check")
        .map_err(|e| format!("Cache location is not writable: {e}"))?;
    fs::remove_file(probe).map_err(|e| e.to_string())?;
    let previous = app.prefs.cache.clone();
    app.prefs.cache = settings;
    if let Err(e) = app.prefs.save() {
        app.prefs.cache = previous;
        return Err(e);
    }
    if previous.ram_mib != app.prefs.cache.ram_mib {
        app.timeline_runtime.cache_stamp.clear();
    }
    app.timeline_runtime.cache_budget_mib = app.prefs.cache.ram_mib;
    Ok(())
}
pub fn settings_window(app: &mut App, ctx: &egui::Context) {
    if let Some(rx) = &app.cache_settings_ui.rx {
        match rx.try_recv() {
            Ok(Ok(stats)) => {
                app.cache_settings_ui.status = format!(
                    "{} entries · {:.1} MiB on disk. Removed {} entries ({:.1} MiB).",
                    stats.entries,
                    stats.bytes as f64 / 1048576.,
                    stats.removed,
                    stats.freed as f64 / 1048576.
                );
                app.cache_settings_ui.stats = stats;
                app.cache_settings_ui.rx = None;
            }
            Ok(Err(e)) => {
                app.cache_settings_ui.status = e;
                app.cache_settings_ui.rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                app.cache_settings_ui.status = "Cache maintenance worker ended unexpectedly".into();
                app.cache_settings_ui.rx = None;
            }
            _ => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
    }
    if app.cache_settings_ui.rx.is_none() && app.cache_settings_ui.cleanup_pending {
        app.cache_settings_ui.cleanup_pending = false;
        app.timeline_runtime.cache_stamp.clear();
    }
    if !app.cache_settings_ui.open {
        return;
    }
    let mut open = true;
    let mut apply = false;
    let mut action = None;
    egui::Window::new("Settings · Cache storage").open(&mut open).default_width(650.).show(ctx,|ui|{
        ui.horizontal(|ui| {
            ui.label("Persistent render scratch");
            if ui.button("Configure scratch storage...").clicked() {
                app.project.settings_open = true;
                app.project.scratch_draft = app.prefs.scratch_location.clone();
                app.project.error.clear();
            }
        });
        ui.small(app.scratch_path().display().to_string());
        ui.separator();
        let state=&mut app.cache_settings_ui;
        ui.label("RAM first, disk for persistence");ui.small("Nearby frames stay in RAM. Missing resident frames are prefetched from lossless disk entries without changing quality.");
        ui.checkbox(&mut state.draft.enabled,"Enable reusable disk cache");
        ui.label("Cache folder (absolute path)");ui.add_sized([600.,24.],egui::TextEdit::singleline(&mut state.draft.location));
        if ui.small_button("Use project default folder").clicked(){state.draft.location=default_location().display().to_string();}
        ui.horizontal(|ui|{ui.label("RAM working set");ui.add(egui::DragValue::new(&mut state.draft.ram_mib).range(64..=4096).suffix(" MiB"));ui.label("Reusable disk limit");ui.add(egui::DragValue::new(&mut state.draft.disk_gib).range(1..=1024).suffix(" GiB"));});
        ui.small("The disk limit evicts least-recently-used marked entries. Raw RGBA storage favors fast loading and exact pixels over compression.");
        ui.separator();ui.checkbox(&mut state.draft.automatic_temporary,"Background-cache idle timeline frames (temporary)").on_hover_text("Optional: after a keyed/interpolated view settles, render a full-quality temporary frame in the background. Off by default; manual Cache preview remains reusable.");
        ui.horizontal(|ui|{ui.label("Temporary disk limit");ui.add(egui::DragValue::new(&mut state.draft.temporary_gib).range(1..=64).suffix(" GiB"));});
        ui.small("Temporary session frames are removed on a normal exit. Manual Cache preview frames are kept by default.");
        ui.separator();ui.horizontal(|ui|{ui.label("Reusable cache on close");egui::ComboBox::from_id_salt("cache-close-policy").selected_text(match state.draft.on_close{OnClose::Keep=>"Keep (default)",OnClose::OlderThan=>"Delete older than age limit",OnClose::All=>"Delete all marked frames"}).show_ui(ui,|ui|{ui.selectable_value(&mut state.draft.on_close,OnClose::Keep,"Keep (default)");ui.selectable_value(&mut state.draft.on_close,OnClose::OlderThan,"Delete older than age limit");ui.selectable_value(&mut state.draft.on_close,OnClose::All,"Delete all marked frames");});});
        ui.horizontal(|ui|{ui.label("Age limit (last use)");ui.add(egui::DragValue::new(&mut state.draft.older_days).range(1..=36500).suffix(" days"));});
        if ui.button("Apply settings").clicked(){apply=true;}
        ui.separator();ui.label("Cleanup uses the currently applied location");ui.small(&app.prefs.cache.location);
        ui.add_enabled_ui(state.rx.is_none(),|ui|{ui.horizontal(|ui|{if ui.button("Refresh usage").clicked(){action=Some(0);}if ui.button(format!("Clear unused > {} days",app.prefs.cache.older_days)).clicked(){action=Some(1);}if ui.button("Clear all saved cache").clicked(){action=Some(2);}if ui.button("Release RAM only").clicked(){action=Some(3);}});});
        ui.small("Cleanup touches only marked viewer-cache directories. Other files in the selected folder are preserved. Age/all cleanup includes temporary leftovers from interrupted sessions.");
        if !state.status.is_empty(){ui.label(&state.status);}
    });
    app.cache_settings_ui.open = open;
    if apply {
        let settings = app.cache_settings_ui.draft.clone();
        app.cache_settings_ui.status = match apply_settings(app, settings) {
            Ok(()) => "Cache settings saved".into(),
            Err(e) => e,
        };
    }
    match action {
        Some(0) => {
            let settings = app.prefs.cache.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            app.cache_settings_ui.rx = Some(rx);
            app.timeline_runtime
                .cache_jobs
                .push(std::thread::spawn(move || {
                    let _ = tx.send(usage(&settings));
                }));
        }
        Some(1) | Some(2) => {
            let days = if action == Some(1) {
                Some(app.prefs.cache.older_days)
            } else {
                None
            };
            if let Err(e) = begin_cleanup(app, days) {
                app.cache_settings_ui.status = e;
            }
        }
        Some(3) => {
            crate::timeline::clear_resident(&mut app.timeline_runtime);
            app.cache_settings_ui.status = "RAM released. Saved disk entries retained.".into();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn area(name: &str) -> PathBuf {
        crate::root().join("test-smoke/disk-cache").join(format!(
            "{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    fn image() -> egui::ColorImage {
        egui::ColorImage::new(
            [2, 1],
            vec![
                Color32::from_rgba_premultiplied(17, 25, 30, 80),
                Color32::from_rgb(190, 230, 70),
            ],
        )
    }
    fn age(entry: &Entry, days: u64) {
        let modified = SystemTime::now() - std::time::Duration::from_secs(days * 86400);
        fs::OpenOptions::new()
            .write(true)
            .open(entry.directory.join("used"))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
    }
    #[test]
    fn persistence_is_lossless_and_stale_or_corrupt_entries_are_not_used() {
        let root = area("roundtrip");
        let store = Store::new(root.clone(), 1_000_000);
        let source = image();
        let e = store
            .put(
                "source+camera+quality",
                &[source.clone()],
                &AtomicBool::new(false),
            )
            .unwrap();
        let reopened = Store::new(root.clone(), 1_000_000);
        let hit = reopened.probe("source+camera+quality", &[[2, 1]]).unwrap();
        assert_eq!(Store::load(&hit).unwrap()[0].pixels, source.pixels);
        assert!(reopened.probe("different settings", &[[2, 1]]).is_none());
        assert!(reopened.probe("source+camera+quality", &[[1, 2]]).is_none());
        let path = e.directory.join("panel-00.rgba");
        let mut bytes = fs::read(&path).unwrap();
        bytes[24] ^= 1;
        fs::write(path, bytes).unwrap();
        assert!(Store::load(&hit).unwrap_err().contains("checksum"));
        let mut m: Manifest =
            serde_json::from_slice(&fs::read(e.directory.join("manifest.json")).unwrap()).unwrap();
        m.renderer = "old renderer".into();
        fs::write(
            e.directory.join("manifest.json"),
            serde_json::to_vec(&m).unwrap(),
        )
        .unwrap();
        assert!(store.probe("source+camera+quality", &[[2, 1]]).is_none());
        store.cleanup(None).unwrap();
    }
    #[test]
    fn age_and_all_cleanup_preserve_unrelated_files_and_partial_writes() {
        let root = area("cleanup");
        let store = Store::new(root.clone(), 1_000_000);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("notes.txt"), "keep").unwrap();
        let old = store
            .put("old", &[image()], &AtomicBool::new(false))
            .unwrap();
        let recent = store
            .put("recent", &[image()], &AtomicBool::new(false))
            .unwrap();
        age(&old, 40);
        let other = store.root().join("frame-0000000000000000");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("manifest.json"), r#"{"owner":"someone else"}"#).unwrap();
        let partial = store.root().join(".partial-123-456");
        fs::create_dir_all(&partial).unwrap();
        fs::write(partial.join(".owner"), OWNER).unwrap();
        fs::write(partial.join("panel-00.rgba"), b"incomplete").unwrap();
        assert!(store.probe("missing", &[[2, 1]]).is_none());
        let stats = store.cleanup(Some(30)).unwrap();
        assert_eq!(stats.removed, 1);
        assert!(!old.directory.exists());
        assert!(recent.directory.exists());
        assert!(partial.exists());
        let stats = store.cleanup(None).unwrap();
        assert_eq!(stats.removed, 2);
        assert!(root.join("notes.txt").exists());
        assert!(other.exists());
        assert!(!partial.exists());
    }
    #[test]
    fn quota_evicts_lru_and_on_close_keeps_manual_but_removes_temporary() {
        let store = Store::new(area("quota"), 64);
        let a = store.put("a", &[image()], &AtomicBool::new(false)).unwrap();
        age(&a, 2);
        let b = store.put("b", &[image()], &AtomicBool::new(false)).unwrap();
        let c = store.put("c", &[image()], &AtomicBool::new(false)).unwrap();
        assert!(!a.directory.exists());
        assert!(b.directory.exists() && c.directory.exists());
        assert!(store.stats().bytes <= 64);
        let mut settings = Settings {
            location: area("lifecycle").display().to_string(),
            ..Settings::default()
        };
        assert_eq!(settings.on_close, OnClose::Keep);
        let life = Lifecycle::new(settings.clone()).unwrap();
        let e = life
            .persistent()
            .put("manual", &[image()], &AtomicBool::new(false))
            .unwrap();
        let temp = life
            .session()
            .put("auto", &[image()], &AtomicBool::new(false))
            .unwrap();
        life.close();
        assert!(e.directory.exists());
        assert!(!temp.directory.exists());
        let again = Lifecycle::new(settings.clone()).unwrap();
        assert!(again.persistent().probe("manual", &[[2, 1]]).is_some());
        settings.on_close = OnClose::All;
        Lifecycle::new(settings).unwrap().close();
        assert!(!e.directory.exists());
        assert!(
            store
                .put("cancelled", &[image()], &AtomicBool::new(true))
                .is_err()
        );
        assert!(store.probe("cancelled", &[[2, 1]]).is_none());
    }
}
