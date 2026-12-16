//! Named bookmarks: return points for interesting places and views.
//!
//! A bookmark stores complete `View` snapshots — source settings, field mapping, projection,
//! appearance, dense-renderer configuration (decimal-string centres keep ~30 significant digits)
//! and camera. A *panel* bookmark stores one view and can be applied to either panel; a
//! *workspace* bookmark stores both views and the layout. Bookmarks live in their own library
//! file, independent of experiment configurations, animation keyframes and selected samples.
use super::*;
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    Panel,
    Workspace,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub note: String,
    pub scope: Scope,
    /// Panel the view was captured from (panel scope).
    pub panel: usize,
    pub views: Vec<View>,
    /// Two-panel era layout name ("Single"/"Split"); read for compatibility, superseded by `grid`.
    #[serde(default, skip_serializing)]
    #[allow(dead_code)]
    pub layout: Option<serde_json::Value>,
    /// Workspace bookmarks: the grid arrangement and panel names.
    #[serde(default)]
    pub grid: Option<layout::Grid>,
    #[serde(default)]
    pub names: Vec<String>,
    pub created: u64,
    #[serde(default)]
    pub thumbnail: Option<String>,
}
impl Bookmark {
    pub fn summary(&self) -> String {
        let describe = |v: &View| {
            let source = format!("{:?}", v.settings.source);
            if v.detail.enabled && matches!(v.settings.source, Source::Mandelbrot | Source::Julia) {
                format!("{source} dense · span {}", v.detail.span_label())
            } else {
                format!("{source} · {}D · zoom {:.3}", v.visual.dimensions, v.zoom)
            }
        };
        match self.scope {
            Scope::Panel => describe(&self.views[0]),
            Scope::Workspace if self.views.len() <= 2 => self
                .views
                .iter()
                .map(describe)
                .collect::<Vec<_>>()
                .join(" | "),
            Scope::Workspace => format!(
                "{} panels: {}, …",
                self.views.len(),
                describe(&self.views[0])
            ),
        }
    }
}
#[derive(Serialize, Deserialize)]
pub struct Library {
    pub schema: u32,
    pub bookmarks: Vec<Bookmark>,
    #[serde(skip)]
    pub path: PathBuf,
}
impl Default for Library {
    fn default() -> Self {
        Self {
            schema: 1,
            bookmarks: vec![],
            path: root().join("bookmarks.json"),
        }
    }
}
use control::validate_view;
impl Library {
    pub fn load(path: PathBuf) -> Result<Self, String> {
        let mut lib = if path.exists() {
            let bytes = fs::read(&path).map_err(|e| e.to_string())?;
            let mut lib: Library = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if lib.schema != 1 {
                return Err("Unsupported bookmark library schema".into());
            }
            // Keep valid bookmarks; skip damaged entries rather than losing the library.
            lib.bookmarks.retain(|b| {
                let count_ok = match b.scope {
                    Scope::Panel => b.views.len() == 1,
                    Scope::Workspace => (1..=MAX_PANELS).contains(&b.views.len()),
                };
                count_ok && b.views.iter().all(|v| validate_view(v).is_ok())
            });
            lib
        } else {
            Library::default()
        };
        lib.path = path;
        Ok(lib)
    }
    pub fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = self.path.with_extension("tmp");
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }
    fn thumbs(&self) -> PathBuf {
        self.path.with_file_name("bookmark-thumbnails")
    }
    pub fn thumbnail_path(&self, b: &Bookmark) -> Option<PathBuf> {
        b.thumbnail.as_ref().map(|t| self.thumbs().join(t))
    }
    pub fn next_id(&self) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(1);
        now.max(self.bookmarks.iter().map(|b| b.id + 1).max().unwrap_or(0))
    }
    pub fn add(&mut self, mut b: Bookmark, thumb: Option<egui::ColorImage>) -> Result<u64, String> {
        b.name = b.name.trim().to_string();
        if b.name.is_empty() {
            b.name = format!("Bookmark {}", self.bookmarks.len() + 1);
        }
        for v in &b.views {
            validate_view(v)?;
        }
        b.id = self.next_id();
        if let Some(image) = thumb {
            let name = format!("{}.png", b.id);
            let dir = self.thumbs();
            if fs::create_dir_all(&dir).is_ok() && save_png(&image, &dir.join(&name)).is_ok() {
                b.thumbnail = Some(name);
            }
        }
        let id = b.id;
        self.bookmarks.push(b);
        self.save()?;
        Ok(id)
    }
    pub fn get(&self, id: u64) -> Option<&Bookmark> {
        self.bookmarks.iter().find(|b| b.id == id)
    }
    pub fn rename(
        &mut self,
        id: u64,
        name: Option<&str>,
        group: Option<&str>,
    ) -> Result<(), String> {
        let b = self
            .bookmarks
            .iter_mut()
            .find(|b| b.id == id)
            .ok_or("Unknown bookmark")?;
        if let Some(n) = name {
            if n.trim().is_empty() {
                return Err("Bookmark names cannot be empty".into());
            }
            b.name = n.trim().to_string();
        }
        if let Some(g) = group {
            b.group = g.trim().to_string();
        }
        self.save()
    }
    pub fn delete(&mut self, id: u64) -> Result<Bookmark, String> {
        let index = self
            .bookmarks
            .iter()
            .position(|b| b.id == id)
            .ok_or("Unknown bookmark")?;
        let b = self.bookmarks.remove(index);
        if let Some(p) = self.thumbnail_path(&b) {
            let _ = fs::remove_file(p);
        }
        self.save()?;
        Ok(b)
    }
    /// Move a bookmark up (negative) or down (positive) in the list.
    pub fn shift(&mut self, id: u64, by: i32) -> Result<(), String> {
        let i = self
            .bookmarks
            .iter()
            .position(|b| b.id == id)
            .ok_or("Unknown bookmark")?;
        let j = (i as i64 + by as i64).clamp(0, self.bookmarks.len() as i64 - 1) as usize;
        let b = self.bookmarks.remove(i);
        self.bookmarks.insert(j, b);
        self.save()
    }
    pub fn groups(&self) -> Vec<String> {
        let mut g: Vec<String> = self.bookmarks.iter().map(|b| b.group.clone()).collect();
        g.sort();
        g.dedup();
        g
    }
}
pub fn save_png(image: &egui::ColorImage, path: &std::path::Path) -> Result<(), String> {
    let bytes: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    image::save_buffer_with_format(
        path,
        &bytes,
        image.size[0] as u32,
        image.size[1] as u32,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|e| e.to_string())
}
/// Save a PNG with text metadata (uncompressed `iTXt` chunks right after the header), e.g.
/// the exact render settings, readable by exiftool, PIL (`Image.open(p).text`) and others.
pub fn save_png_with_metadata(image: &egui::ColorImage, path: &std::path::Path, meta: &[(&str, String)]) -> Result<(), String> {
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let mut png = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut png),
        &bytes,
        image.size[0] as u32,
        image.size[1] as u32,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(path, with_text_chunks(&png, meta)?).map_err(|e| e.to_string())
}
fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}
/// Insert iTXt chunks after IHDR (signature 8 bytes + IHDR chunk 25 bytes).
pub fn with_text_chunks(png: &[u8], meta: &[(&str, String)]) -> Result<Vec<u8>, String> {
    if png.len() < 33 || &png[12..16] != b"IHDR" {
        return Err("Not a PNG".into());
    }
    let mut out = png[..33].to_vec();
    for (key, value) in meta {
        // keyword, NUL, compression flag 0, method 0, empty language, NUL, empty translated, NUL, UTF-8 text
        let mut body = b"iTXt".to_vec();
        body.extend_from_slice(key.as_bytes());
        body.extend_from_slice(&[0, 0, 0, 0, 0]);
        body.extend_from_slice(value.as_bytes());
        out.extend_from_slice(&((body.len() - 4) as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    out.extend_from_slice(&png[33..]);
    Ok(out)
}
/// Text chunks of a PNG (iTXt and tEXt), for reading render settings back.
pub fn png_text(png: &[u8]) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut i = 8;
    while i + 12 <= png.len() {
        let len = u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]) as usize;
        let kind = &png[i + 4..i + 8];
        let Some(data) = png.get(i + 8..i + 8 + len) else { break };
        if kind == b"tEXt" || kind == b"iTXt" {
            if let Some(z) = data.iter().position(|&b| b == 0) {
                let key = String::from_utf8_lossy(&data[..z]).into_owned();
                let text = if kind == b"tEXt" {
                    &data[z + 1..]
                } else {
                    // skip flag, method, language , translated 
                    let mut j = z + 3;
                    for _ in 0..2 {
                        j += data[j..].iter().position(|&b| b == 0).map_or(data.len() - j, |p| p + 1);
                    }
                    &data[j.min(data.len())..]
                };
                out.push((key, String::from_utf8_lossy(text).into_owned()));
            }
        }
        i += 12 + len;
    }
    out
}
fn downscale(image: &egui::ColorImage, width: usize) -> egui::ColorImage {
    let [w, h] = image.size;
    if w == 0 || h == 0 {
        return image.clone();
    }
    let nw = width.min(w).max(1);
    let nh = ((h * nw) / w).max(1);
    let mut pixels = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        for x in 0..nw {
            pixels.push(image.pixels[(y * h / nh) * w + x * w / nw]);
        }
    }
    egui::ColorImage::new([nw, nh], pixels)
}
/// Small preview of a panel as it currently looks (cheap: rendered at thumbnail size).
pub fn thumbnail(app: &App, i: usize) -> Option<egui::ColorImage> {
    let v = &app.experiment.views[i];
    if v.detail.enabled && matches!(v.settings.source, Source::Mandelbrot | Source::Julia) {
        return app.panels[i]
            .detail
            .rendered_image
            .as_ref()
            .map(|im| downscale(im, 160));
    }
    let p = &app.panels[i];
    let cfg = p.computed.as_ref()?;
    if p.data.rows.is_empty() {
        return None;
    }
    let [cw, ch] = p.canvas;
    let w = 160usize;
    let h = ((ch as f64 / cw.max(1) as f64) * w as f64)
        .round()
        .clamp(40., 160.) as usize;
    let rect = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32));
    let mut rendered = v.clone();
    rendered.settings = cfg.clone();
    rendered.visual.point_size = (rendered.visual.point_size * 0.6).max(0.5);
    let (_, items) = visual::scene(&p.data, cfg, &rendered, rect);
    let mut buffer = render3d::Buffer::new(w, h, v.visual.background);
    buffer.draw(&items);
    Some(buffer.image)
}

