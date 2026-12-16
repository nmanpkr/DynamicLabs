//! Content browser panel view: bookmarks and renders as a tiled, searchable, filterable grid
//! with cached thumbnails, plus a large previewer.
use crate::*;
use eframe::egui::Color32;
use std::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Bookmarks,
    Images,
    Videos,
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Newest,
    Name,
    Largest,
}
#[derive(Clone, Debug)]
pub struct FileItem {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: u64,
}
#[derive(Default)]
pub struct State {
    pub filter: Filter,
    pub sort: Sort,
    pub search: String,
    pub group: String,
    pub tile: f32,
    files: Vec<FileItem>,
    scan: Option<mpsc::Receiver<Vec<FileItem>>>,
    scanned: bool,
    pub thumbs: thumbs::Cache,
    /// Large preview window: the file and its texture (up to 2048 px).
    preview: Option<(PathBuf, Option<egui::TextureHandle>)>,
    preview_rx: Option<mpsc::Receiver<Option<egui::ColorImage>>>,
    confirm_delete: Option<u64>,
}
/// Folders searched for renders: exports (recursively, 3 levels) and the render task outputs.
fn render_dirs(app: &App) -> Vec<PathBuf> {
    let mut d = vec![crate::root()];
    if let Some(p) = app.project.path.as_ref().and_then(|p| p.parent()) {
        d.push(p.join("renders"));
    }
    d
}
fn scan_files(dirs: Vec<PathBuf>) -> Vec<FileItem> {
    fn walk(p: &std::path::Path, depth: usize, out: &mut Vec<FileItem>) {
        let Ok(rd) = fs::read_dir(p) else { return };
        for e in rd.flatten() {
            let path = e.path();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                // Dive / sequence folders: show their video, or their first frame, not every frame.
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if depth < 3 && !name.starts_with('.') {
                    let before = out.len();
                    walk(&path, depth + 1, out);
                    let frames: Vec<usize> = (before..out.len()).filter(|&k| out[k].path.file_name().is_some_and(|f| f.to_string_lossy().starts_with("frame-"))).collect();
                    let has_video = out[before..].iter().any(|f| thumbs::is_video(&f.path));
                    if frames.len() > 1 {
                        let keep = if has_video { None } else { frames.first().copied() };
                        let mut k = 0;
                        out.retain(|_| {
                            let i = k;
                            k += 1;
                            !(frames.contains(&i) && Some(i) != keep)
                        });
                    }
                }
            } else if thumbs::is_image(&path) || thumbs::is_video(&path) {
                let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                out.push(FileItem { path, bytes: m.len(), modified });
            }
        }
    }
    let mut out = vec![];
    for d in dirs {
        walk(&d, 0, &mut out);
    }
    out
}
enum Tile {
    Bookmark(u64),
    File(usize),
}
/// The panel bookmarks are applied to: the active one if it shows an image, else the first
/// image panel.
fn image_panel(app: &App, me: usize) -> Option<usize> {
    if app.active != me && app.panel_view(app.active) == PanelView::Image {
        return Some(app.active);
    }
    (0..app.panels.len()).find(|&k| k != me && app.panel_view(k) == PanelView::Image)
}
pub fn content_view(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, i: usize, rect: egui::Rect) {
    ui.painter_at(rect).rect_filled(rect, 0., theme::BG);
    if !app.content_ui.scanned {
        app.content_ui.scanned = true;
        rescan(app);
    }
    if let Some(rx) = &app.content_ui.scan {
        if let Ok(f) = rx.try_recv() {
            app.content_ui.files = f;
            app.content_ui.scan = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }
    if app.content_ui.tile < 80. {
        app.content_ui.tile = 170.;
    }
    let mut close = false;
    let mut do_rescan = false;
    let mut action: Option<(&'static str, Tile)> = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(10.)).id_salt(("content", i)), |ui| {
        let st = &mut app.content_ui;
        ui.horizontal(|ui| {
            ui.heading("Content");
            if ui.button("✕ Close view").clicked() {
                close = true;
            }
            if ui.add_enabled(st.scan.is_none(), egui::Button::new("⟳ Rescan")).clicked() {
                do_rescan = true;
            }
            ui.add(egui::TextEdit::singleline(&mut st.search).hint_text("Search names, groups, notes, folders…").desired_width(240.));
            theme::segmented(ui, &mut st.filter, &[(Filter::All, "All", "Bookmarks and renders"), (Filter::Bookmarks, "★ Bookmarks", "Saved views"), (Filter::Images, "Images", "PNG renders and exports"), (Filter::Videos, "Videos", "MP4 renders")]);
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Sort").color(theme::MUTED));
            theme::segmented(ui, &mut st.sort, &[(Sort::Newest, "Newest", ""), (Sort::Name, "Name", ""), (Sort::Largest, "Largest", "")]);
            let groups = app.bookmarks.groups();
            if !groups.is_empty() && matches!(st.filter, Filter::All | Filter::Bookmarks) {
                egui::ComboBox::from_id_salt(("content-group", i)).selected_text(if st.group.is_empty() { "All groups".to_string() } else { st.group.clone() }).show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.group, String::new(), "All groups");
                    for g in groups {
                        ui.selectable_value(&mut st.group, g.clone(), g);
                    }
                });
            }
            ui.label(egui::RichText::new("Tiles").color(theme::MUTED));
            ui.add(egui::Slider::new(&mut st.tile, 100.0..=360.).show_value(false));
        });
        ui.separator();
        // Collect matching tiles.
        let q = st.search.to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let hit = |text: &str| words.iter().all(|w| text.to_lowercase().contains(w));
        let mut tiles: Vec<(Tile, String, u64, u64)> = vec![];
        if matches!(st.filter, Filter::All | Filter::Bookmarks) {
            for b in &app.bookmarks.bookmarks {
                if (st.group.is_empty() || b.group == st.group) && hit(&format!("{} {} {} bookmark", b.name, b.group, b.note)) {
                    tiles.push((Tile::Bookmark(b.id), b.name.clone(), b.created, 0));
                }
            }
        }
        if st.filter != Filter::Bookmarks {
            for (k, f) in st.files.iter().enumerate() {
                let video = thumbs::is_video(&f.path);
                if (st.filter == Filter::Videos && !video) || (st.filter == Filter::Images && video) {
                    continue;
                }
                if hit(&f.path.display().to_string()) {
                    let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    tiles.push((Tile::File(k), name, f.modified, f.bytes));
                }
            }
        }
        match st.sort {
            Sort::Newest => tiles.sort_by(|a, b| b.2.cmp(&a.2)),
            Sort::Name => tiles.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase())),
            Sort::Largest => tiles.sort_by(|a, b| b.3.cmp(&a.3)),
        }
        theme::note(ui, format!("{} item(s) · click a bookmark to apply it to the image panel, double-click to open it in a new panel · click a render to preview it", tiles.len()));
        let w = st.tile;
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
                for (tile, name, _, bytes) in tiles {
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, w * 0.62 + 34.), egui::Sense::click());
                    let p = ui.painter_at(r);
                    p.rect_filled(r, 6., if resp.hovered() { theme::ACCENT_DIM } else { theme::RAISED });
                    let img = egui::Rect::from_min_size(r.min + egui::vec2(4., 4.), egui::vec2(w - 8., w * 0.62));
                    p.rect_filled(img, 4., Color32::from_rgb(8, 9, 14));
                    let (thumb, badge, sub) = match &tile {
                        Tile::Bookmark(id) => {
                            let b = app.bookmarks.get(*id);
                            let path = b.and_then(|b| app.bookmarks.thumbnail_path(b));
                            (path, "★", b.map(|b| if b.group.is_empty() { "bookmark".to_string() } else { b.group.clone() }).unwrap_or_default())
                        }
                        Tile::File(k) => {
                            let f = &st.files[*k];
                            (Some(f.path.clone()), if thumbs::is_video(&f.path) { "⏵" } else { "🖼" }, storage_ui::human(bytes))
                        }
                    };
                    if let Some(t) = thumb.as_ref().and_then(|p| st.thumbs.get(ctx, p)) {
                        thumbs::paint_fit(&p, img, &t);
                    }
                    p.text(img.left_top() + egui::vec2(6., 4.), egui::Align2::LEFT_TOP, badge, egui::FontId::proportional(14.), Color32::WHITE);
                    p.text(egui::pos2(r.left() + 6., img.bottom() + 4.), egui::Align2::LEFT_TOP, &name, egui::FontId::proportional(12.), Color32::WHITE);
                    p.text(egui::pos2(r.left() + 6., img.bottom() + 18.), egui::Align2::LEFT_TOP, &sub, egui::FontId::proportional(10.), theme::MUTED);
                    let resp = resp.on_hover_text(&name);
                    if resp.double_clicked() {
                        action = Some(("open", tile));
                    } else if resp.clicked() {
                        action = Some(("click", tile));
                    } else {
                        let t2 = match &tile { Tile::Bookmark(id) => Tile::Bookmark(*id), Tile::File(k) => Tile::File(*k) };
                        resp.context_menu(|ui| {
                            match &t2 {
                                Tile::Bookmark(_) => {
                                    if ui.button("Apply to the image panel").clicked() {
                                        action = Some(("click", Tile::Bookmark(match t2 { Tile::Bookmark(id) => id, _ => 0 })));
                                        ui.close();
                                    }
                                    if ui.button("Open in a new panel").clicked() {
                                        action = Some(("open", Tile::Bookmark(match t2 { Tile::Bookmark(id) => id, _ => 0 })));
                                        ui.close();
                                    }
                                    if ui.add(egui::Button::new(egui::RichText::new("🗑 Delete bookmark…").color(theme::ERROR))).clicked() {
                                        action = Some(("delete", Tile::Bookmark(match t2 { Tile::Bookmark(id) => id, _ => 0 })));
                                        ui.close();
                                    }
                                }
                                Tile::File(k) => {
                                    if ui.button("Preview").clicked() {
                                        action = Some(("click", Tile::File(*k)));
                                        ui.close();
                                    }
                                    if ui.button("Open with the default app").clicked() {
                                        action = Some(("open", Tile::File(*k)));
                                        ui.close();
                                    }
                                    if ui.button("Show in file manager").clicked() {
                                        action = Some(("folder", Tile::File(*k)));
                                        ui.close();
                                    }
                                }
                            }
                        });
                    }
                }
            });
        });
    });
    if let Some((what, tile)) = action {
        match tile {
            Tile::Bookmark(id) => match what {
                "click" => match image_panel(app, i) {
                    Some(t) => match app.apply_bookmark(id, Some(t), true) {
                        Ok(m) => app.toast(m),
                        Err(e) => app.toast_error(e),
                    },
                    None => match app.open_bookmark_in_new_panel(id) {
                        Ok(m) => app.toast(m),
                        Err(e) => app.toast_error(e),
                    },
                },
                "open" => match app.open_bookmark_in_new_panel(id) {
                    Ok(m) => app.toast(m),
                    Err(e) => app.toast_error(e),
                },
                "delete" => app.content_ui.confirm_delete = Some(id),
                _ => {}
            },
            Tile::File(k) => {
                let p = app.content_ui.files[k].path.clone();
                match what {
                    "click" => open_preview(app, p),
                    "open" => open_external(&p, false),
                    "folder" => open_external(&p, true),
                    _ => {}
                }
            }
        }
    }
    if let Some(id) = app.content_ui.confirm_delete {
        let name = app.bookmarks.get(id).map(|b| b.name.clone()).unwrap_or_default();
        let mut done = false;
        let m = egui::Modal::new(egui::Id::new("content-del")).show(ctx, |ui| {
            ui.heading(format!("Delete bookmark “{name}”?"));
            ui.label("Its thumbnail is deleted too. Ctrl+Z does not bring it back.");
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(egui::RichText::new("Delete").color(theme::ERROR))).clicked() {
                    match app.bookmarks.delete(id) {
                        Ok(_) => app.toast(format!("Deleted “{name}”")),
                        Err(e) => app.toast_error(e),
                    }
                    done = true;
                }
                if ui.button("Cancel").clicked() {
                    done = true;
                }
            });
        });
        if done || m.should_close() {
            app.content_ui.confirm_delete = None;
        }
    }
    if do_rescan {
        rescan(app);
    }
    if close {
        app.panels[i].content_view = false;
    }
}
fn rescan(app: &mut App) {
    let dirs = render_dirs(app);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(scan_files(dirs));
    });
    app.content_ui.scan = Some(rx);
}
/// Open a file with the system's default app, or show it in the file manager. The path is a
/// single argument (no shell, no command text).
pub fn open_external(p: &std::path::Path, folder: bool) {
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("explorer");
        if folder {
            c.arg(format!("/select,{}", p.display()));
        } else {
            c.arg(p);
        }
        let _ = c.spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let mut c = std::process::Command::new("open");
        if folder {
            c.arg("-R");
        }
        let _ = c.arg(p).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if folder { p.parent().unwrap_or(p) } else { p };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}
