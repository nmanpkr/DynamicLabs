//! Menus, toolbar, keyboard shortcuts, dialogs and notifications.
use super::*;
use crate::{nav, palette::Cmd, theme};

/// Result of reading the global (modifier) shortcuts for one frame.
enum Global {
    Nothing,
    Palette,
    Run(Cmd),
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub time: f64,
    pub duration: f64,
}
impl Toast {
    pub fn info(text: impl Into<String>, now: f64) -> Self {
        Self {
            text: text.into(),
            error: false,
            time: now,
            duration: 4.,
        }
    }
    pub fn error(text: impl Into<String>, now: f64) -> Self {
        Self {
            text: text.into(),
            error: true,
            time: now,
            duration: 7.,
        }
    }
}

impl App {
    pub fn toast(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.message = text.clone();
        self.toasts.push(Toast::info(text, self.now));
    }
    pub fn toast_error(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.message = text.clone();
        self.toasts.push(Toast::error(text, self.now));
    }
    pub fn set_focus(&mut self, ctx: &egui::Context, on: bool) {
        if self.focus == on {
            return;
        }
        self.focus = on;
        if self.prefs.os_fullscreen_in_focus {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
        if on {
            self.toast("Focus mode — Esc or F11 restores the controls");
        }
    }
    pub fn copy_launch_command(&mut self, ctx: &egui::Context) {
        match self.save() {
            Ok(()) => {
                ctx.copy_text(format!(
                    "\"{}\" --config \"{}\" --active {}{}",
                    std::env::current_exe().unwrap_or_default().display(),
                    self.path,
                    self.active,
                    if self.mcp_enabled { " --mcp" } else { "" }
                ));
                self.toast("Saved the setup and copied a launch command");
            }
            Err(e) => self.toast_error(e),
        }
    }
    pub fn autosave_path() -> PathBuf {
        root().join("autosave.json")
    }
    pub fn previous_autosave_path() -> PathBuf {
        root().join("autosave-previous-session.json")
    }
    pub fn recover_previous_session(&mut self) -> Result<(), String> {
        let path = Self::previous_autosave_path();
        if !path.exists() {
            return Err("No previous-session autosave yet".into());
        }
        let keep = std::mem::replace(&mut self.path, path.display().to_string());
        let result = self.load();
        self.path = keep;
        result
    }
    pub fn autosave(&mut self, force: bool) {
        if !force && self.now - self.last_autosave.0 < 60. {
            return;
        }
        self.last_autosave.0 = self.now;
        let Ok(text) = serde_json::to_string_pretty(&self.experiment) else {
            return;
        };
        if !force && text == self.last_autosave.1 {
            return;
        }
        let path = Self::autosave_path();
        // First autosave of this session: keep the previous session's file, so relaunching
        // with another configuration cannot overwrite unsaved work from last time.
        if self.last_autosave.1.is_empty() && path.exists() {
            let _ = fs::copy(&path, Self::previous_autosave_path());
        }
        let tmp = path.with_extension("tmp");
        if fs::create_dir_all(root()).is_ok()
            && fs::write(&tmp, &text).is_ok()
            && fs::rename(&tmp, &path).is_ok()
        {
            self.last_autosave.1 = text;
        }
    }
    pub fn recover_autosave(&mut self) -> Result<(), String> {
        let path = Self::autosave_path();
        if !path.exists() {
            return Err("No autosaved session yet".into());
        }
        let keep = std::mem::replace(&mut self.path, path.display().to_string());
        let result = self.load();
        self.path = keep;
        result
    }
    pub fn after_load(&mut self) {
        self.history.clear(&self.experiment);
        self.transition = None;
    }
    /// The single place that executes user commands from menus, shortcuts and the palette.
    pub fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        let i = self.active;
        match cmd {
            Cmd::Generate => self.launch(i),
            Cmd::Fit => {
                let (views, panels) = (&mut self.experiment.views, &self.panels);
                if views[i].visual.sphere.enabled {
                    views[i].visual.sphere = crate::sphere::Camera { enabled:true, ..Default::default() };
                } else if views[i].detail.enabled && inspector::dense_applies(&views[i]) {
                    let canvas = panels[i].canvas;
                    detail_ui::home(&mut views[i], canvas[0] as f64 / canvas[1].max(1) as f64);
                    self.panels[i].detail.pilot_running = false;
                    self.panels[i].detail.force = true;
                } else if panels[i].data.rows.is_empty() {
                    self.toast_error("No data to fit yet");
                } else {
                    visual::fit(&mut views[i], &panels[i].data);
                }
            }
            // A pixel image has no 3-D camera: resetting it means framing the whole picture.
            Cmd::ResetCamera if self.experiment.views[i].detail.enabled && inspector::dense_applies(&self.experiment.views[i]) => self.run(Cmd::Fit, ctx),
            Cmd::ResetCamera => {
                let (views, panels) = (&mut self.experiment.views, &self.panels);
                nav::reset(&mut views[i], &panels[i].data);
            }
            Cmd::Nav(m) => self.set_nav_mode(i, m),
            Cmd::Grid(c, r) => self.set_grid(c, r),
            Cmd::ShowPanel(k) => {
                if k < self.panel_count() {
                    self.show_in_active_cell(k);
                }
            }
            Cmd::NewPanel(k) => self.new_panel_from_template(k),
            Cmd::DuplicatePanel => self.duplicate_active(),
            Cmd::NodeEditor => self.open_node_editor(i),
            Cmd::Discover => self.discover.open = true,
            Cmd::ClosePanel => self.close_panel(i),
            Cmd::Maximize => self.toggle_maximize(i),
            Cmd::Focus => {
                let on = !self.focus;
                self.set_focus(ctx, on);
            }
            Cmd::Sidebar => self.prefs.sidebar_open = !self.prefs.sidebar_open,
            Cmd::Timeline => self.prefs.timeline_open = !self.prefs.timeline_open,
            Cmd::Dimensions(n) => {
                let (views, panels) = (&mut self.experiment.views, &self.panels);
                if projection_ui::set_dimensions(&mut views[i], n, &panels[i].data) {
                    self.toast("Camera switched to 3D so the Z axis is visible");
                }
            }
            Cmd::Toggle(what) => {
                let v = &mut self.experiment.views[i];
                match what {
                    "points" => v.visual.points = !v.visual.points,
                    "lines" => v.visual.lines = !v.visual.lines,
                    "fill" => {
                        v.visual.fill = !v.visual.fill;
                        if !v.visual.fill {
                            v.visual.points = true;
                        }
                    }
                    "wireframe" => v.visual.wireframe = !v.visual.wireframe,
                    "lighting" => v.visual.lighting = !v.visual.lighting,
                    "axes" => v.visual.axes = !v.visual.axes,
                    "perspective" => {
                        if v.visual.perspective {
                            v.visual.perspective = false;
                            if self.panels[i].nav_mode == nav::Mode::Fly {
                                self.panels[i].nav_mode = nav::Mode::Orbit;
                            }
                            let (views, panels) = (&mut self.experiment.views, &self.panels);
                            visual::fit(&mut views[i], &panels[i].data);
                        } else {
                            let (views, panels) = (&mut self.experiment.views, &self.panels);
                            views[i].three_d = true;
                            nav::enable_perspective(&mut views[i], &panels[i].data);
                        }
                    }
                    "linked" => self.experiment.linked = !self.experiment.linked,
                    _ => {}
                }
            }
            Cmd::Preset(k) => self.apply_quick_view(k),
            Cmd::Art(0) => {
                presets::lace_snowflake(&mut self.experiment.views[i]);
                self.panels[i].detail.force = true;
                self.toast("Loaded preset: Lace snowflake (Ctrl+Z to undo)");
            }
            Cmd::Art(_) => {
                presets::switch_source(&mut self.experiment.views[i], Source::KochSnowflake);
                self.launch(i);
                self.toast("Loaded preset: Koch snowflake (Ctrl+Z to undo)");
            }
            Cmd::Look(k) => (presets::LOOKS[k].2)(&mut self.experiment.views[i].visual),
            Cmd::Source(s) => {
                presets::switch_source(&mut self.experiment.views[i], s);
                self.launch(i);
            }
            Cmd::Section(id) => {
                self.prefs.sidebar_open = true;
                self.prefs.sidebar_tab = prefs::SidebarTab::Controls;
                self.inspector_filter.clear();
                self.jump = Some(id);
                if self.focus {
                    self.set_focus(ctx, false);
                }
            }
            Cmd::Bookmark(id) => match self.apply_bookmark(id, None, true) {
                Ok(m) => self.toast(m),
                Err(e) => self.toast_error(e),
            },
            Cmd::SaveBookmark => self.bookmark_ui.popup = true,
            Cmd::Png(layout) => self.render_ui.open(render_ui::Tab::Image, self.render_target(layout)),
            Cmd::Video(layout) => {
                self.render_ui.video_source = render_ui::VideoSource::Timeline;
                self.render_ui.open(render_ui::Tab::Video, self.render_target(layout));
            }
            Cmd::ZoomVideo => {
                self.render_ui.video_source = render_ui::VideoSource::ZoomFlight;
                self.render_ui.open(render_ui::Tab::Video, self.render_target(false));
            }
            Cmd::Save => {
                if let Some(path) = self.project.path.clone() {
                    match self.save_project_at(path) { Ok(()) => self.toast("Project saved"), Err(e) => self.toast_error(e) }
                } else { self.project_dialog(true); }
            }
            Cmd::SaveAs => self.project_dialog(true),
            Cmd::Open => self.project_dialog(false),
            Cmd::Undo => self.undo(),
            Cmd::Redo => self.redo(),
            Cmd::Key => self.timeline_key(),
            Cmd::DeleteKey => self.timeline_delete_key(),
            Cmd::Play => self.timeline_toggle_play(),
            Cmd::Cache => {
                if let Err(e) = timeline::start_cache(self) {
                    self.toast_error(e);
                }
            }
            Cmd::Dense => {
                let v = &mut self.experiment.views[i];
                if inspector::dense_applies(v) {
                    v.detail.enabled = !v.detail.enabled;
                    self.panels[i].detail.force = v.detail.enabled;
                } else {
                    self.toast_error("The dense renderer is available for Mandelbrot and Julia sources");
                }
            }
            Cmd::Export => match self.export() {
                Ok(()) => self.toast(format!("Exported {} to {}", self.panel_name(i), root().display())),
                Err(e) => self.toast_error(e),
            },
            Cmd::Help => self.help_open = !self.help_open,
            Cmd::Guide(k) => self.open_topic(k),
            Cmd::Flash(k) => {
                if let Some(t) = self.palette.screen.get(k) {
                    let r = t.rect;
                    self.flash(r);
                }
            }
            Cmd::RecoverAutosave => match self.recover_autosave() {
                Ok(()) => self.toast("Recovered the last autosaved session (Ctrl+Z is not needed — your file on disk is unchanged)"),
                Err(e) => self.toast_error(e),
            },
        }
    }
    pub fn undo(&mut self) {
        let current = self.experiment.clone();
        if let Some(e) = self.history.undo(&current) {
            self.restore_experiment(e);
            self.toast("Undone");
        } else {
            self.toast("Nothing to undo");
        }
    }
    pub fn redo(&mut self) {
        let current = self.experiment.clone();
        if let Some(e) = self.history.redo(&current) {
            self.restore_experiment(e);
            self.toast("Redone");
        } else {
            self.toast("Nothing to redo");
        }
    }
    pub fn render_target(&self, layout: bool) -> render_png::Target {
        if layout {
            render_png::Target::Layout(self.experiment.layout.clone())
        } else {
            render_png::Target::Panels(vec![self.active])
        }
    }
    pub(crate) fn restore_experiment(&mut self, e: Experiment) {
        self.transition = None;
        self.experiment = e;
        self.sync_panels();
        for i in 0..self.panel_count() {
            self.panels[i].detail.force = true;
            if self.panels[i].computed.as_ref() != Some(&self.experiment.views[i].settings)
                && self.panels[i].receiver.is_none()
            {
                self.launch(i);
            }
        }
    }