/// A smooth camera transition toward a bookmark, reusing the timeline's interpolation rules
/// (logarithmic zoom/span, double-double centres, held discrete switches).
pub struct Transition {
    pub from: Vec<View>,
    pub to: Vec<View>,
    pub start: f64,
    pub duration: f64,
}
impl Transition {
    pub fn sample(&self, now: f64) -> (Vec<View>, bool) {
        let t = ((now - self.start) / self.duration).clamp(0., 1.);
        if t >= 1. {
            return (self.to.clone(), true);
        }
        let eased = t * t * (3. - 2. * t);
        let timeline = timeline::Timeline {
            end: 1000,
            keys: vec![
                timeline::Key {
                    frame: 0,
                    views: self.from.clone(),
                },
                timeline::Key {
                    frame: 1000,
                    views: self.to.clone(),
                },
            ],
            ..Default::default()
        };
        let frame = (eased * 1000.).round() as usize;
        (
            timeline
                .sample(frame, &self.to)
                .unwrap_or_else(|_| self.to.clone()),
            false,
        )
    }
}

impl App {
    pub fn capture_bookmark(
        &mut self,
        name: &str,
        group: &str,
        scope: Scope,
        panel: usize,
    ) -> Result<u64, String> {
        let views = match scope {
            Scope::Panel => vec![self.experiment.views[panel].clone()],
            Scope::Workspace => self.experiment.views.to_vec(),
        };
        let thumb = match scope {
            Scope::Panel => thumbnail(self, panel),
            Scope::Workspace => render_png::compose(
                &render_png::Target::Layout(self.experiment.layout.clone()),
                [240, 135],
                |p, s| {
                    Ok(thumbnail(self, p).map_or_else(
                        || egui::ColorImage::filled(s, Color32::from_rgb(12, 13, 17)),
                        |im| render_png::resize(&im, s),
                    ))
                },
            )
            .ok(),
        };
        let b = Bookmark {
            id: 0,
            name: name.into(),
            group: group.into(),
            note: String::new(),
            scope,
            panel,
            views: views
                .into_iter()
                .map(|mut v| {
                    v.visual.spatial_morph = None;
                    v
                })
                .collect(),
            layout: None,
            grid: (scope == Scope::Workspace).then(|| self.experiment.layout.clone()),
            names: if scope == Scope::Workspace {
                self.experiment.names.clone()
            } else {
                vec![]
            },
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            thumbnail: None,
        };
        let id = self.bookmarks.add(b, thumb)?;
        self.bookmark_ui.textures.remove(&id);
        Ok(id)
    }
    /// Return to a bookmark. Panel bookmarks go to `target` (default: the active panel).
    pub fn apply_bookmark(
        &mut self,
        id: u64,
        target: Option<usize>,
        animate: bool,
    ) -> Result<String, String> {
        let b = self.bookmarks.get(id).ok_or("Unknown bookmark")?.clone();
        let mut next = self.experiment.views.clone();
        let touched: Vec<usize> = match b.scope {
            Scope::Panel => {
                let i = target.unwrap_or(self.active);
                if i >= self.panel_count() {
                    return Err(format!("There is no panel {i}"));
                }
                next[i] = b.views[0].clone();
                vec![i]
            }
            Scope::Workspace => {
                next = b.views.clone();
                (0..next.len()).collect()
            }
        };
        next.iter().try_for_each(validate_view)?;
        self.timeline_runtime.playing = false;
        if b.scope == Scope::Workspace {
            // The panel count may differ: rebuild the workspace (keys are padded/truncated by
            // `sync_panels`), and restore the saved arrangement and names.
            let resized = next.len() != self.panel_count();
            if resized {
                self.transition = None;
                self.experiment.views = next.clone();
                self.experiment.names = b.names.clone();
                self.sync_panels();
            }
            self.experiment.names = b.names.clone();
            self.experiment.layout = b
                .grid
                .clone()
                .unwrap_or_else(|| layout::Grid::legacy(next.len()));
            self.experiment.normalize();
            self.active = self.active.min(next.len() - 1);
            if resized {
                for i in 0..self.panel_count() {
                    self.panels[i].detail.force = true;
                    if self.panels[i].computed.as_ref() != Some(&self.experiment.views[i].settings)
                    {
                        self.launch(i);
                    }
                }
                return Ok(format!("Returned to “{}”", b.name));
            }
        }
        let same_sources = touched.iter().all(|&i| {
            self.experiment.views[i].settings == next[i].settings
                && self.experiment.views[i].detail.enabled == next[i].detail.enabled
        });
        let now = self.now;
        if animate && same_sources && !self.prefs.reduce_motion {
            self.transition = Some(Transition {
                from: self.experiment.views.clone(),
                to: next,
                start: now,
                duration: 0.7,
            });
        } else {
            self.transition = None;
            self.experiment.views = next;
            for &i in &touched {
                self.panels[i].detail.force = true;
                if self.panels[i].computed.as_ref() != Some(&self.experiment.views[i].settings) {
                    self.launch(i);
                }
            }
        }
        if let Some(&i) = touched.first() {
            if b.scope == Scope::Panel {
                self.active = i;
            }
        }
        Ok(format!("Returned to “{}”", b.name))
    }
    /// Open a panel bookmark in a new panel (keeps the current panels untouched).
    pub fn open_bookmark_in_new_panel(&mut self, id: u64) -> Result<String, String> {
        let b = self.bookmarks.get(id).ok_or("Unknown bookmark")?.clone();
        let view = b.views.first().cloned().ok_or("Empty bookmark")?;
        validate_view(&view)?;
        let i = self.add_panel(view, b.name.clone(), None)?;
        self.place_new_panel(i);
        self.launch(i);
        Ok(format!("Opened “{}” in {}", b.name, self.panel_name(i)))
    }
    pub fn step_transition(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.transition else { return };
        let (views, done) = t.sample(self.now);
        if views.len() != self.experiment.views.len() {
            self.transition = None;
            return;
        }
        self.experiment.views = views;
        if done {
            self.transition = None;
            for p in &mut self.panels {
                p.detail.force = true;
            }
        } else {
            ctx.request_repaint();
        }
    }
}