/// Show `p` large in the previewer window (videos: their first frame, with an Open button).
pub fn open_preview(app: &mut App, p: PathBuf) {
    let (tx, rx) = mpsc::channel();
    let q = p.clone();
    std::thread::spawn(move || {
        let img = if thumbs::is_image(&q) {
            image::open(&q).ok().map(|i| {
                let i = if i.width().max(i.height()) > 2048 { i.thumbnail(2048, 2048) } else { i };
                let i = i.to_rgba8();
                egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw())
            })
        } else {
            None
        };
        let _ = tx.send(img);
    });
    app.content_ui.preview = Some((p, None));
    app.content_ui.preview_rx = Some(rx);
}
/// The previewer window (shared by the Content and Storage views).
pub fn preview_window(app: &mut App, ctx: &egui::Context) {
    let st = &mut app.content_ui;
    let Some((path, tex)) = &mut st.preview else { return };
    if let Some(rx) = &st.preview_rx {
        if let Ok(img) = rx.try_recv() {
            *tex = img.map(|i| ctx.load_texture("content-preview", i, egui::TextureOptions::LINEAR));
            st.preview_rx = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    let mut open = true;
    let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let p = path.clone();
    let mut folder = false;
    let mut external = false;
    egui::Window::new(format!("Preview: {title}")).id(egui::Id::new("content-preview")).open(&mut open).default_size([900., 600.]).resizable(true).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(p.display().to_string()).small().monospace());
            if ui.button("Open with the default app").clicked() {
                external = true;
            }
            if ui.button("Show in file manager").clicked() {
                folder = true;
            }
        });
        let avail = ui.available_rect_before_wrap();
        let (r, _) = ui.allocate_exact_size(avail.size().max(egui::vec2(200., 150.)), egui::Sense::hover());
        ui.painter().rect_filled(r, 4., Color32::from_rgb(8, 9, 14));
        match tex {
            Some(t) => thumbs::paint_fit(ui.painter(), r, t),
            None if st.preview_rx.is_some() => {
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "Loading…", egui::FontId::proportional(14.), theme::MUTED);
            }
            None => {
                if let Some(t) = st.thumbs.get(ctx, &p) {
                    thumbs::paint_fit(ui.painter(), r, &t);
                } else {
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "No preview (videos show their first frame when ffmpeg is installed)", egui::FontId::proportional(13.), theme::MUTED);
                }
            }
        }
    });
    if external {
        open_external(&p, false);
    }
    if folder {
        open_external(&p, true);
    }
    if !open {
        app.content_ui.preview = None;
    }
}