    pub fn shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let captured = self.panels.iter().any(|p| p.nav.captured);
        // Escape: release the mouse first, then close the top-most overlay, then leave focus mode.
        if !self.palette.open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if captured {
                self.release_all_captures(ctx);
            } else if self.panels.get(self.active).is_some_and(|p| p.editor.open) && !typing {
                self.panels[self.active].editor.open = false;
            } else if self.workspace_ui.dragging.is_some() {
                self.workspace_ui.dragging = None;
            } else if self.experiment.layout.maximized.is_some() && !self.focus {
                self.experiment.layout.maximized = None;
            } else if self.bookmark_ui.popup {
                self.bookmark_ui.popup = false;
            } else if self.help_open {
                self.help_open = false;
            } else if self.file_dialog.is_some() {
                self.file_dialog = None;
            } else if self.color_picker.is_some() {
                self.color_picker = None;
            } else if self.render_ui.open {
                self.render_ui.open = false;
            } else if self.focus {
                self.set_focus(ctx, false);
            } else if typing {
                ctx.memory_mut(|m| m.stop_text_input());
            }
        }
        let cmd = ctx.input_mut(|i| {
            use egui::{Key, Modifiers as M};
            // Ctrl+K toggles the palette; everything else is a command.
            if i.consume_key(M::COMMAND, Key::K) {
                return Global::Palette;
            }
            let mut c = None;
            let mut on = |m: M, k: Key, cmd: Cmd, c: &mut Option<Cmd>| {
                if c.is_none() && i.consume_key(m, k) {
                    *c = Some(cmd);
                }
            };
            // Most specific first: extra Shift/Alt are ignored by `consume_key`.
            on(M::COMMAND | M::SHIFT, Key::S, Cmd::SaveAs, &mut c);
            on(M::COMMAND, Key::S, Cmd::Save, &mut c);
            on(M::COMMAND, Key::O, Cmd::Open, &mut c);
            on(M::COMMAND, Key::D, Cmd::SaveBookmark, &mut c);
            on(M::COMMAND, Key::B, Cmd::Sidebar, &mut c);
            on(M::COMMAND, Key::T, Cmd::Timeline, &mut c);
            for (key, cols, rows) in [
                (Key::Num1, 1, 1),
                (Key::Num2, 2, 1),
                (Key::Num3, 3, 1),
                (Key::Num4, 2, 2),
                (Key::Num6, 3, 2),
                (Key::Num8, 4, 2),
            ] {
                on(M::COMMAND, key, Cmd::Grid(cols, rows), &mut c);
            }
            for (k, key) in [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ]
            .into_iter()
            .enumerate()
            {
                on(M::ALT, key, Cmd::ShowPanel(k), &mut c);
            }
            on(M::COMMAND | M::SHIFT, Key::N, Cmd::DuplicatePanel, &mut c);
            on(M::COMMAND, Key::M, Cmd::Maximize, &mut c);
            on(M::NONE, Key::F11, Cmd::Focus, &mut c);
            on(M::NONE, Key::F1, Cmd::Help, &mut c);
            on(M::COMMAND, Key::Enter, Cmd::Generate, &mut c);
            on(M::COMMAND, Key::R, Cmd::Png(false), &mut c);
            if !typing {
                on(M::COMMAND | M::SHIFT, Key::Z, Cmd::Redo, &mut c);
                on(M::COMMAND, Key::Z, Cmd::Undo, &mut c);
                on(M::COMMAND, Key::Y, Cmd::Redo, &mut c);
            }
            c.map_or(Global::Nothing, Global::Run)
        });
        match cmd {
            Global::Palette => {
                self.palette.open = !self.palette.open;
                self.palette.query.clear();
                self.palette.selected = 0;
                self.release_all_captures(ctx);
                return;
            }
            Global::Run(c) => {
                self.run(c, ctx);
                return;
            }
            Global::Nothing => {}
        }
        // Single-key shortcuts never fire while typing, in the palette, or while flying with
        // the keyboard (WASD/QE/Space belong to the flight then).
        if typing || self.palette.open {
            return;
        }
        let hovered_viewport = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| {
            let layer = ctx.layer_id_at(p);
            layer.is_some_and(|l| l.order == egui::Order::Background)
                && self.viewport_rect.contains(p)
        });
        let flying = captured
            || nav::effective(
                self.panels[self.active].nav_mode,
                &self.experiment.views[self.active],
            ) == nav::Mode::Fly
                && hovered_viewport;
        // A focused button would also react to Space; leave Space to it.
        let nothing_focused = ctx.memory(|m| m.focused().is_none());
        let cmd = ctx.input_mut(|i| {
            use egui::{Key, Modifiers as M};
            let mut c = None;
            let mut on = |m: M, k: Key, cmd: Cmd, c: &mut Option<Cmd>| {
                if c.is_none() && i.consume_key(m, k) {
                    *c = Some(cmd);
                }
            };
            on(M::NONE, Key::Home, Cmd::Fit, &mut c);
            on(M::SHIFT, Key::K, Cmd::DeleteKey, &mut c);
            on(M::NONE, Key::K, Cmd::Key, &mut c);
            if hovered_viewport || captured {
                on(M::NONE, Key::O, Cmd::Nav(nav::Mode::Orbit), &mut c);
                on(M::NONE, Key::P, Cmd::Nav(nav::Mode::Pan), &mut c);
                on(M::NONE, Key::F, Cmd::Nav(nav::Mode::Fly), &mut c);
            }
            if !flying && nothing_focused {
                on(M::NONE, Key::Space, Cmd::Play, &mut c);
            }
            c
        });
        if let Some(c) = cmd {
            self.run(c, ctx);
            return;
        }
        let step = self.timeline_runtime.step.max(1) as i64;
        let (back, fwd, prev, next) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::Comma),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Period),
                i.consume_key(egui::Modifiers::NONE, egui::Key::OpenBracket),
                i.consume_key(egui::Modifiers::NONE, egui::Key::CloseBracket),
            )
        });
        if back {
            self.timeline_step(-step);
        }
        if fwd {
            self.timeline_step(step);
        }
        if prev {
            self.timeline_jump_key(false);
        }
        if next {
            self.timeline_jump_key(true);
        }
    }

    pub fn menus(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("menu")
            .frame(
                egui::Frame::new()
                    .fill(theme::PANEL)
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    self.file_menu(ui, &ctx);
                    self.edit_menu(ui, &ctx);
                    self.view_menu(ui, &ctx);
                    self.audio_menu(ui);
                    ui.menu_button("Network", |ui| {
                        if ui.button("🗺 Network map (panel)").on_hover_text("Topology of computers running this app, render tasks and their workers").clicked() {
                            self.open_network_panel();
                            ui.close();
                        }
                        let on = self.prefs.networking;
                        if ui.button(if on { "✈ Turn networking off" } else { "🖧 Turn networking on" }).clicked() {
                            crate::farm_ui::set_networking(self, !on);
                            ui.close();
                        }
                        if ui.button("Host / join…").on_hover_text("Host the running render or help another computer (join code, manual address)").clicked() {
                            self.net_ui.open = true;
                            ui.close();
                        }
                        if ui.button("Shared-folder farm helper…").clicked() {
                            self.farm_ui.open = true;
                            ui.close();
                        }
                    });
                    ui.menu_button("Help", |ui| {
                        if ui.button("Guide").on_hover_text("How to use the editor, with links that take you to each feature (also found by Ctrl+K)").clicked() {
                            self.open_topic(0);
                            ui.close();
                        }
                        if ui
                            .add(egui::Button::new("Shortcuts & navigation").shortcut_text("F1"))
                            .clicked()
                        {
                            self.help_open = true;
                        }
                        if ui
                            .add(egui::Button::new("Command palette").shortcut_text("Ctrl+K"))
                            .clicked()
                        {
                            self.palette.open = true;
                        }
                    });
                    ui.add_space(12.);
                    self.toolbar(ui, &ctx);
                });
            });
    }
    fn file_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.menu_button("File", |ui| {
            if ui.button("New Project").on_hover_text("A fresh Mandelbrot pixel image. Undo (Ctrl+Z) restores the previous ones.").clicked() {
                self.project.path = None;
                self.experiment = Experiment::starting();
                self.panels = self.experiment.views.iter().map(|_| Panel::default()).collect();
                self.active = 0;
                self.animate = false;
                self.timeline_runtime.cache_frames.clear();
            }
            if ui.add(egui::Button::new("Open Project...").shortcut_text("Ctrl+O")).clicked() { self.project_dialog(false); }
            if ui.button("Render tasks from file…").on_hover_text("Queue renders described in a JSON task file (zooms, stills, timelines, PNG sequences) written outside the editor").clicked() {
                self.tasks_open = true;
                ui.close();
            }
            ui.menu_button("New panel", |ui| {
                if ui.button("Duplicate active panel").clicked() {
                    self.duplicate_active();
                    ui.close();
                }
                if ui.button("🗺 Network map").clicked() {
                    self.open_network_panel();
                    ui.close();
                }
                if ui.button("🖼 Content").clicked() {
                    self.open_view_panel(crate::PanelView::Content, "Content");
                    ui.close();
                }
                if ui.button("Performance").clicked() {
                    self.open_view_panel(crate::PanelView::Perf, "Performance");
                    ui.close();
                }
                if ui.button("🗁 Storage").clicked() {
                    self.open_view_panel(crate::PanelView::Storage, "Storage");
                    ui.close();
                }
            });
            if ui.add(egui::Button::new("Save Project").shortcut_text("Ctrl+S")).clicked() { self.run(Cmd::Save,ctx); }
            if ui.add(egui::Button::new("Save Project As...").shortcut_text("Ctrl+Shift+S")).clicked() { self.project_dialog(true); }
            if ui.button("Render scratch storage...").clicked() {
                self.project.settings_open = true; self.project.scratch_draft = self.prefs.scratch_location.clone(); self.project.error.clear();
            }
            if ui.button("Location import / export…").on_hover_text("Kalles Fraktaler .kfr and Fraktaler 3 .toml locations").clicked() {
                self.location_ui.open = true;
                ui.close();
            }
            ui.menu_button("Legacy configuration", |ui| {
                if ui.button("Open configuration...").clicked() { self.file_dialog = Some(false); }
                if ui.button("Export configuration...").clicked() { self.file_dialog = Some(true); }
            });
            if ui.button("Recover autosaved session").on_hover_text("The workspace is autosaved every minute and on exit to desktop/exports/autosave.json").clicked() {
                self.run(Cmd::RecoverAutosave, ctx);
            }
            if ui.add_enabled(Self::previous_autosave_path().exists(), egui::Button::new("Recover previous session")).on_hover_text("The autosave from before this session started (desktop/exports/autosave-previous-session.json), e.g. after the app was relaunched with another configuration").clicked() {
                match self.recover_previous_session() {
                    Ok(()) => self.toast("Recovered the previous session's autosave"),
                    Err(e) => self.toast_error(e),
                }
            }
            ui.separator();
            ui.menu_button("Render", |ui| {
                if ui.add(egui::Button::new("PNG of the active panel…").shortcut_text("Ctrl+R")).clicked() {
                    self.run(Cmd::Png(false), ctx);
                }
                if ui.button("PNG of the layout as arranged…").clicked() {
                    self.run(Cmd::Png(true), ctx);
                }
                ui.separator();
                if ui.button("MP4 of the timeline…").clicked() {
                    self.timeline_runtime.last = self.experiment.timeline.end;
                    self.run(Cmd::Video(self.experiment.layout.visible().len() > 1), ctx);
                }
                if ui.button("MP4 zoom flight (dense panel)…").clicked() {
                    self.run(Cmd::ZoomVideo, ctx);
                }
                if ui.button("PNG sequences…").clicked() {
                    self.render_ui.open(render_ui::Tab::Sequence, self.render_target(false));
                }
                ui.separator();
                if ui.button("Render jobs…").on_hover_text("Running, paused and saved renders: progress, resume, pause, open setup").clicked() {
                    self.render_ui.jobs_open = true;
                    ui.close();
                }
                let recent = self.recent_job_checkpoints();
                if ui.add_enabled(!recent.is_empty(), egui::Button::new("Return to last render's setup")).on_hover_text("Load the editor state (views, timeline) the most recent render was made from. Ctrl+Z goes back.").clicked() {
                    match self.open_job_setup(&recent[0]) {
                        Ok(m) => self.toast(m),
                        Err(e) => self.toast_error(e),
                    }
                    ui.close();
                }
                ui.menu_button("Open setup of a render", |ui| {
                    if recent.is_empty() { ui.label("No saved renders"); }
                    for p in recent.iter().take(15) {
                        let label = render_jobs::Checkpoint::read(p).map(|cp| format!("{} to {}", cp.recipe.label(), cp.destination.file_name().map_or_else(String::new, |n| n.to_string_lossy().into()))).unwrap_or_else(|e| format!("(unreadable) {e}"));
                        if ui.button(label).on_hover_text(p.display().to_string()).clicked() {
                            match self.open_job_setup(p) {
                                Ok(m) => self.toast(m),
                                Err(e) => self.toast_error(e),
                            }
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.button("Render farm helper…").on_hover_text("Help render a job from another machine through a shared scratch folder").clicked() {
                    self.farm_ui.open = true;
                    ui.close();
                }
            });
            if ui.button("Export active panel data (CSV · SVG · OBJ · JSON)").clicked() {
                self.run(Cmd::Export, ctx);
            }
            ui.separator();
            ui.menu_button("MCP remote control", |ui| {
                ui.checkbox(&mut self.mcp_enabled, "Enable local MCP control");
                theme::note(ui, "Local file queue for an MCP client on this computer; no network listener.");
                if ui.button("Copy MCP client configuration").clicked() {
                    ctx.copy_text(control::client_config().to_string());
                    self.toast("MCP client configuration copied");
                }
                if ui.button("Copy launch command for this setup").clicked() {
                    self.copy_launch_command(ctx);
                }
                theme::note(ui, format!("{} tools, including panels, layout, navigation and bookmarks.", control::tools()["tools"].as_array().map_or(0, |t| t.len())));
            });
            if ui.button("Settings…").on_hover_text("Cache storage location, RAM/disk budgets and cleanup policies").clicked(){self.cache_settings_ui.draft=self.prefs.cache.clone();self.cache_settings_ui.open=true;self.release_all_captures(ctx);ui.close();}
            ui.separator();
            if ui.button("Exit").clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
    fn edit_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.menu_button("Edit", |ui| {
            let undo = self
                .history
                .undo_label()
                .map(|l| format!("Undo {l}"))
                .unwrap_or_else(|| "Undo".into());
            if ui
                .add_enabled(
                    self.history.can_undo(),
                    egui::Button::new(undo).shortcut_text("Ctrl+Z"),
                )
                .clicked()
            {
                self.run(Cmd::Undo, ctx);
            }
            if ui
                .add_enabled(
                    self.history.can_redo(),
                    egui::Button::new("Redo").shortcut_text("Ctrl+Y"),
                )
                .clicked()
            {
                self.run(Cmd::Redo, ctx);
            }
            ui.separator();
            if ui
                .add(egui::Button::new("Bookmark this view…").shortcut_text("Ctrl+D"))
                .clicked()
            {
                self.bookmark_ui.popup = true;
            }
            if ui
                .add(egui::Button::new("Find command or setting…").shortcut_text("Ctrl+K"))
                .clicked()
            {
                self.palette.open = true;
            }
        });
    }
    fn audio_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Audio", |ui| {
            if ui.button("♫ Audio nodes (in active panel)").on_hover_text("Song or live system audio, modulator chains and the live preview, in the active panel").clicked() {
                self.show_panel_view(self.active, crate::PanelView::Audio);
                ui.close();
            }
            if ui.button("Audio nodes as window…").on_hover_text("The same controls as a floating window (can pop out to its own OS window)").clicked() {
                self.audio_window = true;
                ui.close();
            }
            ui.separator();
            let running = self.audio_preview.is_some();
            let can = self.audio_live || self.experiment.timeline.audio.is_some();
            if ui.add_enabled(can || running, egui::Button::new(if running { "⏹ Stop live preview" } else { "⏵ Live preview" })).on_hover_text("Apply the colour chains to the active panel in time with the music (set a song or live input first)").clicked() {
                if running {
                    self.audio_preview = None;
                } else {
                    crate::timeline::start_audio_preview(self);
                }
                ui.close();
            }
            ui.menu_button("Apply preset", |ui| {
                for (name, mods) in crate::audio::presets() {
                    if ui.button(name).on_hover_text("Adds these modulator chains to the timeline").clicked() {
                        self.experiment.timeline.mods.extend(mods);
                        ui.close();
                    }
                }
            });
            let n = self.experiment.timeline.mods.len();
            if ui.add_enabled(n > 0, egui::Button::new(format!("Clear {n} modulator chain(s)"))).clicked() {
                self.experiment.timeline.mods.clear();
                ui.close();
            }
            ui.separator();
            let song = self.experiment.timeline.audio.as_deref().map_or("no song set".into(), |s| std::path::Path::new(s).file_name().map_or(s.to_string(), |f| f.to_string_lossy().into_owned()));
            ui.label(egui::RichText::new(format!("Song: {song}")).weak());
        });
    }
    fn view_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.menu_button("View", |ui| {
            ui.label(egui::RichText::new("Active panel shows").weak());
            for (view, label) in [(crate::PanelView::Image, "🖼 Image"), (crate::PanelView::Nodes, "⊞ Nodes (mapping & colour)"), (crate::PanelView::Audio, "♫ Audio nodes")] {
                if ui.selectable_label(self.panel_view(self.active) == view, label).clicked() {
                    self.show_panel_view(self.active, view);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Discover (minibrots, Julia likeness)…").clicked() {
                self.discover.open = true;
            }
            if ui.button("🖧 Network farm…").on_hover_text("Find other copies of this app on your network and spread renders over them (no shared folder needed)").clicked() {
                self.net_ui.open = true;
                ui.close();
            }
            ui.menu_button("Layout", |ui| {
                for (label, cols, rows, hint) in crate::layout::PRESETS {
                    let g = &self.experiment.layout;
                    let selected = g.cols == cols && g.rows == rows;
                    let shortcut = if matches!(label, "2v") {
                        String::new()
                    } else {
                        format!("Ctrl+{label}")
                    };
                    if ui
                        .add(egui::Button::selectable(selected, hint).shortcut_text(shortcut))
                        .clicked()
                    {
                        self.run(Cmd::Grid(cols, rows), ctx);
                    }
                }
                ui.separator();
                if ui
                    .add(
                        egui::Button::new("Maximize / restore active panel")
                            .shortcut_text("Ctrl+M"),
                    )
                    .clicked()
                {
                    self.run(Cmd::Maximize, ctx);
                }
                if ui.button("Equal cell sizes").clicked() {
                    self.experiment.layout.equalize();
                }
            });
            ui.menu_button("Panels", |ui| {
                for k in 0..self.panel_count() {
                    let shortcut = if k < 9 {
                        format!("Alt+{}", k + 1)
                    } else {
                        String::new()
                    };
                    if ui
                        .add(
                            egui::Button::selectable(
                                self.active == k,
                                format!("{}  {}", k + 1, self.panel_name(k)),
                            )
                            .shortcut_text(shortcut),
                        )
                        .clicked()
                    {
                        self.run(Cmd::ShowPanel(k), ctx);
                    }
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Duplicate active panel").shortcut_text("Ctrl+Shift+N"))
                    .clicked()
                {
                    self.run(Cmd::DuplicatePanel, ctx);
                }
                ui.menu_button("New panel", |ui| {
                    for (k, (name, _)) in presets::templates().iter().enumerate() {
                        if ui.button(*name).clicked() {
                            self.run(Cmd::NewPanel(k), ctx);
                        }
                    }
                });
                if ui
                    .add_enabled(
                        self.panel_count() > 1,
                        egui::Button::new("Close active panel"),
                    )
                    .clicked()
                {
                    self.run(Cmd::ClosePanel, ctx);
                }
            });
            ui.separator();
            if ui
                .add(
                    egui::Button::selectable(self.prefs.sidebar_open, "Inspector")
                        .shortcut_text("Ctrl+B"),
                )
                .clicked()
            {
                self.prefs.sidebar_open = !self.prefs.sidebar_open;
            }
            if ui
                .add(
                    egui::Button::selectable(self.prefs.timeline_open, "Timeline track")
                        .shortcut_text("Ctrl+T"),
                )
                .clicked()
            {
                self.prefs.timeline_open = !self.prefs.timeline_open;
            }
            if ui
                .add(egui::Button::new("Focus mode").shortcut_text("F11"))
                .clicked()
            {
                self.run(Cmd::Focus, ctx);
            }

            ui.separator();
            for (m, key) in [
                (nav::Mode::Orbit, "O"),
                (nav::Mode::Pan, "P"),
                (nav::Mode::Fly, "F"),
            ] {
                if ui
                    .add(
                        egui::Button::selectable(
                            self.panels[self.active].nav_mode == m,
                            format!("Navigate: {}", m.label()),
                        )
                        .shortcut_text(key),
                    )
                    .clicked()
                {
                    self.run(Cmd::Nav(m), ctx);
                }
            }
            if ui
                .add(egui::Button::new("Fit view").shortcut_text("Home"))
                .clicked()
            {
                self.run(Cmd::Fit, ctx);
            }
            ui.separator();
            ui.menu_button("Data embedding", |ui| {
                for n in 1..=9 {
                    if ui
                        .add(egui::Button::selectable(
                            self.experiment.views[self.active].visual.dimensions == n,
                            format!("{n}D"),
                        ))
                        .clicked()
                    {
                        self.run(Cmd::Dimensions(n), ctx);
                    }
                }
            });
            ui.menu_button("Appearance", |ui| {
                for (k, (name, hint, _)) in presets::LOOKS.iter().enumerate() {
                    if ui.button(*name).on_hover_text(*hint).clicked() {
                        self.run(Cmd::Look(k), ctx);
                    }
                }
                ui.separator();
                if ui.button("Background colour…").clicked() {
                    self.color_picker = Some(self.active);
                }
            });
        });
    }
    fn toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui
            .add_enabled(self.history.can_undo(), egui::Button::new("⮨"))
            .on_hover_text(format!(
                "Undo {}(Ctrl+Z)",
                self.history
                    .undo_label()
                    .map(|l| format!("{l} "))
                    .unwrap_or_default()
            ))
            .clicked()
        {
            self.run(Cmd::Undo, ctx);
        }
        if ui
            .add_enabled(self.history.can_redo(), egui::Button::new("⮩"))
            .on_hover_text("Redo (Ctrl+Y)")
            .clicked()
        {
            self.run(Cmd::Redo, ctx);
        }
        if ui
            .button("★")
            .on_hover_text("Bookmark this view (Ctrl+D)")
            .clicked()
        {
            self.bookmark_ui.popup = true;
        }
        if ui
            .button("⛶ Focus")
            .on_hover_text("Viewport only (F11). Esc restores the controls.")
            .clicked()
        {
            self.run(Cmd::Focus, ctx);
        }
        if ui
            .add(
                egui::Button::new(egui::RichText::new("Search…   Ctrl+K").color(theme::MUTED))
                    .min_size(egui::vec2(150., 22.)),
            )
            .on_hover_text("Find any command, setting, source or bookmark")
            .clicked()
        {
            self.palette.open = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::farm_ui::network_chip(self, ui);
            let (text, color) = if self.mcp_enabled {
                ("⏺ MCP", theme::OK)
            } else {
                ("○ MCP off", theme::MUTED)
            };
            if theme::chip(ui, text, color)
                .interact(egui::Sense::click())
                .on_hover_text(if self.mcp_enabled {
                    format!(
                        "Local MCP control is listening. Last: {}",
                        if self.mcp_last.is_empty() {
                            "—"
                        } else {
                            &self.mcp_last
                        }
                    )
                } else {
                    "Local MCP control is off. Click for settings.".to_string()
                })
                .clicked()
            {
                self.run(Cmd::Section("workspace"), ctx);
            }
            if let Some(p) = render_ui::overall_progress(self) {
                if theme::chip(ui, &format!("⏺ Rendering {:.0}%", p * 100.), theme::ACCENT).interact(egui::Sense::click()).on_hover_text("Click for details and a live preview").clicked() {
                    self.render_ui.jobs_open = true;
                }
                ui.spinner();
            }
        });
    }

    pub fn dialogs(&mut self, ctx: &egui::Context) {
        crate::disk_cache::settings_window(self, ctx);
        render_ui::dialog(self, ctx);
        palette::show(self, ctx);
        discover::window(self, ctx);
        render_ui::jobs_window(self, ctx);
        crate::farm_ui::window(self, ctx);
        crate::farm_ui::net_window(self, ctx);
        crate::location::window(self, ctx);
        crate::tools::window(self, ctx);
        crate::timeline::audio_window(self, ctx);
        self.tasks_window(ctx);
        crate::viewport::popped_windows(self, ctx);
        crate::content_ui::preview_window(self, ctx);
        if self.projection_window {
            let mut open = true;
            let i = self.active;
            egui::Window::new(format!("{} — N-D to 3D projection", self.panel_name(i)))
                .id(egui::Id::new("nd-workbench"))
                .open(&mut open)
                .default_width(560.)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(650.)
                        .show(ui, |ui| {
                            projection_ui::controls(
                                ui,
                                &mut self.experiment.views[i],
                                &self.panels[i].data,
                            )
                        });
                });
            self.projection_window = open;
        }
        if self.bookmark_ui.popup {
            let mut open = true;
            egui::Window::new("Bookmark this view")
                .id(egui::Id::new("bookmark-popup"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16., 44.))
                .show(ctx, |ui| {
                    if bookmarks::save_form(self, ui) {
                        self.bookmark_ui.popup = false;
                    }
                    if ui.small_button("Open bookmark library").clicked() {
                        self.prefs.sidebar_open = true;
                        self.prefs.sidebar_tab = prefs::SidebarTab::Bookmarks;
                        self.bookmark_ui.popup = false;
                    }
                });
            if !open {
                self.bookmark_ui.popup = false;
            }
        }
        if let Some(save) = self.file_dialog {
            let mut close = false;
            egui::Window::new(if save { "Save configuration as" } else { "Open configuration" })
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label("Configuration file (.json)");
                    let r = ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(520.).font(egui::TextStyle::Monospace));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let exists = std::path::Path::new(&self.path).exists();
                    if save && exists {
                        theme::warn(ui, "This file exists and will be replaced.");
                    } else if !save && !exists {
                        theme::warn(ui, "No file at this path.");
                    }
                    theme::note(ui, "Configurations hold both panels, the timeline and all settings. Older files load with defaults for newer options.");
                    ui.horizontal(|ui| {
                        if ui.button(if save { "Save" } else { "Open" }).clicked() || enter {
                            let result = if save { self.save() } else { self.load() };
                            match result {
                                Ok(()) => self.toast(if save { format!("Saved {}", self.path) } else { format!("Opened {}", self.path) }),
                                Err(e) => self.toast_error(e),
                            }
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.file_dialog = None;
            }
        }
        if let Some(panel) = self.color_picker {
            let mut open = true;
            egui::Window::new(format!("{} background", self.panel_name(panel)))
                .id(egui::Id::new("background-picker"))
                .open(&mut open)
                .resizable(false)
                .show(ctx, |ui| {
                    let rgb = &mut self.experiment.views[panel].visual.background;
                    ui.horizontal_wrapped(|ui| {
                        for c in [
                            [10, 16, 29],
                            [0, 0, 0],
                            [255, 255, 255],
                            [40, 40, 44],
                            [28, 38, 65],
                            [12, 55, 52],
                            [58, 24, 47],
                            [245, 239, 218],
                            [190, 55, 55],
                            [225, 155, 50],
                            [65, 145, 100],
                            [60, 110, 195],
                        ] {
                            if ui
                                .add(
                                    egui::Button::new("    ")
                                        .fill(Color32::from_rgb(c[0], c[1], c[2])),
                                )
                                .on_hover_text(format!("RGB {}, {}, {}", c[0], c[1], c[2]))
                                .clicked()
                            {
                                *rgb = c;
                            }
                        }
                    });
                    ui.separator();
                    let mut hsva: egui::ecolor::Hsva =
                        Color32::from_rgb(rgb[0], rgb[1], rgb[2]).into();
                    if egui::color_picker::color_picker_hsva_2d(
                        ui,
                        &mut hsva,
                        egui::color_picker::Alpha::Opaque,
                    ) {
                        let c: Color32 = hsva.into();
                        *rgb = [c.r(), c.g(), c.b()];
                    }
                    for (k, label) in ["Red", "Green", "Blue"].iter().enumerate() {
                        ui.add(egui::Slider::new(&mut rgb[k], 0..=255).text(*label));
                    }
                    theme::note(ui, "Applies immediately, to this panel only.");
                });
            if !open {
                self.color_picker = None;
            }
        }
        if self.help_open {
            let mut open = true;
            egui::Window::new("Shortcuts & navigation")
                .id(egui::Id::new("help"))
                .open(&mut open)
                .default_width(620.)
                .show(ctx, |ui| help(ui));
            self.help_open = open;
        }
    }
}

