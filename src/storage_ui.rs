//! Storage panel view: a tree of everything the app keeps on disk (app data, caches, render
//! scratch, exports, projects), sized and classified, with cleanup actions behind confirmation
//! dialogs. Scans and deletions run in the background.
use crate::*;
use eframe::egui::Color32;
use std::collections::HashSet;
use std::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Folder,
    /// Finished renders and exports: kept by "clean temp".
    Renders,
    /// Safe to delete: caches, finished render jobs' scratch, control requests.
    Temp,
    /// Unfinished render job: deleting it means the render cannot be resumed.
    Resumable,
    Project,
    Settings,
}
impl Kind {
    fn colour(self) -> Color32 {
        match self {
            Kind::Folder => Color32::from_gray(150),
            Kind::Renders => Color32::from_rgb(110, 200, 130),
            Kind::Temp => Color32::from_rgb(235, 170, 70),
            Kind::Resumable => Color32::from_rgb(120, 170, 255),
            Kind::Project => Color32::from_rgb(200, 140, 255),
            Kind::Settings => Color32::from_rgb(170, 170, 200),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Kind::Folder => "folder",
            Kind::Renders => "renders / exports (kept)",
            Kind::Temp => "temporary (safe to clear)",
            Kind::Resumable => "unfinished render (resumable)",
            Kind::Project => "project",
            Kind::Settings => "settings",
        }
    }
    /// Deleting this needs the typed confirmation.
    fn precious(self) -> bool {
        matches!(self, Kind::Renders | Kind::Resumable | Kind::Project | Kind::Settings | Kind::Folder)
    }
}
#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    /// None for summary rows ("… 12 more files").
    pub path: Option<PathBuf>,
    pub bytes: u64,
    pub files: u64,
    pub kind: Kind,
    pub children: Vec<Node>,
}
#[derive(Default)]
pub struct State {
    roots: Vec<Node>,
    scan: Option<mpsc::Receiver<Vec<Node>>>,
    work: Option<mpsc::Receiver<String>>,
    expanded: HashSet<String>,
    selected: Option<String>,
    status: String,
    /// Pending confirmation: what to delete and the typed confirmation so far.
    confirm: Option<Confirm>,
    split: f32,
    scanned_once: bool,
}
enum Confirm {
    Delete { node: Node, typed: String },
    CleanTemp { paths: Vec<(PathBuf, u64)>, unfinished: Vec<(PathBuf, u64)>, include_unfinished: bool },
}
/// Where the app keeps things: (label, path, kind for unclassified contents).
fn locations(app: &App) -> Vec<(String, PathBuf, Kind)> {
    let data = storage::data_dir();
    let mut out = vec![("App data".to_string(), data.clone(), Kind::Folder)];
    let mut add = |label: &str, p: PathBuf, k: Kind| {
        if !p.starts_with(&data) && p.exists() && !out.iter().any(|(_, q, _)| p.starts_with(q)) {
            out.push((label.to_string(), p, k));
        }
    };
    if let Ok(p) = app.prefs.cache.path() {
        add("Timeline frame cache", p, Kind::Temp);
    }
    add("Render scratch", app.scratch_path(), Kind::Temp);
    let mut projects: Vec<String> = app.prefs.recent_projects.clone();
    if let Some(p) = &app.project.path {
        let s = p.display().to_string();
        if !projects.contains(&s) {
            projects.insert(0, s);
        }
    }
    for p in projects {
        let p = PathBuf::from(p);
        if p.exists() {
            let name = p.file_name().map_or(p.display().to_string(), |n| n.to_string_lossy().into_owned());
            out.push((format!("Project: {name}"), p, Kind::Project));
        }
    }
    out
}
/// Classify a path inside the app's locations.
fn classify(p: &std::path::Path, parent: Kind) -> Kind {
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name.starts_with("job-") && p.is_dir() {
        return match render_jobs::Checkpoint::read(&p.join("checkpoint.json")) {
            Ok(c) if matches!(c.status, render_jobs::Status::Complete | render_jobs::Status::Cancelled | render_jobs::Status::Failed) => Kind::Temp,
            Ok(_) => Kind::Resumable,
            Err(_) => Kind::Temp,
        };
    }
    if matches!(parent, Kind::Temp | Kind::Resumable | Kind::Renders | Kind::Project) {
        return parent;
    }
    match name.as_str() {
        "cache" | "viewer-mcp" | "tmp" | "timeline-frames" | "render-jobs" | ".scratch" => return Kind::Temp,
        "exports" | "renders" => return Kind::Renders,
        "ui-preferences.json" | "bookmarks.json" | "prefs.json" => return Kind::Settings,
        _ => {}
    }
    if name.ends_with(".mdyn.json") || name.ends_with(".assets") {
        return Kind::Project;
    }
    if [".mp4", ".png", ".pfm", ".obj", ".svg", ".csv"].iter().any(|e| name.ends_with(e)) {
        return Kind::Renders;
    }
    parent
}
fn scan_dir(path: &std::path::Path, kind: Kind, depth: usize) -> Node {
    let name = path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let meta = fs::symlink_metadata(path);
    if meta.as_ref().is_ok_and(|m| m.is_file()) {
        return Node { name, path: Some(path.into()), bytes: meta.map_or(0, |m| m.len()), files: 1, kind, children: vec![] };
    }
    let mut children = vec![];
    let (mut bytes, mut files) = (0, 0);
    if let Ok(entries) = fs::read_dir(path) {
        for e in entries.flatten() {
            let p = e.path();
            // Do not follow links/junctions out of the app's folders.
            if e.file_type().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            let k = classify(&p, kind);
            let child = scan_dir(&p, k, depth + 1);
            bytes += child.bytes;
            files += child.files;
            children.push(child);
        }
    }
    children.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    // Keep the tree readable: the 40 largest entries, the rest summarised; deep levels only
    // keep sizes.
    if depth >= 5 {
        children.clear();
    } else if children.len() > 40 {
        let rest: Vec<Node> = children.split_off(40);
        let (b, f) = rest.iter().fold((0, 0), |(b, f), n| (b + n.bytes, f + n.files));
        children.push(Node { name: format!("… {} more", rest.len()), path: None, bytes: b, files: f, kind, children: vec![] });
    }
    Node { name, path: Some(path.into()), bytes, files, kind, children }
}
fn scan(locs: Vec<(String, PathBuf, Kind)>) -> Vec<Node> {
    locs.into_iter()
        .map(|(label, p, k)| {
            if k == Kind::Project {
                // A project: its document, its assets folder and its local render scratch.
                let mut kids = vec![scan_dir(&p, Kind::Project, 1)];
                if let (Some(dir), Some(stem)) = (p.parent(), p.file_name()) {
                    let assets = dir.join(format!(".{}.assets", stem.to_string_lossy()));
                    if assets.exists() {
                        kids.push(scan_dir(&assets, Kind::Project, 1));
                    }
                    let scratch = dir.join(".scratch");
                    if scratch.exists() {
                        kids.push(scan_dir(&scratch, Kind::Temp, 1));
                    }
                }
                let (bytes, files) = kids.iter().fold((0, 0), |(b, f), n| (b + n.bytes, f + n.files));
                Node { name: label, path: None, bytes, files, kind: Kind::Project, children: kids }
            } else {
                let mut n = scan_dir(&p, k, 0);
                n.name = format!("{label}  ({})", p.display());
                n
            }
        })
        .collect()
}
pub fn human(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 { format!("{:.2} GB", b / 1e9) } else if b >= 1e6 { format!("{:.1} MB", b / 1e6) } else if b >= 1e3 { format!("{:.0} kB", b / 1e3) } else { format!("{b} B") }
}
fn id(n: &Node) -> String {
    n.path.as_ref().map_or_else(|| n.name.clone(), |p| p.display().to_string())
}
fn find<'a>(nodes: &'a [Node], key: &str) -> Option<&'a Node> {
    for n in nodes {
        if id(n) == key {
            return Some(n);
        }
        if let Some(f) = find(&n.children, key) {
            return Some(f);
        }
    }
    None
}
/// Every temporary file/folder (top-most), and unfinished jobs separately.
fn collect_temp(nodes: &[Node], temp: &mut Vec<(PathBuf, u64)>, unfinished: &mut Vec<(PathBuf, u64)>) {
    for n in nodes {
        match (n.kind, &n.path) {
            (Kind::Temp, Some(p)) => temp.push((p.clone(), n.bytes)),
            (Kind::Resumable, Some(p)) if p.file_name().is_some_and(|f| f.to_string_lossy().starts_with("job-")) => unfinished.push((p.clone(), n.bytes)),
            _ => collect_temp(&n.children, temp, unfinished),
        }
    }
}
fn totals(nodes: &[Node], out: &mut std::collections::HashMap<Kind, u64>) {
    for n in nodes {
        match n.kind {
            Kind::Folder => totals(&n.children, out),
            k if n.children.iter().any(|c| c.kind != k) => totals(&n.children, out),
            k => *out.entry(k).or_default() += n.bytes,
        }
    }
}
/// Delete paths in the background; never the app's own control heartbeat while running.
fn delete_paths(paths: Vec<PathBuf>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut ok, mut failed) = (0, vec![]);
        for p in paths {
            let r = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
            match r {
                Ok(()) => ok += 1,
                Err(e) => failed.push(format!("{}: {e}", p.display())),
            }
        }
        let _ = tx.send(if failed.is_empty() { format!("Deleted {ok} item(s)") } else { format!("Deleted {ok}; {} could not be deleted (in use?): {}", failed.len(), failed.join("; ")) });
    });
    rx
}
impl App {
    fn storage_rescan(&mut self) {
        let locs = locations(self);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(scan(locs));
        });
        self.storage_ui.scan = Some(rx);
        self.storage_ui.status = "Scanning…".into();
    }
    /// Why `p` may not be deleted right now, if anything.
    fn storage_guard(&self, p: &std::path::Path) -> Option<String> {
        if let Some(j) = &self.render_ui.job {
            if j.checkpoint.starts_with(p) || p.starts_with(j.checkpoint.parent().unwrap_or(p)) || j.destination.starts_with(p) {
                return Some("a render is using it; pause or finish the render first".into());
            }
        }
        if self.project.path.as_ref().is_some_and(|o| o.starts_with(p)) {
            return Some("it holds the open project; open or create another project first".into());
        }
        let roots: Vec<PathBuf> = locations(self).into_iter().map(|l| l.1).collect();
        let inside = roots.iter().any(|r| p.starts_with(r) || r.parent().is_some_and(|d| p.starts_with(d) && p.file_name().is_some_and(|f| f.to_string_lossy().starts_with('.'))));
        if !inside {
            return Some("it is outside the app's folders".into());
        }
        None
    }
}
/// Draw the storage view in panel `i`.
pub fn storage_view(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, i: usize, rect: egui::Rect) {
    ui.painter_at(rect).rect_filled(rect, 0., theme::BG);
    if !app.storage_ui.scanned_once {
        app.storage_ui.scanned_once = true;
        app.storage_rescan();
    }
    let st = &mut app.storage_ui;
    if let Some(rx) = &st.scan {
        match rx.try_recv() {
            Ok(r) => {
                st.roots = r;
                st.scan = None;
                st.status.clear();
                if st.expanded.is_empty() {
                    for n in &st.roots {
                        st.expanded.insert(id(n));
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
            Err(_) => st.scan = None,
        }
    }
    let mut rescan = false;
    if let Some(rx) = &st.work {
        if let Ok(m) = rx.try_recv() {
            st.status = m;
            st.work = None;
            rescan = true;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }
    if !(0.3..=0.85).contains(&st.split) {
        st.split = 0.62;
    }
    let split = rect.left() + rect.width() * st.split;
    let left = egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.max.y)).shrink(8.);
    let right = egui::Rect::from_min_max(egui::pos2(split, rect.min.y), rect.max).shrink(8.);
    let divider = ui.interact(egui::Rect::from_center_size(egui::pos2(split, rect.center().y), egui::vec2(8., rect.height())), egui::Id::new(("storage-split", i)), egui::Sense::drag());
    if divider.hovered() || divider.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if divider.dragged() {
        st.split = (st.split + divider.drag_delta().x / rect.width()).clamp(0.3, 0.85);
    }
    ui.painter().line_segment([egui::pos2(split, rect.top()), egui::pos2(split, rect.bottom())], egui::Stroke::new(1., theme::LINE));
    let mut close = false;
    let mut clean = false;
    // Left: the tree.
    ui.scope_builder(egui::UiBuilder::new().max_rect(left).id_salt(("storage-tree", i)), |ui| {
        ui.horizontal(|ui| {
            ui.heading("Storage");
            if ui.button("✕ Close view").clicked() {
                close = true;
            }
            if ui.add_enabled(st.scan.is_none(), egui::Button::new("⟳ Rescan")).clicked() {
                rescan = true;
            }
            if ui.add_enabled(st.scan.is_none() && st.work.is_none(), theme::action("Clean temp files…")).on_hover_text("Delete caches and finished render jobs' scratch. Renders, exports, projects and settings are kept; unfinished renders are kept unless you tick them in the dialog.").clicked() {
                clean = true;
            }
        });
        let mut sums = std::collections::HashMap::new();
        totals(&st.roots, &mut sums);
        ui.horizontal_wrapped(|ui| {
            for k in [Kind::Renders, Kind::Temp, Kind::Resumable, Kind::Project, Kind::Settings] {
                let b = sums.get(&k).copied().unwrap_or(0);
                ui.label(egui::RichText::new("■").color(k.colour()));
                ui.label(egui::RichText::new(format!("{} {}", k.label(), human(b))).small());
            }
        });
        if !st.status.is_empty() {
            theme::note(ui, st.status.clone());
        }
        if st.scan.is_some() && st.roots.is_empty() {
            ui.spinner();
        }
        ui.separator();
        egui::ScrollArea::both().auto_shrink([false; 2]).show(ui, |ui| {
            let mut toggle = None;
            let mut select = None;
            fn row(ui: &mut egui::Ui, n: &Node, depth: usize, parent: u64, st: &State, toggle: &mut Option<String>, select: &mut Option<String>) {
                let key = id(n);
                let open = st.expanded.contains(&key);
                let (r, _) = ui.allocate_exact_size(egui::vec2(560. + depth as f32 * 22., 26.), egui::Sense::hover());
                let x0 = r.left() + depth as f32 * 22.;
                let p = ui.painter();
                // Tree connector to the parent column.
                if depth > 0 {
                    let mid = r.center().y;
                    p.line_segment([egui::pos2(x0 - 12., r.top() - 13.), egui::pos2(x0 - 12., mid)], egui::Stroke::new(1., theme::LINE));
                    p.line_segment([egui::pos2(x0 - 12., mid), egui::pos2(x0 - 2., mid)], egui::Stroke::new(1., theme::LINE));
                }
                let node = egui::Rect::from_min_size(egui::pos2(x0, r.top() + 2.), egui::vec2(420., 22.));
                let resp = ui.interact(node, egui::Id::new(("storage-node", &key)), egui::Sense::click());
                let sel = st.selected.as_deref() == Some(key.as_str());
                p.rect_filled(node, 4., if sel { theme::ACCENT_DIM } else { theme::RAISED });
                // Share of the parent as a bar along the bottom.
                let share = if parent > 0 { n.bytes as f32 / parent as f32 } else { 1. };
                p.rect_filled(egui::Rect::from_min_size(node.left_bottom() - egui::vec2(0., 3.), egui::vec2(node.width() * share.clamp(0., 1.), 3.)), 1., n.kind.colour());
                p.rect_filled(egui::Rect::from_min_size(node.min, egui::vec2(4., node.height())), 2., n.kind.colour());
                let arrow = if n.children.is_empty() { " " } else if open { "⏷" } else { "⏵" };
                p.text(node.left_center() + egui::vec2(10., 0.), egui::Align2::LEFT_CENTER, format!("{arrow} {}", n.name), egui::FontId::proportional(12.), Color32::WHITE);
                p.text(node.right_center() - egui::vec2(8., 0.), egui::Align2::RIGHT_CENTER, human(n.bytes), egui::FontId::monospace(11.), Color32::from_gray(200));
                if resp.clicked() {
                    *select = Some(key.clone());
                    if !n.children.is_empty() {
                        *toggle = Some(key.clone());
                    }
                }
                resp.on_hover_text(format!("{}\n{} · {} files · {}", n.path.as_ref().map_or(n.name.clone(), |p| p.display().to_string()), human(n.bytes), n.files, n.kind.label()));
                if open {
                    for c in &n.children {
                        row(ui, c, depth + 1, n.bytes, st, toggle, select);
                    }
                }
            }
            ui.spacing_mut().item_spacing.y = 0.;
            for n in &st.roots {
                row(ui, n, 0, n.bytes, st, &mut toggle, &mut select);
            }
            if let Some(k) = toggle {
                if !st.expanded.remove(&k) {
                    st.expanded.insert(k);
                }
            }
            if let Some(k) = select {
                st.selected = Some(k);
            }
        });
    });
    // Right: details and actions for the selected node.
    let selected = st.selected.as_deref().and_then(|k| find(&st.roots, k)).cloned();
    let mut delete = None;
    let mut forget = None;
    let mut preview = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(right).id_salt(("storage-detail", i)), |ui| {
        let Some(n) = &selected else {
            theme::note(ui, "Click a box to see what it is and what you can do with it. Click again to fold or unfold it.");
            return;
        };
        ui.label(egui::RichText::new(&n.name).strong().size(15.));
        if let Some(p) = &n.path {
            ui.label(egui::RichText::new(p.display().to_string()).small().monospace());
        }
        egui::Grid::new(("storage-info", i)).num_columns(2).show(ui, |ui| {
            ui.label("Size");
            ui.label(human(n.bytes));
            ui.end_row();
            ui.label("Files");
            ui.label(n.files.to_string());
            ui.end_row();
            ui.label("Kind");
            ui.label(egui::RichText::new(n.kind.label()).color(n.kind.colour()));
            ui.end_row();
        });
        theme::note(ui, match n.kind {
            Kind::Temp => "Rebuilt automatically when needed. Safe to delete.",
            Kind::Resumable => "An unfinished render's lossless frames. Deleting it means that render starts over.",
            Kind::Renders => "Finished renders and exports. Kept by Clean temp files.",
            Kind::Project => "Your project document, its assets and its local render scratch.",
            Kind::Settings => "Preferences and bookmarks.",
            _ => "A folder mixing several kinds; see the boxes inside.",
        });
        ui.add_space(6.);
        if let Some(p) = n.path.clone().filter(|p| thumbs::is_image(p) || thumbs::is_video(p)) {
            let w = ui.available_width().min(420.);
            let (r, resp) = ui.allocate_exact_size(egui::vec2(w, w * 0.62), egui::Sense::click());
            ui.painter().rect_filled(r, 4., Color32::from_rgb(8, 9, 14));
            if let Some(t) = app.content_ui.thumbs.get(ctx, &p) {
                thumbs::paint_fit(ui.painter(), r, &t);
            }
            if resp.on_hover_text("Click for a large preview").clicked() {
                preview = Some(p);
            }
        }
        if let Some(p) = n.path.clone() {
            ui.horizontal(|ui| {
                if ui.button("Show in file manager").clicked() {
                    let target = if p.is_dir() { p.clone() } else { p.parent().map(|d| d.to_path_buf()).unwrap_or(p.clone()) };
                    #[cfg(windows)]
                    let _ = std::process::Command::new("explorer").arg(&target).spawn();
                    #[cfg(target_os = "macos")]
                    let _ = std::process::Command::new("open").arg(&target).spawn();
                    #[cfg(all(unix, not(target_os = "macos")))]
                    let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
                }
                if ui.add(egui::Button::new(egui::RichText::new("🗑 Delete…").color(theme::ERROR))).clicked() {
                    delete = Some(n.clone());
                }
            });
        } else if n.kind == Kind::Project {
            if ui.button("Forget this project").on_hover_text("Remove it from this list (files stay)").clicked() {
                forget = n.children.first().and_then(|c| c.path.clone());
            }
            if ui.add(egui::Button::new(egui::RichText::new("🗑 Delete project and its files…").color(theme::ERROR))).clicked() {
                delete = Some(n.clone());
            }
        }
    });
    if clean {
        let (mut temp, mut unfinished) = (vec![], vec![]);
        collect_temp(&app.storage_ui.roots, &mut temp, &mut unfinished);
        // Keep the live control channel of this running app.
        temp.retain(|(p, _)| !p.ends_with("viewer-mcp"));
        app.storage_ui.confirm = Some(Confirm::CleanTemp { paths: temp, unfinished, include_unfinished: false });
    }
    if let Some(n) = delete {
        app.storage_ui.confirm = Some(Confirm::Delete { node: n, typed: String::new() });
    }
    if let Some(p) = forget {
        let s = p.display().to_string();
        app.prefs.recent_projects.retain(|x| *x != s);
        let _ = app.prefs.save();
        rescan = true;
    }
    if let Some(p) = preview {
        crate::content_ui::open_preview(app, p);
    }
    confirm_dialog(app, ctx);
    if rescan {
        // Deleted files must not keep showing stale thumbnails.
        app.content_ui.thumbs.clear();
        app.storage_rescan();
    }
    if close {
        app.panels[i].storage_view = false;
    }
}
fn confirm_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(c) = &mut app.storage_ui.confirm else { return };
    let mut go: Option<Vec<PathBuf>> = None;
    let mut cancel = false;
    let modal = egui::Modal::new(egui::Id::new("storage-confirm")).show(ctx, |ui| {
        ui.set_width(460.);
        match c {
            Confirm::CleanTemp { paths, unfinished, include_unfinished } => {
                let total: u64 = paths.iter().map(|p| p.1).sum();
                ui.heading("Clean temporary files?");
                ui.label(format!("Deletes {} item(s), {}: caches and finished render jobs' scratch. Renders, exports, projects and settings are kept.", paths.len(), human(total)));
                if !unfinished.is_empty() {
                    let ub: u64 = unfinished.iter().map(|p| p.1).sum();
                    ui.checkbox(include_unfinished, format!("Also delete {} unfinished render job(s) ({}): they cannot be resumed", unfinished.len(), human(ub)));
                }
                egui::ScrollArea::vertical().max_height(160.).show(ui, |ui| {
                    for (p, b) in paths.iter().chain(if *include_unfinished { unfinished.iter() } else { [].iter() }) {
                        ui.label(egui::RichText::new(format!("{}  {}", human(*b), p.display())).small().monospace());
                    }
                });
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(egui::RichText::new("Delete").color(theme::ERROR))).clicked() {
                        let mut all: Vec<PathBuf> = paths.iter().map(|p| p.0.clone()).collect();
                        if *include_unfinished {
                            all.extend(unfinished.iter().map(|p| p.0.clone()));
                        }
                        go = Some(all);
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            }
            Confirm::Delete { node, typed } => {
                let paths: Vec<PathBuf> = match &node.path {
                    Some(p) => vec![p.clone()],
                    None => node.children.iter().filter_map(|c| c.path.clone()).collect(),
                };
                ui.heading(format!("Delete {}?", node.name));
                ui.label(format!("{} · {} files · {}", human(node.bytes), node.files, node.kind.label()));
                for p in &paths {
                    ui.label(egui::RichText::new(p.display().to_string()).small().monospace());
                }
                ui.label(egui::RichText::new("This cannot be undone (files are not moved to the recycle bin).").color(theme::WARN));
                let precious = node.kind.precious();
                if precious {
                    ui.horizontal(|ui| {
                        ui.label("Type DELETE to confirm:");
                        ui.add(egui::TextEdit::singleline(typed).desired_width(100.));
                    });
                }
                ui.horizontal(|ui| {
                    let ok = !precious || typed.trim() == "DELETE";
                    if ui.add_enabled(ok, egui::Button::new(egui::RichText::new("Delete").color(theme::ERROR))).clicked() {
                        go = Some(paths);
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            }
        }
    });
    if modal.should_close() {
        cancel = true;
    }
    if let Some(paths) = go {
        let blocked: Vec<String> = paths.iter().filter_map(|p| app.storage_guard(p).map(|why| format!("{}: {why}", p.display()))).collect();
        if blocked.is_empty() {
            app.storage_ui.status = "Deleting…".into();
            app.storage_ui.work = Some(delete_paths(paths));
            app.storage_ui.selected = None;
        } else {
            app.storage_ui.status = format!("Not deleted: {}", blocked.join("; "));
        }
        cancel = true;
    }
    if cancel {
        app.storage_ui.confirm = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_classifies_and_summarises() {
        let dir = std::env::temp_dir().join(format!("dl-storage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("cache/timeline-frames")).unwrap();
        fs::create_dir_all(dir.join("exports")).unwrap();
        fs::write(dir.join("cache/timeline-frames/a.bin"), vec![0u8; 1000]).unwrap();
        fs::write(dir.join("exports/zoom.mp4"), vec![0u8; 500]).unwrap();
        fs::write(dir.join("ui-preferences.json"), b"{}").unwrap();
        for k in 0..45 {
            fs::write(dir.join("exports").join(format!("f{k}.png")), [0u8; 10]).unwrap();
        }
        let roots = scan(vec![("App data".into(), dir.clone(), Kind::Folder)]);
        let r = &roots[0];
        assert_eq!(r.bytes, 1000 + 500 + 2 + 450);
        let kind = |name: &str| r.children.iter().find(|c| c.name == name).unwrap().kind;
        assert_eq!(kind("cache"), Kind::Temp);
        assert_eq!(kind("exports"), Kind::Renders);
        assert_eq!(kind("ui-preferences.json"), Kind::Settings);
        let exports = r.children.iter().find(|c| c.name == "exports").unwrap();
        assert_eq!(exports.children.len(), 41, "40 largest plus a summary row");
        let (mut temp, mut unfinished) = (vec![], vec![]);
        collect_temp(&roots, &mut temp, &mut unfinished);
        assert_eq!(temp, vec![(dir.join("cache"), 1000)]);
        let _ = fs::remove_dir_all(dir);
    }
}