#[derive(Default)]
pub struct BookmarkUi {
    pub filter: String,
    pub new_name: String,
    pub new_group: String,
    pub new_scope: Option<Scope>,
    pub renaming: Option<(u64, String, String)>,
    pub confirm_delete: Option<u64>,
    pub textures: std::collections::HashMap<u64, Option<egui::TextureHandle>>,
    pub popup: bool,
}

/// Compact "save bookmark" form, shared by the sidebar tab and the toolbar popup.
pub fn save_form(app: &mut App, ui: &mut egui::Ui) -> bool {
    let mut saved = false;
    let scope = app.bookmark_ui.new_scope.unwrap_or(Scope::Panel);
    let mut scope_choice = scope;
    egui::Grid::new("bookmark-form").num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        theme::row(ui, "Name", "A short name you will recognise later.", |ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut app.bookmark_ui.new_name)
                    .hint_text("e.g. Seahorse valley spiral")
                    .desired_width(190.),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                saved = true;
            }
        });
        theme::row(ui, "Group", "Optional folder for organising bookmarks.", |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut app.bookmark_ui.new_group)
                    .hint_text("optional")
                    .desired_width(130.),
            );
            let groups = app.bookmarks.groups();
            if !groups.iter().all(|g| g.is_empty()) {
                egui::ComboBox::from_id_salt("bookmark-group-pick")
                    .selected_text("⏷")
                    .width(30.)
                    .show_ui(ui, |ui| {
                        for g in groups.iter().filter(|g| !g.is_empty()) {
                            if ui.selectable_label(false, g).clicked() {
                                app.bookmark_ui.new_group = g.clone();
                            }
                        }
                    });
            }
        });
        theme::row(ui, "Captures", "Panel bookmarks store one view and can be recalled into either panel. Workspace bookmarks store both views and the layout.", |ui| {
            theme::segmented(ui, &mut scope_choice, &[
                (Scope::Panel, &format!("{}", app.panel_name(app.active)), "Only the active panel's view (source, mapping, projection, appearance, camera)."),
                (Scope::Workspace, "Whole workspace", "Every panel, their names and the layout."),
            ]);
        });
    });
    app.bookmark_ui.new_scope = Some(scope_choice);
    theme::note(
        ui,
        "Bookmarks are return points. They are separate from timeline keyframes and from selected samples.",
    );
    if ui
        .add(egui::Button::new("★  Save bookmark").fill(theme::ACCENT_DIM))
        .on_hover_text("Ctrl+D")
        .clicked()
    {
        saved = true;
    }
    if saved {
        let name = std::mem::take(&mut app.bookmark_ui.new_name);
        let group = app.bookmark_ui.new_group.clone();
        let active = app.active;
        match app.capture_bookmark(&name, &group, scope_choice, active) {
            Ok(_) => app.toast("Bookmark saved"),
            Err(e) => app.toast_error(e),
        }
    }
    saved
}