fn help(ui: &mut egui::Ui) {
    egui::ScrollArea::vertical().max_height(560.).show(ui, |ui| {
        theme::subheading(ui, "Concepts");
        for (a, b) in [
            ("Source", "What is computed: an equation sampled over a grid, volume or sequence. Changing source settings needs Generate."),
            ("Field mapping", "Each sample has named fields (input, output, magnitude, phase, iteration…). Choose which become X, Y, Z and colour."),
            ("Data embedding (1D–9D)", "How many mapped fields form a point. Above 3D, extra fields are projected back into XYZ. They are derived from the same samples — not new independent dimensions."),
            ("Camera", "How points are viewed: a flat 2D plane, a 3D orthographic orbit, or 3D perspective. A 3D camera is not a 3D source, and neither is a higher-dimensional projection."),
            ("Bookmarks vs keyframes", "Bookmarks are named return points kept in a library. Keyframes belong to the timeline of this configuration. Selected samples are neither."),
        ] {
            ui.label(egui::RichText::new(a).strong());
            theme::note(ui, b);
        }
        theme::subheading(ui, "Navigation");
        egui::Grid::new("help-nav").num_columns(2).striped(true).show(ui, |ui| {
            for (a, b) in [
                ("Orbit (O)", "Drag: rotate · Right/middle or Shift-drag: pan · Wheel: zoom at cursor"),
                ("Pan (P)", "Drag: pan · Wheel: zoom at cursor"),
                ("Free flight (F)", "Click to capture the mouse, or drag to look · WASD: move relative to view · Q/E or Space: down/up · Shift ×4 · Alt ×¼ · Wheel: speed · Arrows: turn"),
                ("Esc", "Release the mouse, then close a dialog, then leave focus mode"),
                ("Home", "Fit the view to the data"),
                ("Click / double-click", "Select a sample / open its orbit in the other panel (Mandelbrot, Mandelbulb)"),
                ("Dense image", "Drag pans · Wheel zooms at cursor · Ctrl+wheel zooms about the centre · Ctrl+click re-centres there · WASD pan · Q/E zoom · Double-click zooms in · Alt-click sets the autopilot target · F5 renders"),
            ] {
                ui.label(egui::RichText::new(a).monospace());
                ui.label(b);
                ui.end_row();
            }
        });
        theme::subheading(ui, "Workspace");
        egui::Grid::new("help-keys").num_columns(2).striped(true).show(ui, |ui| {
            for (a, b) in [
                ("Ctrl+K", "Command palette: search every action, setting, source and bookmark"),
                ("Ctrl+1 2 3 4 6 8", "Layout: 1 view, 2 or 3 side by side, 2×2, 3×2, 4×2 grids"),
                ("Alt+1…9", "Show and edit panel 1…9 (or click a viewport / strip chip)"),
                ("Ctrl+Shift+N", "Duplicate the active panel"),
                ("Ctrl+M", "Maximize / restore the active panel"),
                ("Drag a panel title or chip", "Move the panel to another cell"),
                ("Drag a gap between cells", "Resize; double-click to even out"),
                ("F11", "Focus mode (viewport only)"),
                ("Ctrl+B / Ctrl+T", "Show/hide inspector / timeline track"),
                ("Ctrl+D", "Bookmark the current view"),
                ("Ctrl+Z / Ctrl+Y", "Undo / redo (views, cameras, timeline keys)"),
                ("Ctrl+Enter", "Generate the active panel"),
                ("Ctrl+S / Ctrl+O", "Save / open configuration"),
                ("Ctrl+R", "Render dialog"),
                ("K / Shift+K", "Set / delete keyframe at the playhead"),
                (", .  [ ]", "Step frames / jump between keyframes"),
                ("Space", "Play / pause (not while flying)"),
            ] {
                ui.label(egui::RichText::new(a).monospace());
                ui.label(b);
                ui.end_row();
            }
        });
        theme::note(ui, "Single-key shortcuts never fire while you are typing in a field.");
    });
}
