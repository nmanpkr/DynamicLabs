#[allow(dead_code)] // groundwork for perturbation deep zoom; used by tests so far
mod big;
mod bigfn;
mod bifurcation;
mod bookmarks;
mod bulb;
#[cfg(test)]
mod native_reference;
mod console;
mod control;
mod storage;
mod dd;
mod expmap;
mod formula;
mod gpu;
mod ifs;
mod ifs_gpu;
mod keep_awake;
mod lyapunov;
mod buddhabrot;
#[allow(dead_code)]
mod raymarch;
mod raymarch_gpu;
mod detail;
mod detail_ui;
mod discover;
mod disk_cache;
mod history;
mod inspector;
mod interface;
mod layout;
mod math;
mod sphere;
mod sieves;
mod nav;
mod nd;
mod node_editor;
mod nodes;
mod palette;
mod prefs;
mod project;
mod render_jobs;
mod render_tasks;
mod storage_ui;
mod json_io;
mod thumbs;
mod content_ui;
mod docs_ui;
mod perf;
mod jit;
mod program;
mod stream;
mod programs;
mod render_follow;
mod farm_ui;
mod netfarm;
mod location;
mod tools;
mod audio;
mod koch;
mod presets;
mod projection_ui;
mod render3d;
mod pixel_dense;
mod render_png;
mod render_ui;
mod theme;
mod timeline;
mod viewport;
mod visual;
use eframe::egui::{self, Color32, Pos2, Vec2};
use interface::Toast;
use math::*;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::mpsc};
use visual::{Visual, screen};
#[derive(Clone, Serialize, Deserialize)]
struct View {
    #[serde(default)]
    detail: detail::Config,
    settings: Settings,
    transform: Transform,
    three_d: bool,
    yaw: f64,
    pitch: f64,
    zoom: f64,
    pan: [f64; 2],
    #[serde(default)]
    visual: Visual,
    /// Research-tool marks (points, rulers, boxes, orbits) at exact coordinates.
    #[serde(default)]
    marks: Vec<tools::Mark>,
    /// Post effects on the finished image (exposure, saturation, flash).
    #[serde(default)]
    fx: audio::Fx,
}
impl Default for View {
    fn default() -> Self {
        Self {
            detail: detail::Config::default(),
            settings: Settings::default(),
            transform: Transform::default(),
            three_d: true,
            yaw: 0.5,
            pitch: 0.4,
            zoom: 1.,
            pan: [0.; 2],
            visual: Visual {
                dimensions: 3,
                ..Visual::default()
            },
            marks: Vec::new(),
            fx: Default::default(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Experiment {
    #[serde(default)]
    timeline: timeline::Timeline,
    schema: u32,
    /// One view per panel. Older files always contain exactly two.
    views: Vec<View>,
    linked: bool,
    overlay: bool,
    /// Optional panel names (empty = "Panel N").
    #[serde(default)]
    names: Vec<String>,
    /// How panels are arranged. Files without a layout get a side-by-side grid on load.
    #[serde(default)]
    layout: layout::Grid,
}
impl Default for Experiment {
    fn default() -> Self {
        Self {
            timeline: Default::default(),
            schema: 1,
            views: vec![presets::MandelbrotPreset::Original.view(&View::default())],
            linked: false,
            overlay: false,
            names: vec![String::new()],
            layout: layout::Grid::default(),
        }
    }
}
impl Experiment {
    /// What a new window or project opens with.
    fn starting() -> Self {
        Self { views: vec![presets::starting_view()], ..Self::default() }
    }
    /// Repair panel-dependent fields after loading or editing (names, layout bounds).
    fn normalize(&mut self) {
        self.names.resize(self.views.len(), String::new());
        self.layout.sanitize(self.views.len());
    }
}
/// Everything the running viewer keeps per panel, besides the persisted `View`.
/// What an editor panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelView {
    Image,
    Nodes,
    Audio,
    Network,
    Storage,
    Content,
    Perf,
}
struct Panel {
    data: Dataset,
    computed: Option<Settings>,
    pending: Option<Settings>,
    receiver: Option<mpsc::Receiver<Result<Dataset, String>>>,
    selected: Option<usize>,
    detail: detail::State,
    pixel_dense: pixel_dense::State,
    texture: Option<egui::TextureHandle>,
    render_key: String,
    canvas: [usize; 2],
    nav: nav::State,
    nav_mode: nav::Mode,
    projection: viewport::ProjectionCache,
    fit_pending: bool,
    timeline_pending: bool,
    cache_texture: Option<egui::TextureHandle>,
    cache_texture_key: String,
    editor: node_editor::State,
    tools: tools::State,
    /// Show the network view (topology and render tasks) in place of this panel.
    network_view: bool,
    /// The panel shows the audio nodes instead of an image.
    audio_view: bool,
    /// The panel shows the storage tree (disk usage and cleanup).
    storage_view: bool,
    /// The panel shows the content browser (bookmarks and renders).
    content_view: bool,
    /// The panel shows the performance monitor.
    perf_view: bool,
    /// Shown in its own OS window instead of the grid.
    popped: bool,
    /// ⏱ Realtime: Time nodes follow a running clock (seconds since it was switched on)
    /// instead of the timeline.
    realtime: Option<f64>,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            data: Dataset::default(),
            computed: None,
            pending: None,
            receiver: None,
            selected: None,
            detail: Default::default(),
            pixel_dense: Default::default(),
            texture: None,
            render_key: String::new(),
            canvas: [1000, 1000],
            nav: Default::default(),
            nav_mode: nav::Mode::Orbit,
            projection: Default::default(),
            fit_pending: false,
            timeline_pending: false,
            cache_texture: None,
            cache_texture_key: String::new(),
            editor: Default::default(),
            tools: Default::default(),
            network_view: false,
            audio_view: false,
            storage_view: false,
            content_view: false,
            perf_view: false,
            realtime: None,
            popped: false,
        }
    }
}
struct App {
    project: project::State,
    cache_settings_ui: disk_cache::SettingsUi,
    farm_ui: farm_ui::FarmUi,
    net_ui: farm_ui::NetUi,
    /// Panel whose Measurements window is open.
    tools_window: Option<usize>,
    /// Audio & modulators window.
    audio_window: bool,
    /// Live colour preview of the audio nodes.
    audio_preview: Option<timeline::AudioPreview>,
    /// Live preview options: system audio instead of the song; draw on the panel.
    audio_live: bool,
    /// Chosen live source (None = default) and the enumerated list.
    audio_source: Option<audio::Source>,
    audio_sources: Vec<audio::Source>,
    audio_on_panel: bool,
    location_ui: location::LocationUi,
    timeline_runtime: timeline::Runtime,
    mcp_enabled: bool,
    mcp_last: String,
    experiment: Experiment,
    panels: Vec<Panel>,
    message: String,
    path: String,
    active: usize,
    animate: bool,
    /// Animate phase: wrap around and keep going.
    animate_loop: bool,
    file_dialog: Option<bool>,
    color_picker: Option<usize>,
    projection_window: bool,
    // Interface state.
    prefs: prefs::Prefs,
    prefs_saved: (f64, String),
    bookmarks: bookmarks::Library,
    bookmark_ui: bookmarks::BookmarkUi,
    transition: Option<bookmarks::Transition>,
    history: history::History,
    palette: palette::State,
    render_ui: render_ui::State,
    toasts: Vec<Toast>,
    now: f64,
    inspector_filter: String,
    jump: Option<&'static str>,
    quick_view_request: Option<usize>,
    focus: bool,
    focus_request: Option<bool>,
    help_open: bool,
    last_autosave: (f64, String),
    viewport_rect: egui::Rect,
    applied_scale: f32,
    workspace_ui: viewport::WorkspaceUi,
    discover: discover::State,
    /// Render tasks waiting for the current render job to finish, and what happened to them.
    render_queue: Vec<render_tasks::Queued>,
    render_queue_log: Vec<String>,
    /// File → Render tasks window: open, and the task file path typed there.
    tasks_open: bool,
    tasks_path: String,
    storage_ui: storage_ui::State,
    content_ui: content_ui::State,
    docs: docs_ui::State,
    perf: perf::State,
    /// Node editor drafts per view: (graph as last compiled, graph being edited). Edits go to
    /// the draft; Compile copies it into the view.
    node_drafts: std::collections::HashMap<usize, (nodes::Graph, nodes::Graph)>,
}
fn root() -> PathBuf {
    storage::data_dir().join("exports")
}
impl Default for App {
    fn default() -> Self {
        let experiment = Experiment::default();
        let panels = experiment.views.iter().map(|_| Panel::default()).collect();
        Self {
            project: Default::default(),
            cache_settings_ui: Default::default(),
            farm_ui: Default::default(),
            net_ui: Default::default(),
            tools_window: None,
            audio_window: false,
            audio_preview: None,
            audio_live: false,
            audio_source: None,
            audio_sources: Vec::new(),
            audio_on_panel: false,
            location_ui: Default::default(),
            timeline_runtime: Default::default(),
            mcp_enabled: false,
            mcp_last: String::new(),
            experiment,
            panels,
            message: String::new(),
            path: root().join("experiment.json").display().to_string(),
            active: 0,
            animate: false,
            animate_loop: true,
            file_dialog: None,
            color_picker: None,
            projection_window: false,
            prefs: Default::default(),
            prefs_saved: (0., String::new()),
            bookmarks: Default::default(),
            bookmark_ui: Default::default(),
            transition: None,
            history: Default::default(),
            palette: Default::default(),
            render_ui: Default::default(),
            toasts: vec![],
            now: 0.,
            inspector_filter: String::new(),
            jump: None,
            quick_view_request: None,
            focus: false,
            focus_request: None,
            help_open: false,
            last_autosave: (0., String::new()),
            viewport_rect: egui::Rect::NOTHING,
            applied_scale: 1.,
            workspace_ui: Default::default(),
            discover: Default::default(),
            render_queue: vec![],
            render_queue_log: vec![],
            tasks_open: false,
            tasks_path: String::new(),
            storage_ui: Default::default(),
            content_ui: Default::default(),
            docs: Default::default(),
            perf: Default::default(),
            node_drafts: Default::default(),
        }
    }
}
/// Hard upper bound on panels: each can hold large datasets and textures.
const MAX_PANELS: usize = 12;
impl App {
    fn panel_count(&self) -> usize {
        self.experiment.views.len()
    }
    fn panel_name(&self, i: usize) -> String {
        match self
            .experiment
            .names
            .get(i)
            .filter(|n| !n.trim().is_empty())
        {
            Some(n) => n.clone(),
            None => format!("Panel {}", i + 1),
        }
    }
    /// Keep runtime panel state aligned with the experiment's views (after undo, loading or
    /// MCP edits). Data stays valid because it is only used when its settings match the view.
    /// Null-source panels with an Iterate node: the pixel-image renderer follows its formula,
    /// iterations and escape radius (z² + c uses the built-in engine with GPU, BLA and the
    /// deepest zoom; other formulas the custom-formula engine). Julia-style wiring (the sample
    /// into z₀, c typed) renders as a Julia plane.
    fn sync_generators(&mut self) {
        use crate::nodes::Op;
        for v in &mut self.experiment.views {
            if v.settings.source != Source::Null {
                if v.settings.generator.is_some() {
                    v.settings.generator = None;
                }
                continue;
            }
            let generator = v.transform.graph.generator_part().map(Box::new);
            if v.settings.generator != generator {
                v.settings.generator = generator;
            }
            let g = &v.transform.graph;
            let Some(it) = g.nodes.iter().find(|n| n.op == Op::Iterate) else { continue };
            let norm: String = it.text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
            let julia = g.links.iter().any(|l| l.to == (it.id, 2)) && !g.links.iter().any(|l| l.to == (it.id, 0));
            let formula = if norm == "z^2+c" || norm == "z*z+c" { String::new() } else { it.text.clone() };
            let d = &mut v.detail;
            d.formula = formula;
            d.formula_bailout = it.param(1).max(2.);
            d.formula_pixel_z = julia && !d.formula.is_empty();
            if julia {
                d.formula_z0 = [it.defaults.first().copied().unwrap_or(0.), it.defaults.get(1).copied().unwrap_or(0.)];
                v.settings.c = d.formula_z0;
            }
            if !d.auto_iterations {
                d.iterations = it.param(0).clamp(10., 1e6) as usize;
            }
        }
    }
    fn sync_panels(&mut self) {
        let n = self.experiment.views.len().max(1);
        if self.experiment.views.is_empty() {
            self.experiment.views.push(View::default());
        }
        self.panels.resize_with(n, Panel::default);
        self.experiment.normalize();
        for k in &mut self.experiment.timeline.keys {
            if k.views.len() != n {
                let fill = self.experiment.views.clone();
                k.views.truncate(n);
                while k.views.len() < n {
                    k.views.push(fill[k.views.len()].clone());
                }
            }
        }
        self.active = self.active.min(n - 1);
    }
    /// Add a panel with `view`. Timeline keys get `key_views` (one per key) or hold the view.
    fn add_panel(
        &mut self,
        view: View,
        name: String,
        key_views: Option<Vec<View>>,
    ) -> Result<usize, String> {
        if self.panel_count() >= MAX_PANELS {
            return Err(format!("At most {MAX_PANELS} panels"));
        }
        let i = self.experiment.views.len();
        for (k, key) in self.experiment.timeline.keys.iter_mut().enumerate() {
            let v = key_views
                .as_ref()
                .and_then(|kv| kv.get(k).cloned())
                .unwrap_or_else(|| view.clone());
            key.views.push(v);
        }
        self.experiment.views.push(view);
        self.experiment.names.push(name);
        self.panels.push(Panel::default());
        self.experiment.normalize();
        Ok(i)
    }
    /// Duplicate panel `i`, including its timeline animation.
    fn duplicate_panel(&mut self, i: usize) -> Result<usize, String> {
        let view = self.experiment.views[i].clone();
        let keys: Vec<View> = self
            .experiment
            .timeline
            .keys
            .iter()
            .map(|k| k.views[i].clone())
            .collect();
        let name = if self.experiment.names[i].is_empty() {
            String::new()
        } else {
            format!("{} copy", self.experiment.names[i])
        };
        let j = self.add_panel(view, name, Some(keys))?;
        // The copy can reuse the computed data.
        self.panels[j].data = self.panels[i].data.clone();
        self.panels[j].computed = self.panels[i].computed.clone();
        self.panels[j].nav_mode = self.panels[i].nav_mode;
        Ok(j)
    }
    fn remove_panel(&mut self, i: usize) -> Result<(), String> {
        if self.panel_count() <= 1 {
            return Err("The workspace needs at least one panel".into());
        }
        if i >= self.panel_count() {
            return Err("No such panel".into());
        }
        self.experiment.views.remove(i);
        self.experiment.names.remove(i);
        for k in &mut self.experiment.timeline.keys {
            if i < k.views.len() {
                k.views.remove(i);
            }
        }
        self.experiment.layout.remove_panel(i);
        self.panels.remove(i);
        self.timeline_runtime.cache_frames.clear();
        if self.active > i || self.active >= self.panel_count() {
            self.active = self.active.saturating_sub(1);
        }
        self.experiment.normalize();
        Ok(())
    }
    /// Bring a panel into view and make it active.
    fn show_panel(&mut self, i: usize) {
        let n = self.panel_count();
        self.experiment.layout.reveal(i, n);
        self.active = i;
    }
}
fn color(v: f64) -> Color32 {
    if !v.is_finite() {
        return Color32::MAGENTA;
    }
    let h = v.rem_euclid(1.) as f32;
    egui::ecolor::Hsva::new(h, 0.8, 0.95, 1.).into()
}
impl App {
    fn launch(&mut self, i: usize) {
        if self.panels[i].receiver.is_some() {
            return;
        }
        let cfg = self.experiment.views[i].settings.clone();
        if let Err(e) = cfg.validate() {
            self.message = e;
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.panels[i].pending = Some(cfg.clone());
        self.panels[i].receiver = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(generate(&cfg));
        });
    }
    fn save(&self) -> Result<(), String> {
        let p = PathBuf::from(&self.path);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(
            p,
            serde_json::to_string_pretty(&self.experiment).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    }
    fn load(&mut self) -> Result<(), String> {
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&self.path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if let Some(views) = value["views"].as_array_mut() {
            for view in views {
                if view.get("visual").is_none() {
                    let mut appearance = Visual::default();
                    appearance.dimensions = if view["three_d"].as_bool() == Some(true) {
                        3
                    } else {
                        2
                    };
                    view["visual"] = serde_json::to_value(appearance).unwrap();
                }
            }
        }
        // Configurations saved before workspace layouts showed their panels side by side.
        if value.get("layout").is_none() {
            let n = value["views"].as_array().map_or(1, |v| v.len());
            value["layout"] = serde_json::to_value(layout::Grid::legacy(n)).unwrap();
        }
        let mut e: Experiment = serde_json::from_value(value).map_err(|e| e.to_string())?;
        e.normalize();
        control::validate(&e)?;
        self.timeline_runtime.playing = false;
        self.timeline_runtime.cache_frames.clear();
        self.panels = e.views.iter().map(|_| Panel::default()).collect();
        self.experiment = e;
        self.active = self.active.min(self.panel_count() - 1);
        if !self.experiment.timeline.keys.is_empty() {
            let frame = self.experiment.timeline.frame;
            timeline::apply(self, frame);
        }
        self.after_load();
        Ok(())
    }
    fn export(&self) -> Result<(), String> {
        self.export_into(&root())
    }
    fn export_into(&self, directory: &std::path::Path) -> Result<(), String> {
        let i = self.active;
        let p = &self.panels[i];
        if p.receiver.is_some()
            || p.data.rows.is_empty()
            || p.computed.as_ref() != Some(&self.experiment.views[i].settings)
        {
            return Err("Generate current settings before export".into());
        }
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        let view = &self.experiment.views[i];
        let rect = egui::Rect::from_min_size(Pos2::ZERO, Vec2::splat(1000.));
        let (points, primitives) = visual::scene(&p.data, p.computed.as_ref().unwrap(), view, rect);
        let mut csv = format!(
            "{},status,projected.x,projected.y,projected.z\n",
            FIELDS.join(",")
        );
        for (s, q) in p.data.rows.iter().zip(&points) {
            csv.push_str(&format!(
                "{},{},{},{},{}\n",
                s.fields
                    .iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(","),
                s.status,
                q[0],
                q[1],
                q[2]
            ));
        }
        let svg = visual::svg(&primitives, view.visual.background);
        fs::write(directory.join(format!("panel-{i}.csv")), csv).map_err(|e| e.to_string())?;
        fs::write(directory.join(format!("panel-{i}.svg")), svg).map_err(|e| e.to_string())?;
        if view.three_d && view.visual.dimensions >= 3 {
            let mut buffer = render3d::Buffer::new(1000, 1000, view.visual.background);
            buffer.draw(&primitives);
            let bytes: Vec<u8> = buffer
                .image
                .pixels
                .iter()
                .flat_map(|c| c.to_srgba_unmultiplied())
                .collect();
            image::save_buffer(
                directory.join(format!("panel-{i}.png")),
                &bytes,
                1000,
                1000,
                image::ColorType::Rgba8,
            )
            .map_err(|e| e.to_string())?;
        }
        let faces = if !p.data.faces.is_empty() {
            p.data.faces.clone()
        } else {
            visual::topology(&view.settings, p.data.rows.len(), view.visual.mesh_stride).faces
        };
        if !faces.is_empty() {
            let mut obj = String::from(
                "# Exploratory projected geometry; see matching JSON for source/settings\n",
            );
            for p in &points {
                obj += &format!("v {} {} {}\n", p[0], p[1], p[2]);
            }
            for f in faces {
                if f.iter().all(|&j| points[j].iter().all(|x| x.is_finite())) {
                    obj += &format!("f {} {} {}\n", f[0] + 1, f[1] + 1, f[2] + 1);
                }
            }
            fs::write(directory.join(format!("panel-{i}.obj")), obj).map_err(|e| e.to_string())?;
        }
        let meta = serde_json::json!({"schema":1,"view":view,"equation":view.visual.equation(&view.transform),"precision":"f64 exploratory","warning":p.data.warning,"fields":FIELDS});
        fs::write(
            directory.join(format!("panel-{i}.json")),
            serde_json::to_string_pretty(&meta).unwrap(),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn poll_generation(&mut self, ctx: &egui::Context) {
        let visible = self.experiment.layout.visible();
        for i in 0..self.panel_count() {
            if let Some(rx) = &self.panels[i].receiver {
                match rx.try_recv() {
                    Ok(result) => {
                        match result {
                            Ok(d) => {
                                let changed = self.panels[i]
                                    .computed
                                    .as_ref()
                                    .zip(self.panels[i].pending.as_ref())
                                    .is_some_and(|(a, b)| a.source != b.source);
                                if (changed && !self.panels[i].timeline_pending)
                                    || self.panels[i].fit_pending
                                {
                                    visual::fit(&mut self.experiment.views[i], &d);
                                    self.panels[i].fit_pending = false;
                                }
                                self.panels[i].data = d;
                                self.panels[i].computed = self.panels[i].pending.take();
                                self.panels[i].selected = None;
                            }
                            Err(e) => {
                                self.toast_error(e);
                                self.panels[i].pending = None;
                            }
                        }
                        self.panels[i].receiver = None;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.toast_error("Computation worker failed");
                        self.panels[i].receiver = None;
                    }
                    _ => {
                        ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    }
                }
            } else if self.panels[i].computed.is_none()
                && (visible.contains(&i) || i == self.active)
            {
                // Hidden panels compute when shown, so a large workspace stays responsive.
                self.launch(i);
            }
        }
    }
}
impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.now = ctx.input(|i| i.time);
        self.guard_close(&ctx);
        if (self.applied_scale - self.prefs.ui_scale).abs() > 1e-3
            && !ctx.input(|i| i.pointer.any_down())
        {
            ctx.set_zoom_factor(self.prefs.ui_scale);
            self.applied_scale = self.prefs.ui_scale;
        }
        self.sync_panels();
        self.sync_generators();
        self.poll_control(&ctx);
        self.sync_panels();
        for state in self.panels.iter_mut().map(|p| &mut p.detail) {
            detail::poll_batch(state);
            if state.batch_busy {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        self.poll_generation(&ctx);
        render_follow::poll(self, &ctx);
        self.poll_render_jobs(&ctx);
        render_follow::sync_awake(self);
        self.poll_discovery(&ctx);
        if let Some(k) = self.quick_view_request.take() {
            self.apply_quick_view(k);
        }
        if self.animate {
            let i = self.active;
            if self.experiment.views[i].settings.source == Source::Lissajous
                && self.panels[i].receiver.is_none()
            {
                // Phase runs over one turn (the slider's range). Loop wraps it; otherwise the
                // animation stops at the end, so the panel settles instead of computing forever.
                let p = &mut self.experiment.views[i].settings.phase;
                *p += 0.02;
                if *p > std::f64::consts::TAU {
                    if self.animate_loop {
                        *p -= std::f64::consts::TAU;
                    } else {
                        *p = std::f64::consts::TAU;
                        self.animate = false;
                    }
                }
                self.launch(i);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
        if let Some(f) = self.focus_request.take() {
            self.set_focus(&ctx, f);
        }
        self.step_transition(&ctx);
        self.shortcuts(&ctx);
        if !self.focus {
            self.menus(ui);
            let mut open = self.prefs.sidebar_open;
            let shown = egui::Panel::left("inspector")
                .default_size(self.prefs.sidebar_width)
                .size_range(260.0..=640.)
                .frame(
                    egui::Frame::new()
                        .fill(theme::PANEL)
                        .inner_margin(egui::Margin::symmetric(10, 4)),
                )
                .show_collapsible(ui, &mut open, |ui| inspector::sidebar(self, ui));
            if let Some(r) = shown {
                let w = r.response.rect.width();
                if open && w >= 260. {
                    self.prefs.sidebar_width = w;
                }
            }
            self.prefs.sidebar_open = open;
        }
        timeline::panel(self, ui);
        self.viewport_rect = ui.available_rect_before_wrap();
        viewport::central(self, ui);
        self.dialogs(&ctx);
        project::dialogs(self, &ctx);
        // Search covers whatever is on screen: index it once when the search box opens.
        if self.palette.open && !self.palette.indexed {
            self.palette.screen = docs_ui::index_screen(&ctx, &[egui::Id::new("command-palette")]);
            self.palette.indexed = true;
        }
        docs_ui::window(self, &ctx);
        let idle = !ctx.input(|i| i.pointer.any_down())
            && !self.panels.iter().any(|p| p.nav.moving)
            && self.transition.is_none();
        self.history
            .observe(&self.experiment, idle, self.now, "edit");
        self.autosave(false);
        if self.now - self.prefs_saved.0 > 2. {
            self.prefs_saved.0 = self.now;
            let text = serde_json::to_string(&self.prefs).unwrap_or_default();
            if text != self.prefs_saved.1 && self.prefs.save().is_ok() {
                self.prefs_saved.1 = text;
            }
        }
    }
    fn on_exit(&mut self) {
        self.autosave(true);
        let _ = self.prefs.save();
    }
}
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|x| x == "--mcp-stdio") {
        control::stdio();
        return Ok(());
    }
    if let Some(i) = args.iter().position(|x| x == "--farm") {
        let Some(path) = args.get(i + 1) else {
            eprintln!("--farm needs a checkpoint.json path");
            std::process::exit(2);
        };
        match render_jobs::farm(std::path::Path::new(path), &std::sync::atomic::AtomicBool::new(false), &std::sync::atomic::AtomicUsize::new(0)) {
            Ok(n) => println!("farm: rendered {n} frames; no unclaimed frames left"),
            Err(e) => {
                eprintln!("farm: {e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    // Commands for a running app: hand the work to it over the local control channel instead
    // of opening another window (a second instance would fight over files and be left behind).
    if let Some(i) = args.iter().position(|x| x == "--send") {
        let (Some(tool), json) = (args.get(i + 1), args.get(i + 2).map_or("{}", |s| s.as_str())) else {
            eprintln!("--send needs a tool name and optional JSON arguments");
            std::process::exit(2);
        };
        let parsed = if let Some(p) = json.strip_prefix('@') { fs::read_to_string(p).map_err(|e| e.to_string()) } else { Ok(json.to_string()) };
        match parsed.and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())).and_then(|a| control::send(tool, &a)) {
            Ok(v) => println!("{v}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if let Some(i) = args.iter().position(|x| x == "--render") {
        let Some(file) = args.get(i + 1) else {
            eprintln!("--render needs a task file");
            std::process::exit(2);
        };
        let path = std::path::absolute(file).unwrap_or_else(|_| PathBuf::from(file));
        let headless = args.iter().any(|x| x == "--headless");
        let wait = args.iter().any(|x| x == "--wait");
        if !headless && control::running() {
            match control::send("render_tasks", &serde_json::json!({"action":"queue","path":path})) {
                Ok(v) => println!("queued in the running app: {v}"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
            if wait {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    match control::send("render_tasks", &serde_json::json!({"action":"status"})) {
                        Ok(v) => {
                            println!("{v}");
                            if v["busy"] == false && v["queued"] == 0 {
                                break;
                            }
                        }
                        Err(e) => {
                            eprintln!("{e}");
                            std::process::exit(1);
                        }
                    }
                }
            }
            return Ok(());
        }
        if let Err(e) = render_tasks::headless(&path) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.iter().any(|x| x == "--help") {
        println!(
            "dynamics-lab [--project FILE] [--config FILE] [--panel N JSON|@FILE]... [--left JSON|@FILE] [--right JSON|@FILE] [--layout 1|2|2v|3|4|6|8|CxR] [--active N|left|right] [--fit] [--mcp] | --farm CHECKPOINT | --render TASKS.json [--wait] [--headless] | --send TOOL [JSON|@FILE]\n--project opens a full workspace and saved render checkpoints. --config loads a legacy configuration. --panel merges view fields into panel N (0-based), creating panels as needed; --left/--right are panels 0/1. --layout arranges the grid. --fit fits generated geometry. --mcp enables local controls. --mcp-stdio runs the MCP bridge without a window. --farm CHECKPOINT renders unclaimed frames of a render job whose scratch folder is shared (e.g. on a network drive), as a helper machine. --render TASKS.json queues a render task file in the running app (when one is open with MCP on; --wait follows progress) or renders it here without a window (--headless forces that). --send TOOL JSON calls one control tool (as MCP) in the running app and prints the result."
        );
        return Ok(());
    }
    console::detach_if_own_console();
    let mut startup = App::default();
    startup.prefs = prefs::Prefs::load();
    match bookmarks::Library::load(root().join("bookmarks.json")) {
        Ok(lib) => startup.bookmarks = lib,
        Err(e) => eprintln!("Bookmark library not loaded: {e}"),
    }
    // Launch patches keep merging into the plain defaults they were written for.
    if !args.iter().any(|a| matches!(a.as_str(), "--panel" | "--left" | "--right")) {
        startup.experiment = Experiment::starting();
    }
    if let Err(e) = control::startup(&mut startup, &args) {
        eprintln!("Launch error: {e}");
        std::process::exit(2);
    }
    if startup.project.path.is_none() { startup.recover_render_checkpoints(); }
    startup.history.clear(&startup.experiment);
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("Mathematical Dynamics Laboratory")
            .with_icon(theme::app_icon())
            // Fits a 1080p work area with the taskbar; maximise for more room.
            .with_inner_size([1500., 860.])
            .with_min_inner_size([900., 560.]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Mathematical Dynamics Laboratory",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            cc.egui_ctx.set_zoom_factor(startup.prefs.ui_scale);
            startup.applied_scale = startup.prefs.ui_scale;
            Ok(Box::new(startup))
        }),
    );
    if let Err(e) = &result {
        console::show_error(&format!("Dynamics Lab could not open its window:\n\n{e}\n\nUpdating your graphics driver may fix this."));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bulb_exports_depth_png_and_spatial_obj() {
        let mut app = App::default();
        app.experiment.views[0].settings.source = Source::Mandelbulb;
        app.experiment.views[0].transform.axes = [0, 1, 9];
        app.experiment.views[0].visual.fill = true;
        app.experiment.views[0].visual.points = false;
        app.experiment.views[0].settings.resolution = 24;
        app.experiment.views[0].settings.steps = 8;
        let cfg = app.experiment.views[0].settings.clone();
        app.panels[0].data = generate(&cfg).unwrap();
        app.panels[0].computed = Some(cfg);
        let path = root().join("test-smoke/bulb-export");
        app.export_into(&path).unwrap();
        let png = image::open(path.join("panel-0.png")).unwrap();
        assert_eq!((png.width(), png.height()), (1000, 1000));
        let obj = fs::read_to_string(path.join("panel-0.obj")).unwrap();
        assert!(obj.lines().any(|l| l.starts_with("f ")));
        assert_eq!(
            obj.lines().filter(|l| l.starts_with("v ")).count(),
            app.panels[0].data.rows.len()
        );
    }
    #[test]
    fn configuration_export_and_ui_smoke() {
        let mut app = App::default();
        let dir = root().join("test-smoke");
        fs::create_dir_all(&dir).unwrap();
        app.path = dir.join("experiment.json").display().to_string();
        app.experiment.views[0].settings.source = Source::ZetaPath;
        app.experiment.views[0].settings.resolution = 16;
        app.experiment.views[0].settings.c = [0.5, 0.];
        app.duplicate_panel(0).unwrap();
        app.save().unwrap();
        app.load().unwrap();
        assert_eq!(
            app.panel_count(),
            2,
            "panels and layout survive a save/load round trip"
        );
        for i in 0..2 {
            let cfg = app.experiment.views[i].settings.clone();
            app.panels[i].data = generate(&cfg).unwrap();
            app.panels[i].computed = Some(cfg);
        }
        app.export_into(&dir).unwrap();
        assert!(dir.join("panel-0.csv").exists());
        let meta: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("panel-0.json")).unwrap()).unwrap();
        assert_eq!(meta["precision"], "f64 exploratory");
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        app.color_picker = Some(0);
        app.projection_window = true;
        let view = &mut app.experiment.views[0];
        view.visual.set_dimensions(9, &view.transform);
        // Open every inspector section and dialog, then cycle through the main UI states.
        for s in &inspector::SECTIONS {
            app.prefs.sections.insert(s.id.into(), true);
        }
        app.help_open = true;
        app.cache_settings_ui.open = true;
        app.render_ui.open(
            render_ui::Tab::Video,
            render_png::Target::Layout(app.experiment.layout.clone()),
        );
        app.bookmark_ui.popup = true;
        let mut frame = eframe::Frame::_new_kittest();
        let mut run = |app: &mut App| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1500., 900.),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
            assert!(!output.shapes.is_empty());
        };
        run(&mut app);
        run(&mut app);
        // Regression: frames without input must never toggle the command palette.
        assert!(!app.palette.open);
        app.palette.open = true;
        app.palette.query = "flight".into();
        app.set_grid(2, 2);
        app.workspace_ui.dragging = Some(1);
        app.prefs.sidebar_tab = prefs::SidebarTab::Bookmarks;
        app.render_ui.tab = render_ui::Tab::Sequence;
        run(&mut app);
        app.palette.open = false;
        app.set_nav_mode(0, nav::Mode::Fly);
        app.prefs.sidebar_tab = prefs::SidebarTab::Controls;
        app.experiment.views[1].detail.enabled = true;
        app.experiment.views[1].settings.source = Source::Mandelbrot;
        app.workspace_ui.dragging = None;
        app.experiment.layout.maximized = Some(1);
        app.focus = true;
        run(&mut app);
        app.experiment.layout.maximized = None;
        app.set_grid(4, 2);
        app.new_panel_from_template(4);
        run(&mut app);
        app.focus = false;
        app.inspector_filter = "light".into();
        run(&mut app);
        app.experiment.views[0].settings.c[0] = 0.6;
        assert!(app.export().is_err());
    }
    #[test]
    fn sidebar_keeps_its_width_for_every_source_and_mode() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut frame = eframe::Frame::_new_kittest();
        let mut app = App { experiment: Experiment::starting(), ..App::default() };
        for s in &inspector::SECTIONS {
            app.prefs.sections.insert(s.id.into(), true);
        }
        for source in SOURCES {
            presets::switch_source(&mut app.experiment.views[0], source);
            for pixels in [false, true] {
                app.experiment.views[0].detail.enabled = pixels;
                for _ in 0..3 {
                    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(1500., 860.))), ..Default::default() };
                    let _ = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
                }
                assert!((app.prefs.sidebar_width - 330.).abs() < 1., "{source:?}, pixels {pixels}: {}", app.prefs.sidebar_width);
            }
        }
    }
    #[test]
    fn every_source_opens_with_something_to_see() {
        let mut empty = vec![];
        for source in SOURCES {
            let mut v = presets::starting_view();
            presets::switch_source(&mut v, source);
            if v.detail.enabled && inspector::dense_applies(&v) {
                continue;
            }
            let data = generate(&v.settings).unwrap();
            visual::fit(&mut v, &data);
            let image = render3d::render_scene(&data, &v.settings, &v, [400, 300], 1);
            let [r, g, b] = v.visual.background;
            let lit = image.pixels.iter().filter(|c| **c != Color32::from_rgb(r, g, b)).count();
            eprintln!("{source:?}: {lit} of 120000 pixels drawn");
            if lit < 100 {
                empty.push((source, lit));
            }
        }
        assert!(empty.is_empty(), "almost nothing drawn: {empty:?}");
    }
    #[test]
    fn all_sources_bounded_generation() {
        for source in SOURCES {
            let mut cfg = Settings::default();
            cfg.source = source;
            cfg.resolution = 16;
            cfg.steps = 20;
            if source == Source::Logistic {
                cfg.bounds = [2.5, 4., 0., 1.];
            }
            let data = generate(&cfg).unwrap();
            assert!(!data.rows.is_empty(), "{source:?}");
        }
    }
}