pub fn tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        theme::subheading(ui, "Save the current view");
        save_form(app, ui);
        ui.add_space(6.);
        ui.separator();
        ui.horizontal(|ui| {
            theme::subheading(ui, &format!("Library ({})", app.bookmarks.bookmarks.len()));
        });
        ui.add(
            egui::TextEdit::singleline(&mut app.bookmark_ui.filter)
                .hint_text("Filter bookmarks…")
                .desired_width(f32::INFINITY),
        );
        if app.bookmarks.bookmarks.is_empty() {
            theme::note(ui, "No bookmarks yet. Find an interesting view and press Ctrl+D or ★ in the toolbar.");
        }
        let filter = app.bookmark_ui.filter.to_lowercase();
        let groups = app.bookmarks.groups();
        let mut action: Option<(u64, &'static str)> = None;
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            for group in groups {
                let items: Vec<Bookmark> = app
                    .bookmarks
                    .bookmarks
                    .iter()
                    .filter(|b| b.group == group)
                    .filter(|b| {
                        filter.is_empty()
                            || b.name.to_lowercase().contains(&filter)
                            || b.group.to_lowercase().contains(&filter)
                            || b.summary().to_lowercase().contains(&filter)
                    })
                    .cloned()
                    .collect();
                if items.is_empty() {
                    continue;
                }
                ui.add_space(4.);
                ui.label(
                    egui::RichText::new(if group.is_empty() { "Ungrouped".to_string() } else { group.clone() })
                        .color(theme::MUTED)
                        .strong(),
                );
                for b in items {
                    let texture = app
                        .bookmark_ui
                        .textures
                        .entry(b.id)
                        .or_insert_with(|| {
                            let path = app.bookmarks.thumbnail_path(&b)?;
                            let img = image::open(path).ok()?.to_rgba8();
                            let size = [img.width() as usize, img.height() as usize];
                            Some(ctx.load_texture(
                                format!("bookmark-{}", b.id),
                                egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()),
                                egui::TextureOptions::LINEAR,
                            ))
                        })
                        .clone();
                    let frame = egui::Frame::new()
                        .fill(theme::RAISED)
                        .corner_radius(6)
                        .inner_margin(egui::Margin::same(6));
                    let response = frame
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(egui::vec2(72., 46.), egui::Sense::hover());
                                if let Some(t) = &texture {
                                    ui.painter().image(t.id(), rect, egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)), Color32::WHITE);
                                } else {
                                    let bg = b.views[0].visual.background;
                                    ui.painter().rect_filled(rect, 3., Color32::from_rgb(bg[0], bg[1], bg[2]));
                                }
                                ui.vertical(|ui| {
                                    if let Some((id, name, group)) = &mut app.bookmark_ui.renaming {
                                        if *id == b.id {
                                            ui.add(egui::TextEdit::singleline(name).desired_width(150.));
                                            ui.add(egui::TextEdit::singleline(group).hint_text("group").desired_width(150.));
                                            ui.horizontal(|ui| {
                                                if ui.small_button("Save").clicked() {
                                                    action = Some((b.id, "rename-commit"));
                                                }
                                                if ui.small_button("Cancel").clicked() {
                                                    action = Some((b.id, "rename-cancel"));
                                                }
                                            });
                                            return;
                                        }
                                    }
                                    ui.label(egui::RichText::new(&b.name).strong());
                                    let scope = match b.scope {
                                        Scope::Panel => "Panel view".to_string(),
                                        Scope::Workspace => format!("Workspace ({} panels)", b.views.len()),
                                    };
                                    ui.label(egui::RichText::new(scope).small().color(theme::MUTED));
                                    ui.label(egui::RichText::new(b.summary()).small().color(theme::MUTED));
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.;
                                        match b.scope {
                                            Scope::Panel => {
                                                if ui.small_button("Go").on_hover_text(format!("Return to this view in the active panel ({})", app.panel_name(app.active))).clicked() {
                                                    action = Some((b.id, "go-default"));
                                                }
                                                if ui.small_button("+ Panel").on_hover_text("Open this view in a new panel").clicked() {
                                                    action = Some((b.id, "go-new"));
                                                }
                                            }
                                            Scope::Workspace => {
                                                if ui.small_button("Go").on_hover_text("Restore every panel and the layout").clicked() {
                                                    action = Some((b.id, "go"));
                                                }
                                            }
                                        }
                                        if ui.small_button("🖊").on_hover_text("Rename or regroup").clicked() {
                                            action = Some((b.id, "rename"));
                                        }
                                        if ui.small_button("⏶").on_hover_text("Move up").clicked() {
                                            action = Some((b.id, "up"));
                                        }
                                        if ui.small_button("⏷").on_hover_text("Move down").clicked() {
                                            action = Some((b.id, "down"));
                                        }
                                        if app.bookmark_ui.confirm_delete == Some(b.id) {
                                            if ui.small_button(egui::RichText::new("Delete?").color(theme::ERROR)).clicked() {
                                                action = Some((b.id, "delete"));
                                            }
                                        } else if ui.small_button("🗑").on_hover_text("Delete (asks to confirm)").clicked() {
                                            app.bookmark_ui.confirm_delete = Some(b.id);
                                        }
                                    });
                                });
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if response.double_clicked() {
                        action = Some((b.id, "go-default"));
                    }
                    response.on_hover_text("Double-click to return to this view");
                }
            }
        });
        if let Some((id, what)) = action {
            let result = match what {
                "go" | "go-default" => app.apply_bookmark(id, None, true).map(Some),
                "go-new" => app.open_bookmark_in_new_panel(id).map(Some),
                "rename" => {
                    if let Some(b) = app.bookmarks.get(id) {
                        app.bookmark_ui.renaming = Some((id, b.name.clone(), b.group.clone()));
                    }
                    Ok(None)
                }
                "rename-commit" => {
                    let (_, name, group) = app.bookmark_ui.renaming.take().unwrap_or_default();
                    app.bookmarks.rename(id, Some(&name), Some(&group)).map(|_| None)
                }
                "rename-cancel" => {
                    app.bookmark_ui.renaming = None;
                    Ok(None)
                }
                "up" => app.bookmarks.shift(id, -1).map(|_| None),
                "down" => app.bookmarks.shift(id, 1).map(|_| None),
                "delete" => {
                    app.bookmark_ui.confirm_delete = None;
                    app.bookmark_ui.textures.remove(&id);
                    app.bookmarks.delete(id).map(|b| Some(format!("Deleted “{}”", b.name)))
                }
                _ => Ok(None),
            };
            match result {
                Ok(Some(m)) => app.toast(m),
                Ok(None) => {}
                Err(e) => app.toast_error(e),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bookmarks_persist_and_return_exactly_including_deep_coordinates() {
        let dir = root().join("test-smoke/bookmarks");
        let _ = fs::remove_dir_all(&dir);
        let mut app = App::default();
        app.bookmarks = Library::load(dir.join("bookmarks.json")).unwrap();
        let deep = "-0.74364388703715100000000012345";
        app.experiment.views[0].settings.source = Source::Mandelbrot;
        app.experiment.views[0].detail.enabled = true;
        app.experiment.views[0].detail.center = [deep.into(), "0.13182590420533".into()];
        app.experiment.views[0].detail.span = 3.5e-21;
        app.experiment.views[0].yaw = 1.234;
        app.duplicate_panel(0).unwrap();
        let id = app
            .capture_bookmark("Deep", "zoom", Scope::Panel, 0)
            .unwrap();
        let ws = app
            .capture_bookmark("Both", "", Scope::Workspace, 0)
            .unwrap();
        // Wander off, then return into the other panel without animation.
        app.experiment.views[1].detail.center = ["0".into(), "0".into()];
        app.experiment.views[1].yaw = -2.;
        app.apply_bookmark(id, Some(1), false).unwrap();
        assert_eq!(app.experiment.views[1].detail.center[0], deep);
        assert_eq!(app.experiment.views[1].detail.span, 3.5e-21);
        assert_eq!(app.experiment.views[1].yaw, 1.234);
        assert_eq!(app.active, 1);
        // The library reloads from disk with the same contents and order.
        app.bookmarks
            .rename(id, Some("Deep spiral"), Some("favourites"))
            .unwrap();
        app.bookmarks.shift(ws, -5).unwrap();
        let reloaded = Library::load(dir.join("bookmarks.json")).unwrap();
        assert_eq!(reloaded.bookmarks[0].id, ws);
        assert_eq!(reloaded.get(id).unwrap().name, "Deep spiral");
        assert_eq!(reloaded.get(id).unwrap().views[0].detail.center[0], deep);
        assert_eq!(reloaded.get(ws).unwrap().views.len(), 2);
        // A workspace bookmark restores its own panel count and arrangement.
        app.experiment.layout = layout::Grid::new(2, 1, &[1, 0]);
        let ws2 = app
            .capture_bookmark("Two", "", Scope::Workspace, 0)
            .unwrap();
        app.duplicate_panel(0).unwrap();
        app.set_grid(3, 1);
        app.experiment
            .timeline
            .set_key(0, &app.experiment.views.clone());
        app.apply_bookmark(ws2, None, false).unwrap();
        assert_eq!(app.panel_count(), 2);
        assert_eq!(app.experiment.layout.cells, vec![Some(1), Some(0)]);
        assert_eq!(
            app.experiment.timeline.keys[0].views.len(),
            2,
            "keys follow the panel count"
        );
        let opened = app.open_bookmark_in_new_panel(id).unwrap();
        assert!(opened.contains("Panel 3") || app.panel_count() == 3);
        app.bookmarks.delete(id).unwrap();
        assert!(
            Library::load(dir.join("bookmarks.json"))
                .unwrap()
                .get(id)
                .is_none()
        );
        assert!(app.bookmarks.rename(ws, Some("  "), None).is_err());
    }
    #[test]
    fn transitions_interpolate_camera_and_end_exactly() {
        let a = Experiment::default().views;
        let mut b = a.clone();
        b[0].yaw += 1.;
        b[0].zoom *= 4.;
        let t = Transition {
            from: a.clone(),
            to: b.clone(),
            start: 0.,
            duration: 1.,
        };
        let (mid, done) = t.sample(0.5);
        assert!(!done);
        assert!((mid[0].yaw - (a[0].yaw + 0.5)).abs() < 1e-9);
        assert!((mid[0].zoom - a[0].zoom * 2.).abs() < 1e-9);
        let (end, done) = t.sample(2.);
        assert!(done);
        assert_eq!(
            serde_json::to_string(&end).unwrap(),
            serde_json::to_string(&b).unwrap()
        );
    }
}
