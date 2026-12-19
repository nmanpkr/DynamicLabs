//! The workspace: a strip of panels (like tabs), a grid of cells that show them, and a heads-up
//! display on every visible panel. Panels can be dragged between cells, cells resized by dragging
//! the dividers, and the grid changed without losing any panel or its settings.
use super::*;
use crate::{layout, nav, theme};

/// Projected points cached per panel so selection rings and picking do not re-project every
/// frame. Keyed by everything that affects projection (not by camera).
#[derive(Default)]
pub struct ProjectionCache {
    key: String,
    points: Vec<[f64; 3]>,
}
fn projection_key(v: &View, cfg: &Settings, rows: usize) -> String {
    format!(
        "{rows}|{:?}|{:?}|{}|{:?}|{:?}|{}|{:?}|{:?}",
        cfg,
        v.transform,
        v.visual.dimensions,
        v.visual.extra_fields.map(|x| x as u8),
        v.visual.rotation_plane,
        v.visual.nd_angle,
        v.visual.projection,
        v.visual.spatial_morph
    )
}
/// Transient workspace interaction state.
#[derive(Default)]
pub struct WorkspaceUi {
    /// Panel being dragged (from a viewport title or a strip chip) and the pointer position.
    pub dragging: Option<usize>,
    pub renaming: Option<(usize, String)>,
}
impl App {
    fn projected(&mut self, i: usize) -> &[[f64; 3]] {
        let Some(cfg) = self.panels[i].computed.clone() else {
            return &[];
        };
        let v = &self.experiment.views[i];
        let mut key = projection_key(v, &cfg, self.panels[i].data.rows.len());
        if let Some(t) = self.panel_time(i) {
            crate::nodes::set_time(t);
            key += &format!("|t{t}");
        }
        let p = &mut self.panels[i];
        if p.projection.key != key {
            p.projection.points = v.visual.project(&p.data, &v.transform);
            p.projection.key = key;
        }
        &self.panels[i].projection.points
    }
    /// The time panel `i`'s Time nodes see (None when its pipeline has no Time node): the
    /// realtime clock, or the timeline's time (so scrubbing moves it).
    pub fn panel_time(&self, i: usize) -> Option<f64> {
        if !self.experiment.views[i].transform.graph.uses_time() {
            return None;
        }
        let tl = &self.experiment.timeline;
        Some(match self.panels[i].realtime {
            Some(t0) => self.now - t0,
            None => tl.frame as f64 / tl.fps.max(1) as f64,
        })
    }
    /// Show panel `i` in the active cell (tab behaviour) unless it is already visible.
    pub fn show_in_active_cell(&mut self, i: usize) {
        let g = &mut self.experiment.layout;
        if g.maximized.is_some() {
            g.maximized = Some(i);
        } else if !g.contains(i) {
            match g.cells.iter().position(|c| *c == Some(self.active)) {
                Some(cell) => g.cells[cell] = Some(i),
                None => {
                    let n = self.panel_count();
                    self.experiment.layout.reveal(i, n);
                }
            }
        }
        self.active = i;
    }
    /// Put a new panel somewhere visible: an empty cell if there is one, otherwise the active cell.
    pub fn place_new_panel(&mut self, i: usize) {
        let g = &mut self.experiment.layout;
        g.maximized = None;
        if let Some(cell) = g.cells.iter().position(|c| c.is_none()) {
            g.cells[cell] = Some(i);
            self.active = i;
        } else {
            self.show_in_active_cell(i);
        }
    }
    pub fn new_panel_from_template(&mut self, k: usize) {
        let (name, view) = presets::templates()[k].clone();
        match self.add_panel(view, String::new(), None) {
            Ok(i) => {
                self.place_new_panel(i);
                self.launch(i);
                self.toast(format!("Added {} — {name}", self.panel_name(i)));
            }
            Err(e) => self.toast_error(e),
        }
    }
    pub fn duplicate_active(&mut self) {
        match self.duplicate_panel(self.active) {
            Ok(i) => {
                self.place_new_panel(i);
                self.toast(format!("Duplicated into {}", self.panel_name(i)));
            }
            Err(e) => self.toast_error(e),
        }
    }
    pub fn close_panel(&mut self, i: usize) {
        let name = self.panel_name(i);
        match self.remove_panel(i) {
            Ok(()) => self.toast(format!("Closed {name} (Ctrl+Z restores it)")),
            Err(e) => self.toast_error(e),
        }
    }
    pub fn set_grid(&mut self, cols: usize, rows: usize) {
        let n = self.panel_count();
        self.experiment.layout.resize(cols, rows, n);
        if !self.experiment.layout.visible().contains(&self.active) {
            self.active = self
                .experiment
                .layout
                .visible()
                .first()
                .copied()
                .unwrap_or(0);
        }
    }
    pub fn toggle_maximize(&mut self, i: usize) {
        let g = &mut self.experiment.layout;
        g.maximized = if g.maximized == Some(i) {
            None
        } else {
            Some(i)
        };
        self.active = i;
    }
}

pub fn central(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let frame = egui::Frame::new()
        .fill(theme::BG)
        .inner_margin(if app.focus { 0 } else { 6 });
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        if !app.focus {
            strip(app, ui);
            ui.add_space(4.);
        }
        let full = ui.available_rect_before_wrap();
        app.viewport_rect = full;
        let gap = if app.focus { 2. } else { 6. };
        let arrangement = app.experiment.layout.arrange(full, gap);
        let visible: Vec<usize> = arrangement.iter().filter_map(|a| a.0).collect();
        if !visible.contains(&app.active) {
            if let Some(&first) = visible.first() {
                app.active = first;
            }
        }
        let mut drop_cell = None;
        for (cell, (panel_index, rect)) in arrangement.iter().enumerate() {
            match panel_index {
                Some(p) if app.panels[*p].popped => popped_cell(app, ui, *p, *rect),
                Some(p) => panel(app, ui, &ctx, *p, *rect, visible.len() > 1),
                None => empty_cell(app, ui, cell, *rect),
            }
            if app.workspace_ui.dragging.is_some()
                && ctx
                    .input(|i| i.pointer.hover_pos())
                    .is_some_and(|p| rect.contains(p))
            {
                drop_cell = Some((cell, *rect));
            }
        }
        for i in 0..app.panel_count() {
            if !visible.contains(&i) && app.panels[i].nav.captured {
                app.release_capture(&ctx, i);
            }
        }
        if app.experiment.layout.maximized.is_none() && !app.focus {
            dividers(app, ui, full, gap);
        }
        drag_and_drop(app, &ctx, drop_cell);
        toasts(app, ui, full);
        if app.focus {
            focus_exit_pill(app, &ctx, full);
        }
        // While the mouse is captured for free flight the cursor is hidden; a transparent shield
        // stops stray clicks from reaching buttons under the invisible cursor.
        if app.panels.iter().any(|p| p.nav.captured) {
            let screen = ctx.content_rect();
            egui::Area::new(egui::Id::new("capture-shield"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen.min)
                .show(&ctx, |ui| {
                    ui.allocate_rect(
                        egui::Rect::from_min_size(screen.min, screen.size()),
                        egui::Sense::click_and_drag(),
                    );
                });
        }
    });
}

/// Panel strip: one chip per panel (click to show, drag onto a cell, right-click for options),
/// an add button, and the layout presets.
fn strip(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        let visible = app.experiment.layout.visible();
        let mut action: Option<(usize, &str)> = None;
        // Tabs scroll when they do not fit beside the layout buttons.
        let room = (ui.available_width() - 315.).max(80.);
        egui::ScrollArea::horizontal().id_salt("panel-tabs").max_width(room).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
        for i in 0..app.panel_count() {
            if let Some((j, text)) = &mut app.workspace_ui.renaming {
                if *j == i {
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(110.).hint_text("Panel name"));
                    if r.lost_focus() {
                        action = Some((i, "rename-commit"));
                    } else {
                        r.request_focus();
                    }
                    continue;
                }
            }
            let shown = visible.contains(&i);
            let active = app.active == i;
            let name = app.panel_name(i);
            let source = presets::source_name(app.experiment.views[i].settings.source);
            let label = if app.experiment.names[i].trim().is_empty() {
                format!("{}  {}", i + 1, source)
            } else {
                format!("{}  {}", i + 1, short_name(&name, 26))
            };
            let text = egui::RichText::new(label).color(if shown { theme::TEXT } else { theme::MUTED });
            let button = egui::Button::selectable(active, text).min_size(egui::vec2(0., 24.));
            let r = ui.add(button).interact(egui::Sense::click_and_drag());
            // Panel colour marker under the chip.
            let bar = egui::Rect::from_min_max(r.rect.left_bottom() + egui::vec2(6., -3.), r.rect.right_bottom() + egui::vec2(-6., -1.));
            ui.painter().rect_filled(bar, 1., theme::tint(i).gamma_multiply(if shown { 1. } else { 0.4 }));
            let r = r.on_hover_text(format!(
                "{name} — {source}{}\nClick: show here · Drag: drop onto a cell · Double-click: rename · Right-click: more",
                if shown { "" } else { " (not in the layout)" }
            ));
            if r.drag_started() {
                app.workspace_ui.dragging = Some(i);
            }
            if r.double_clicked() {
                action = Some((i, "rename"));
            } else if r.clicked() {
                action = Some((i, "show"));
            }
            r.context_menu(|ui| {
                if ui.button("Show in active cell").clicked() {
                    action = Some((i, "show"));
                }
                if ui.button("Show in a new cell").clicked() {
                    action = Some((i, "reveal"));
                }
                if ui.button("Maximize").clicked() {
                    action = Some((i, "maximize"));
                }
                ui.separator();
                if ui.button("Rename…").clicked() {
                    action = Some((i, "rename"));
                }
                if ui.button("Duplicate").clicked() {
                    action = Some((i, "duplicate"));
                }
                ui.separator();
                if ui.button("⊞ Open its nodes in a new panel").on_hover_text("The mapping & colour node pipeline of this panel, in a panel of its own, so you can see the picture and the nodes side by side in the grid").clicked() {
                    action = Some((i, "nodes-panel"));
                }
                if ui.button("♫ Open audio nodes in a new panel").on_hover_text("Audio nodes in a panel of their own").clicked() {
                    action = Some((i, "audio-panel"));
                }
                ui.separator();
                if shown && visible.len() > 1 && ui.button("Remove from layout (keep panel)").clicked() {
                    action = Some((i, "hide"));
                }
                if ui.add_enabled(app.panel_count() > 1, egui::Button::new(egui::RichText::new("Close panel").color(theme::ERROR))).clicked() {
                    action = Some((i, "close"));
                }
                if ui.add_enabled(app.panel_count() > 1, egui::Button::new(egui::RichText::new("Close others").color(theme::ERROR))).on_hover_text("Close every other panel (Ctrl+Z restores them)").clicked() {
                    action = Some((i, "close-others"));
                }
            });
        }
        ui.menu_button("+", |ui| {
            ui.label(egui::RichText::new("New panel").strong());
            if ui.button("Duplicate active panel").on_hover_text("Ctrl+Shift+N — same view, data and timeline animation").clicked() {
                app.duplicate_active();
                ui.close();
            }
            if ui.button("🗺 Network map").on_hover_text("A panel showing computers on your network, render tasks and their workers").clicked() {
                app.open_network_panel();
                ui.close();
            }
            if ui.button("🖼 Content").on_hover_text("A panel browsing bookmarks and renders as thumbnails, with search and filters").clicked() {
                app.open_view_panel(crate::PanelView::Content, "Content");
                ui.close();
            }
            if ui.button("Performance").on_hover_text("A panel with CPU/GPU load and temperatures, memory and the app's calculation and render throughput").clicked() {
                app.open_view_panel(crate::PanelView::Perf, "Performance");
                ui.close();
            }
            if ui.button("🗁 Storage").on_hover_text("A panel showing what the app keeps on disk (caches, render scratch, exports, projects) with cleanup").clicked() {
                app.open_view_panel(crate::PanelView::Storage, "Storage");
                ui.close();
            }
            ui.separator();
            for (k, (name, _)) in presets::templates().iter().enumerate() {
                if ui.button(*name).clicked() {
                    app.new_panel_from_template(k);
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("Add a panel");
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            let g = app.experiment.layout.clone();
            ui.menu_button("⊞", |ui| {
                ui.label(egui::RichText::new("Custom grid").strong());
                let (mut c, mut r) = (g.cols, g.rows);
                ui.horizontal(|ui| {
                    ui.label("Columns");
                    ui.add(egui::DragValue::new(&mut c).range(1..=layout::MAX_COLS));
                    ui.label("Rows");
                    ui.add(egui::DragValue::new(&mut r).range(1..=layout::MAX_ROWS));
                });
                if (c, r) != (g.cols, g.rows) {
                    app.set_grid(c, r);
                }
                if ui.button("Equal cell sizes").clicked() {
                    app.experiment.layout.equalize();
                }
                theme::note(ui, "Drag the gaps between cells to resize; double-click a gap to even it out. Panels that do not fit stay in the strip.");
            })
            .response
            .on_hover_text("Custom grid size");
            for (label, cols, rows, hint) in layout::PRESETS.iter().rev() {
                let selected = g.cols == *cols && g.rows == *rows && g.maximized.is_none();
                let shortcut = match *label {
                    "1" | "2" | "3" | "4" | "6" | "8" => format!(" (Ctrl+{label})"),
                    _ => String::new(),
                };
                if layout::grid_icon(ui, *cols, *rows, selected, &format!("{hint}{shortcut}")).clicked() {
                    app.set_grid(*cols, *rows);
                }
            }
            ui.label(egui::RichText::new("Layout").small().color(theme::MUTED));
        });
        if let Some((i, what)) = action {
            match what {
                "show" => app.show_in_active_cell(i),
                "reveal" => app.show_panel(i),
                "maximize" => app.toggle_maximize(i),
                "rename" => app.workspace_ui.renaming = Some((i, app.experiment.names[i].clone())),
                "rename-commit" => {
                    if let Some((j, text)) = app.workspace_ui.renaming.take() {
                        app.experiment.names[j] = text.trim().to_string();
                    }
                }
                "nodes-panel" => {
                    if let Err(e) = app.open_nodes_panel_for(i) {
                        app.toast_error(e);
                    }
                }
                "audio-panel" => app.open_view_panel(crate::PanelView::Audio, "Audio"),
                "close-others" => {
                    // Highest index first, so the indices still to close stay valid.
                    for k in (0..app.panel_count()).rev() {
                        if k != i && app.panel_count() > 1 {
                            let _ = app.remove_panel(k);
                        }
                    }
                    app.active = 0;
                    app.toast("Closed the other panels (Ctrl+Z restores them)");
                }
                "duplicate" => {
                    app.active = i;
                    app.duplicate_active();
                }
                "hide" => {
                    let g = &mut app.experiment.layout;
                    if let Some(cell) = g.cells.iter().position(|c| *c == Some(i)) {
                        g.clear_cell(cell);
                    }
                }
                "close" => app.close_panel(i),
                _ => {}
            }
        }
    });
}

/// Draggable gaps between grid columns and rows.
fn dividers(app: &mut App, ui: &mut egui::Ui, full: egui::Rect, gap: f32) {
    let g = app.experiment.layout.clone();
    let rects = g.cell_rects(full, gap);
    for c in 0..g.cols.saturating_sub(1) {
        let x = (rects[c].right() + rects[c + 1].left()) / 2.;
        let r = egui::Rect::from_x_y_ranges(x - gap / 2. - 2.0..=x + gap / 2. + 2., full.y_range());
        let resp = ui.interact(
            r,
            egui::Id::new(("col-divider", c)),
            egui::Sense::click_and_drag(),
        );
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            ui.painter().line_segment(
                [egui::pos2(x, full.top()), egui::pos2(x, full.bottom())],
                egui::Stroke::new(2., theme::ACCENT),
            );
        }
        if resp.dragged() {
            app.experiment.layout.drag_divider(
                true,
                c,
                resp.drag_delta().x,
                full.width() - gap * (g.cols as f32 - 1.),
            );
        }
        if resp.double_clicked() {
            app.experiment.layout.col_weights = vec![1.; g.cols];
        }
    }
    for r_i in 0..g.rows.saturating_sub(1) {
        let y = (rects[r_i * g.cols].bottom() + rects[(r_i + 1) * g.cols].top()) / 2.;
        let r = egui::Rect::from_x_y_ranges(full.x_range(), y - gap / 2. - 2.0..=y + gap / 2. + 2.);
        let resp = ui.interact(
            r,
            egui::Id::new(("row-divider", r_i)),
            egui::Sense::click_and_drag(),
        );
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            ui.painter().line_segment(
                [egui::pos2(full.left(), y), egui::pos2(full.right(), y)],
                egui::Stroke::new(2., theme::ACCENT),
            );
        }
        if resp.dragged() {
            app.experiment.layout.drag_divider(
                false,
                r_i,
                resp.drag_delta().y,
                full.height() - gap * (g.rows as f32 - 1.),
            );
        }
        if resp.double_clicked() {
            app.experiment.layout.row_weights = vec![1.; g.rows];
        }
    }
}

fn drag_and_drop(app: &mut App, ctx: &egui::Context, drop_cell: Option<(usize, egui::Rect)>) {
    let Some(p) = app.workspace_ui.dragging else {
        return;
    };
    let down = ctx.input(|i| i.pointer.primary_down());
    let pos = ctx.input(|i| i.pointer.hover_pos());
    if down {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("panel-drag"));
        let painter = ctx.layer_painter(layer);
        if let Some((_, rect)) = drop_cell {
            painter.rect(
                rect.shrink(3.),
                6.,
                theme::ACCENT.gamma_multiply(0.18),
                egui::Stroke::new(2., theme::ACCENT),
                egui::StrokeKind::Inside,
            );
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("Show {} here", app.panel_name(p)),
                egui::FontId::proportional(16.),
                Color32::WHITE,
            );
        }
        if let Some(pos) = pos {
            let text = format!("⏺ {}", app.panel_name(p));
            let g = painter.layout_no_wrap(text, egui::FontId::proportional(13.), Color32::WHITE);
            let r = egui::Rect::from_min_size(
                pos + egui::vec2(12., 8.),
                g.size() + egui::vec2(16., 8.),
            );
            painter.rect_filled(r, 6., theme::RAISED);
            painter.galley(r.min + egui::vec2(8., 4.), g, Color32::WHITE);
        }
        ctx.request_repaint();
    } else {
        if let Some((cell, _)) = drop_cell {
            app.experiment.layout.maximized = None;
            app.experiment.layout.place(p, cell);
            app.active = p;
        }
        app.workspace_ui.dragging = None;
    }
}

fn empty_cell(app: &mut App, ui: &mut egui::Ui, cell: usize, rect: egui::Rect) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6., theme::PANEL);
    painter.rect_stroke(
        rect.shrink(1.),
        6.,
        egui::Stroke::new(1., theme::LINE),
        egui::StrokeKind::Inside,
    );
    if rect.width() < 140. || rect.height() < 90. {
        return;
    }
    let hidden: Vec<usize> = (0..app.panel_count())
        .filter(|p| !app.experiment.layout.contains(*p))
        .collect();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(16.))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    child.add_space((rect.height() / 2. - 70.).max(0.));
    child.label(egui::RichText::new("Empty cell").color(theme::MUTED));
    child.add_space(4.);
    if child.button("Duplicate active panel here").clicked() {
        match app.duplicate_panel(app.active) {
            Ok(i) => {
                app.experiment.layout.place(i, cell);
                app.active = i;
            }
            Err(e) => app.toast_error(e),
        }
    }
    child.menu_button("New panel ⏷", |ui| {
        for (k, (name, _)) in presets::templates().iter().enumerate() {
            if ui.button(*name).clicked() {
                let view = presets::templates()[k].1.clone();
                match app.add_panel(view, String::new(), None) {
                    Ok(i) => {
                        app.experiment.layout.place(i, cell);
                        app.active = i;
                        app.launch(i);
                    }
                    Err(e) => app.toast_error(e),
                }
                ui.close();
            }
        }
    });
    if !hidden.is_empty() {
        child.add_space(6.);
        child.label(
            egui::RichText::new("or show a panel that is not in the layout:")
                .small()
                .color(theme::MUTED),
        );
        child.horizontal_wrapped(|ui| {
            for p in hidden {
                if ui
                    .small_button(format!("{}  {}", p + 1, app.panel_name(p)))
                    .clicked()
                {
                    app.experiment.layout.place(p, cell);
                    app.active = p;
                }
            }
        });
    }
    child.add_space(6.);
    child.label(
        egui::RichText::new("Tip: drag a panel chip or a panel title here")
            .small()
            .color(theme::MUTED),
    );
}

fn focus_exit_pill(app: &mut App, ctx: &egui::Context, full: egui::Rect) {
    let near_top = ctx
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| p.y < full.top() + 60.);
    if app.panels.iter().any(|p| p.nav.captured) {
        return;
    }
    let alpha = if near_top { 1. } else { 0.35 };
    egui::Area::new(egui::Id::new("focus-exit"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(full.center_top() + egui::vec2(0., 8.))
        .show(ctx, |ui| {
            ui.set_opacity(alpha);
            egui::Frame::new()
                .fill(theme::PANEL.gamma_multiply(0.92))
                .corner_radius(14)
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Focus mode")
                                .small()
                                .color(theme::MUTED),
                        );
                        if ui.button("Show controls  (Esc)").clicked() {
                            app.set_focus(ctx, false);
                        }
                    });
                });
        });
}

fn toasts(app: &mut App, ui: &mut egui::Ui, full: egui::Rect) {
    let now = app.now;
    app.toasts.retain(|t| now - t.time < t.duration);
    if app.toasts.is_empty() {
        return;
    }
    let ctx = ui.ctx().clone();
    egui::Area::new(egui::Id::new("toasts"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(full.center_bottom() - egui::vec2(0., 14.))
        .interactable(false)
        .show(&ctx, |ui| {
            for t in app.toasts.iter().rev().take(3).rev() {
                egui::Frame::new()
                    .fill(theme::RAISED.gamma_multiply(0.97))
                    .stroke(egui::Stroke::new(
                        1.,
                        if t.error { theme::ERROR } else { theme::LINE },
                    ))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.set_max_width(520.);
                        ui.label(egui::RichText::new(&t.text).color(if t.error {
                            theme::ERROR
                        } else {
                            theme::TEXT
                        }));
                    });
                ui.add_space(4.);
            }
        });
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
}

fn hud_pill(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(16, 18, 23, 215))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(add);
        })
        .response
}

/// `s` cut to at most `max` characters with an ellipsis in the middle, so the start and the
/// distinguishing end both stay visible ("snowfall-lace…023059 · nodes").
pub fn short_name(s: &str, max: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= max {
        return s.to_string();
    }
    let head = (max - 1) / 2;
    let tail = max - 1 - head;
    format!("{}…{}", c[..head].iter().collect::<String>(), c[c.len() - tail..].iter().collect::<String>())
}
/// A grid cell whose panel is popped out into its own window.
fn popped_cell(app: &mut App, ui: &mut egui::Ui, i: usize, rect: egui::Rect) {
    ui.painter_at(rect).rect_filled(rect, 4., theme::PANEL);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)), |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(rect.height() * 0.4);
            ui.label(egui::RichText::new(format!("{} is in its own window", app.panel_name(i))).color(theme::MUTED));
            if ui.add(theme::action("⧉ Dock it back here")).clicked() {
                app.panels[i].popped = false;
            }
        });
    });
}
/// Popped-out panels: each in its own OS window with its own toolbars (the same panel UI).
pub fn popped_windows(app: &mut App, ctx: &egui::Context) {
    for i in 0..app.panel_count() {
        if !app.panels[i].popped {
            continue;
        }
        let title = format!("{} - Dynamics Laboratory", app.panel_name(i));
        let mut dock = false;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(("panel-window", i)),
            egui::ViewportBuilder::default().with_title(title).with_icon(theme::app_icon()).with_inner_size([960., 640.]).with_min_inner_size([360., 240.]),
            |ui, _| {
                let child = ui.ctx().clone();
                if child.input(|s| s.viewport().close_requested()) {
                    dock = true;
                }
                egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG)).show(ui, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    panel(app, ui, &child, i, rect, false);
                });
            },
        );
        if dock {
            app.panels[i].popped = false;
        }
    }
}
fn panel(
    app: &mut App,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    i: usize,
    rect: egui::Rect,
    several: bool,
) {
    app.panels[i].canvas = [
        rect.width().round().clamp(1., 4096.) as usize,
        rect.height().round().clamp(1., 4096.) as usize,
    ];
    if crate::render_follow::draw(app, &ui.painter_at(rect), rect, i) { return; }
    // Time nodes in this panel see its clock while it is drawn (and while the editor previews).
    if let Some(t) = app.panel_time(i) {
        crate::nodes::set_time(t);
    }
    if app.panels[i].perf_view {
        if ctx.input(|s| s.pointer.any_pressed() && s.pointer.interact_pos().is_some_and(|p| rect.contains(p))) {
            app.active = i;
        }
        crate::perf::perf_view(app, ui, ctx, i, rect);
        return;
    }
    if app.panels[i].content_view {
        if ctx.input(|s| s.pointer.any_pressed() && s.pointer.interact_pos().is_some_and(|p| rect.contains(p))) {
            app.active = i;
        }
        crate::content_ui::content_view(app, ui, ctx, i, rect);
        return;
    }
    if app.panels[i].storage_view {
        if ctx.input(|s| s.pointer.any_pressed() && s.pointer.interact_pos().is_some_and(|p| rect.contains(p))) {
            app.active = i;
        }
        crate::storage_ui::storage_view(app, ui, ctx, i, rect);
        return;
    }
    if app.panels[i].audio_view {
        if ctx.input(|s| s.pointer.any_pressed() && s.pointer.interact_pos().is_some_and(|p| rect.contains(p))) {
            app.active = i;
        }
        crate::timeline::audio_view(app, ui, ctx, i, rect);
        let stroke = if several && app.active == i { egui::Stroke::new(2., theme::ACCENT) } else { egui::Stroke::new(1., theme::LINE) };
        ui.painter_at(rect).rect_stroke(rect.shrink(1.), 4., stroke, egui::StrokeKind::Inside);
        return;
    }
    if app.panels[i].network_view {
        if ctx.input(|s| s.pointer.any_pressed() && s.pointer.interact_pos().is_some_and(|p| rect.contains(p))) {
            app.active = i;
        }
        crate::farm_ui::network_view(app, ui, ctx, i, rect);
        return;
    }
    if app.panels[i].editor.open {
        if ctx.input(|s| s.pointer.any_pressed() && s.pointer.interact_pos().is_some_and(|p| rect.contains(p))) {
            app.active = i;
        }
        node_editor::show(app, ui, ctx, i, rect);
        let stroke = if several && app.active == i { egui::Stroke::new(2., theme::ACCENT) } else { egui::Stroke::new(1., theme::LINE) };
        ui.painter_at(rect).rect_stroke(rect.shrink(1.), 4., stroke, egui::StrokeKind::Inside);
        return;
    }
    let response = ui.interact(
        rect,
        egui::Id::new(("viewport", i)),
        egui::Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);
    let dense = app.experiment.views[i].detail.enabled
        && inspector::dense_applies(&app.experiment.views[i]);
    let flying = nav::effective(app.panels[i].nav_mode, &app.experiment.views[i]) == nav::Mode::Fly
        && !dense;
    let window_focused = ctx.input(|s| s.viewport().focused != Some(false));
    if app.panels[i].nav.captured && (!flying || !window_focused || ctx.egui_wants_keyboard_input())
    {
        app.release_capture(ctx, i);
    }
    let pressed_here = ctx.input(|inp| {
        inp.events.iter().any(|e| matches!(e, egui::Event::PointerButton { pos, pressed: true, .. } if rect.contains(*pos)))
    });
    let over_layer = ctx
        .input(|s| s.pointer.interact_pos())
        .is_none_or(|p| ctx.layer_id_at(p) == Some(painter.layer_id()));
    if pressed_here && over_layer && app.active != i {
        app.active = i;
    }
    let cfg = if dense {
        Some(app.experiment.views[i].settings.clone())
    } else {
        app.panels[i].computed.clone()
    };
    let mut status_line = String::new();
    let mut cached = false;
    // A measuring tool takes the drag (no panning); the wheel still zooms.
    let tool_active = dense && app.panels[i].tools.tool != crate::tools::Tool::Navigate;
    app.panels[i].detail.tool_active = tool_active;
    if tool_active {
        app.panels[i].detail.drag = None;
    }
    let nav_response = if tool_active { ui.interact(rect, egui::Id::new(("viewport-hover", i)), egui::Sense::hover()) } else { response.clone() };
    if app.experiment.views[i].visual.sphere.enabled {
        let factor=crate::sphere::input(ctx,&response,&mut app.experiment.views[i].visual.sphere);
        if factor != 1. {
            if dense {
                if let Err(e)=crate::sphere::zoom_fractal(&mut app.experiment.views[i],factor) { app.panels[i].detail.status=e; }
                app.panels[i].detail.pilot_running=false;
                app.timeline_runtime.playing=false;
            } else { let c=&mut app.experiment.views[i].visual.sphere; c.fov=(c.fov*factor).clamp(15.,140.); }
        }
    }
    if app.experiment.views[i].visual.sphere.enabled && !dense {
        let mut flat = app.experiment.views[i].clone();
        flat.visual.sphere = Default::default();
        flat.three_d = false;
        flat.visual.dimensions = 2;
        let key = serde_json::to_string(&flat).unwrap();
        if app.panels[i].texture.is_none() || app.panels[i].render_key != key {
            let image = render3d::render_scene(&app.panels[i].data,&flat.settings,&flat,[1024,512],1);
            app.panels[i].texture = Some(ctx.load_texture("sphere-picture",image,crate::sphere::texture_options()));
            app.panels[i].render_key = key;
        }
        if let Some(texture) = &app.panels[i].texture { crate::sphere::paint(&painter,rect,texture.id(),&app.experiment.views[i].visual.sphere); }
        status_line = "Inside sphere · drag to look · WASD pan/zoom · Q/E vertical look".into();
    } else if timeline::draw_cached(app, i, ctx, &painter, rect, &nav_response) {
        cached = true;
        if dense && !app.experiment.views[i].visual.sphere.enabled {
            crate::tools::panel(app, ui, ctx, &response, rect, i);
        }
    } else if dense {
        detail_ui::draw(
            ctx,
            &painter,
            rect,
            &nav_response,
            &mut app.experiment.views[i],
            &mut app.panels[i].detail,
        );
        status_line = app.panels[i].detail.overlay.clone();
        if !app.experiment.views[i].visual.sphere.enabled {
            app.discovery_markers(i, &painter, rect);
            crate::tools::panel(app, ui, ctx, &response, rect, i);
        }
    } else {
        geometry(app, ctx, &painter, rect, &response, i, cfg.as_ref());
    }
    // Live audio preview drawn on this panel (colour effects in real time).
    if let Some((tex, size)) = app.audio_preview.as_ref().filter(|p| p.on_panel == Some(i)).and_then(|p| p.texture_id().zip(p.texture_size())) {
        painter.image(tex, crate::detail_ui::fit_width(rect, size), egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), Color32::WHITE);
    }
    // Active-panel indicator when several panels are visible.
    let stroke = if several && app.active == i {
        egui::Stroke::new(2., theme::ACCENT)
    } else {
        egui::Stroke::new(1., theme::LINE)
    };
    painter.rect_stroke(rect.shrink(1.), 4., stroke, egui::StrokeKind::Inside);
    if app.panels[i].nav.captured {
        let c = rect.center();
        for (a, b) in [
            (egui::vec2(-7., 0.), egui::vec2(7., 0.)),
            (egui::vec2(0., -7.), egui::vec2(0., 7.)),
        ] {
            painter.line_segment(
                [c + a, c + b],
                egui::Stroke::new(1.5, Color32::from_white_alpha(200)),
            );
        }
    }
    if app.panels[i].realtime.is_some() && app.experiment.views[i].transform.graph.uses_time() {
        ctx.request_repaint();
    }
    hud(app, ctx, &painter, rect, i, cached, dense, status_line);
    let mut open_editor = false;
    response.context_menu(|ui| {
        ui.checkbox(&mut app.experiment.views[i].visual.sphere.enabled,"Inside sphere (2D panorama)");
        if ui.button("⊞ Nodes (mapping & colour)").on_hover_text("Switch this panel to the colouring / mapping node editor; switch back any time").clicked() {
            open_editor = true;
            ui.close();
        }
        if ui.button("♫ Audio nodes").on_hover_text("Switch this panel to the audio controls (song, live input, modulator chains)").clicked() {
            app.show_panel_view(i, crate::PanelView::Audio);
            ui.close();
        }
        if ui.button("Fit view").clicked() {
            app.active = i;
            app.run(palette::Cmd::Fit, ui.ctx());
            ui.close();
        }
        if ui.button("Bookmark this view…").clicked() {
            app.active = i;
            app.bookmark_ui.popup = true;
            ui.close();
        }
        if ui.button("Duplicate panel").clicked() {
            app.active = i;
            app.duplicate_active();
            ui.close();
        }
    });
    if open_editor {
        app.open_node_editor(i);
    }
}

#[allow(clippy::too_many_arguments)]
fn hud(
    app: &mut App,
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: egui::Rect,
    i: usize,
    cached: bool,
    dense: bool,
    status_line: String,
) {
    if rect.width() < 160. || rect.height() < 110. {
        return;
    }
    let compact = rect.width() < 420.;
    let v = &app.experiment.views[i];
    let p = &app.panels[i];
    let busy = p.receiver.is_some();
    let stale = !dense && p.computed.as_ref() != Some(&v.settings);
    // Top-left: identity (drag handle) and state.
    let mut generate = false;
    let mut start_drag = false;
    let mut maximize = false;
    let name = app.panel_name(i);
    // In a small panel the buttons go on a second row instead of covering the title.
    let nav_top = if compact { 42. } else { 8. };
    egui::Area::new(egui::Id::new(("hud-title", i)))
        .order(egui::Order::Middle)
        .fixed_pos(rect.left_top() + egui::vec2(8., 8.))
        .constrain_to(rect)
        .show(ctx, |ui| {
            let r = hud_pill(ui, |ui| {
                // Grip dots signal that the title can be dragged.
                let (grip, _) = ui.allocate_exact_size(egui::vec2(8., 14.), egui::Sense::hover());
                for k in 0..3 {
                    for j in 0..2 {
                        ui.painter().circle_filled(grip.min + egui::vec2(2. + j as f32 * 4., 3. + k as f32 * 4.), 1.1, theme::MUTED);
                    }
                }
                ui.label(egui::RichText::new("⏺").color(theme::tint(i)));
                ui.label(egui::RichText::new(&name).strong().color(if app.active == i { theme::TEXT } else { theme::MUTED }));
                if !compact {
                    ui.label(egui::RichText::new(presets::source_name(v.settings.source)).color(theme::MUTED));
                }
                if dense {
                    theme::chip(ui, "pixel image", theme::MUTED);
                } else {
                    theme::chip(ui, &if v.visual.dimensions > 3 { format!("{}D in 3D", v.visual.dimensions) } else { format!("{}D", v.visual.dimensions) }, theme::MUTED)
                        .on_hover_text("Data embedding: number of mapped fields per point");
                }
                if busy {
                    ui.spinner();
                } else if stale
                    && theme::chip(ui, "changed · Generate", theme::WARN)
                        .interact(egui::Sense::click())
                        .on_hover_text("Source settings differ from the data shown. Click to generate.")
                        .clicked()
                {
                    generate = true;
                }
                if cached {
                    theme::chip(ui, "cached preview", theme::ACCENT).on_hover_text("Timeline frame from the low-resolution preview cache. Interact to see the live view.");
                }
            });
            let r = r.interact(egui::Sense::click_and_drag()).on_hover_text("Drag onto another cell to move this panel · double-click to maximize");
            if r.drag_started() {
                start_drag = true;
            }
            if r.double_clicked() {
                maximize = true;
            }
        });
    if generate {
        app.launch(i);
    }
    if start_drag {
        app.workspace_ui.dragging = Some(i);
        app.active = i;
    }
    if maximize {
        app.toggle_maximize(i);
    }
    // Top-right: navigation mode and panel actions.
    let mut set_mode = None;
    let mut action: Option<&str> = None;
    let effective = nav::effective(app.panels[i].nav_mode, &app.experiment.views[i]);
    let maximized = app.experiment.layout.maximized == Some(i);
    let several_panels = app.panel_count() > 1;
    egui::Area::new(egui::Id::new(("hud-nav", i)))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(rect.right_top() + egui::vec2(-8., nav_top))
        .constrain_to(rect)
        .show(ctx, |ui| {
            hud_pill(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                if compact {
                    ui.spacing_mut().button_padding.x = 4.;
                }
                if !dense {
                    let three = nav::camera_is_3d(&app.experiment.views[i]);
                    for (mode, label, short, hint) in [
                        (
                            nav::Mode::Orbit,
                            "⟲ Orbit",
                            "⟲",
                            "Orbit (O): drag rotates around the scene",
                        ),
                        (nav::Mode::Pan, "Pan", "P", "Pan (P): drag slides the view"),
                        (
                            nav::Mode::Fly,
                            "Fly",
                            "F",
                            "Free flight (F): WASD + mouse look",
                        ),
                    ] {
                        let enabled = three || mode == nav::Mode::Pan;
                        let r = ui
                            .add_enabled(
                                enabled,
                                egui::Button::selectable(
                                    effective == mode,
                                    egui::RichText::new(if compact { short } else { label })
                                        .small(),
                                ),
                            )
                            .on_hover_text(hint)
                            .on_disabled_hover_text("Needs a 3-D camera (Camera & navigation)");
                        if r.clicked() {
                            set_mode = Some(mode);
                        }
                    }
                    ui.separator();
                }
                ui.menu_button(egui::RichText::new("Quality ⏷").small(), |ui| {
                    ui.set_min_width(330.);
                    crate::inspector::quality(app, ui, i);
                })
                .response
                .on_hover_text("Samples, preview size and antialiasing for this panel");
                let rt = app.panels[i].realtime.is_some();
                if !compact && ui
                    .add(egui::Button::selectable(rt, egui::RichText::new("⏱").small()))
                    .on_hover_text(if rt { "Realtime on: Time nodes follow a running clock and the view updates every frame. Click to stop (back to timeline time)." } else { "Realtime: run a clock for Time nodes so the node pipeline animates live (spin, pulse, morph). Off = Time follows the timeline, as in renders." })
                    .clicked()
                {
                    action = Some("realtime");
                }
                // Also on the Home key, and a double-click on the title.
                let tiny = rect.width() < 230.;
                if !tiny && ui
                    .add(egui::Button::new(egui::RichText::new("⌖").small()))
                    .on_hover_text("Fit view to data (Home)")
                    .clicked()
                {
                    action = Some("fit");
                }
                if !compact && ui
                    .add(egui::Button::new(egui::RichText::new("★").small()))
                    .on_hover_text("Bookmark this view (Ctrl+D)")
                    .clicked()
                {
                    action = Some("bookmark");
                }
                let (icon, hint) = if maximized {
                    ("🗗", "Restore the grid (Ctrl+M)")
                } else {
                    ("🗖", "Maximize this panel (Ctrl+M)")
                };
                if !tiny && ui
                    .add(egui::Button::new(egui::RichText::new(icon).small()))
                    .on_hover_text(hint)
                    .clicked()
                {
                    action = Some("maximize");
                }
                ui.menu_button(egui::RichText::new("☰").small(), |ui| {
                    if compact {
                        if ui.button("★ Bookmark this view…").clicked() {
                            action = Some("bookmark");
                            ui.close();
                        }
                        if ui.selectable_label(rt, "⏱ Realtime clock").clicked() {
                            action = Some("realtime");
                            ui.close();
                        }
                        ui.separator();
                    }
                    if ui.button("⊞ Nodes (mapping & colour)").on_hover_text("Switch this panel to the colouring / mapping node editor").clicked() {
                        action = Some("nodes");
                        ui.close();
                    }
                    if ui.button("♫ Audio nodes").on_hover_text("Switch this panel to the audio controls").clicked() {
                        action = Some("audio");
                        ui.close();
                    }
                    let popped = app.panels[i].popped;
                    if ui.button(if popped { "⧉ Dock back into the editor" } else { "⧉ Pop out into its own window" }).on_hover_text(if popped { "Return this panel to its place in the grid" } else { "Open this panel in a separate window (another monitor), with its own toolbars" }).clicked() {
                        action = Some("popout");
                        ui.close();
                    }
                    if ui.button("⊞ Nodes in a new panel").on_hover_text("Break this panel's node pipeline out into its own panel, beside the picture").clicked() {
                        action = Some("nodes-new");
                        ui.close();
                    }
                    if ui.button("♫ Audio nodes in a new panel").clicked() {
                        action = Some("audio-new");
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Duplicate panel").clicked() {
                        action = Some("duplicate");
                        ui.close();
                    }
                    if ui.button("Rename…").clicked() {
                        action = Some("rename");
                        ui.close();
                    }
                    if ui.button("Render this panel…").clicked() {
                        action = Some("render");
                        ui.close();
                    }
                    if ui.button("Reset camera").clicked() {
                        action = Some("reset");
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            several_panels,
                            egui::Button::new(
                                egui::RichText::new("Close panel").color(theme::ERROR),
                            ),
                        )
                        .clicked()
                    {
                        action = Some("close");
                        ui.close();
                    }
                });
            });
        });
    if let Some(m) = set_mode {
        app.active = i;
        app.set_nav_mode(i, m);
    }
    if let Some(a) = action {
        app.active = i;
        match a {
            "fit" => app.run(palette::Cmd::Fit, ctx),
            "bookmark" => app.bookmark_ui.popup = true,
            "maximize" => app.toggle_maximize(i),
            "duplicate" => app.duplicate_active(),
            "rename" => app.workspace_ui.renaming = Some((i, app.experiment.names[i].clone())),
            "nodes" => app.show_panel_view(i, crate::PanelView::Nodes),
            "popout" => {
                let p = &mut app.panels[i];
                p.popped = !p.popped;
            }
            "realtime" => {
                let now = app.now;
                let p = &mut app.panels[i];
                p.realtime = if p.realtime.is_some() { None } else { Some(now) };
            }
            "nodes-new" => {
                if let Err(e) = app.open_nodes_panel_for(i) {
                    app.toast_error(e);
                }
            }
            "audio-new" => app.open_view_panel(crate::PanelView::Audio, "Audio"),
            "audio" => app.show_panel_view(i, crate::PanelView::Audio),
            "render" => app
                .render_ui
                .open(render_ui::Tab::Image, render_png::Target::Panels(vec![i])),
            "reset" => app.run(palette::Cmd::ResetCamera, ctx),
            "close" => app.close_panel(i),
            _ => {}
        }
        if a == "close" {
            return;
        }
    }
    // Bottom: status line and contextual navigation help.
    let v = &app.experiment.views[i];
    let p = &app.panels[i];
    let mut line = if dense {
        status_line
    } else if p.data.rows.is_empty() {
        if busy {
            "Computing…".to_string()
        } else {
            "No data yet".to_string()
        }
    } else {
        let mut s = format!(
            "{} samples · {} · zoom {:.3}",
            p.data.rows.len(),
            inspector::camera_label(v),
            v.zoom
        );
        if nav::camera_is_3d(v) && app.prefs.adaptive_preview && p.nav.moving {
            s += " · preview (moving)";
        }
        s
    };
    if let Some(j) = p.selected {
        if let Some(row) = p.data.rows.get(j) {
            line += &format!(
                "\nSample {j} ({}): input ({:.8}, {:.8}) · output ({:.6}, {:.6}) · n = {}",
                row.status,
                row.fields[0],
                row.fields[1],
                row.fields[2],
                row.fields[3],
                row.fields[6]
            );
        }
    }
    if !p.data.warning.is_empty() && !dense && !compact {
        line += &format!("\n{}", p.data.warning);
    }
    let galley = painter.layout(
        line,
        egui::FontId::proportional(11.5),
        theme::TEXT,
        rect.width() - 24.,
    );
    let pos = rect.left_bottom() + egui::vec2(10., -10. - galley.size().y);
    painter.rect_filled(
        egui::Rect::from_min_size(
            pos - egui::vec2(6., 4.),
            galley.size() + egui::vec2(12., 8.),
        ),
        6.,
        Color32::from_rgba_unmultiplied(16, 18, 23, 190),
    );
    painter.galley(pos, galley, theme::TEXT);
    if app.prefs.show_help_overlay && !dense && effective == nav::Mode::Fly && app.active == i {
        let speed = app.prefs.nav.speed;
        let text = if p.nav.captured {
            format!(
                "Flying — WASD move · Q/E or Space down/up · Shift ×4 · Alt ×¼ · wheel: speed {speed:.2} · Esc releases the mouse"
            )
        } else {
            "Free flight — click the view to capture the mouse (or drag to look) · WASD move · Esc releases".to_string()
        };
        let g = painter.layout(
            text,
            egui::FontId::proportional(12.),
            Color32::WHITE,
            rect.width() - 40.,
        );
        let pos = rect.center_top() + egui::vec2(-g.size().x / 2., 44.);
        painter.rect_filled(
            egui::Rect::from_min_size(pos - egui::vec2(10., 5.), g.size() + egui::vec2(20., 10.)),
            12.,
            Color32::from_rgba_unmultiplied(40, 70, 115, 210),
        );
        painter.galley(pos, g, Color32::WHITE);
    }
}

fn geometry(
    app: &mut App,
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: egui::Rect,
    response: &egui::Response,
    i: usize,
    cfg: Option<&Settings>,
) {
    let now = app.now;
    // --- navigation input ---
    let can_start = ctx
        .input(|s| s.pointer.interact_pos())
        .is_none_or(|p| ctx.layer_id_at(p) == Some(painter.layer_id()));
    let dragging_panel = app.workspace_ui.dragging.is_some();
    let hovered = (response.hovered() || response.contains_pointer()) && !dragging_panel;
    let wants_keyboard = ctx.egui_wants_keyboard_input() || app.palette.open;
    let captured = app.panels[i].nav.captured;
    let keyboard = !wants_keyboard && (captured || (hovered && app.active == i));
    let (events, dt, keys, modifiers, scroll, pointer, raw) = ctx.input(|s| {
        let raw = s.events.iter().fold(None, |acc: Option<Vec2>, e| match e {
            egui::Event::MouseMoved(d) => Some(acc.unwrap_or(Vec2::ZERO) + *d),
            _ => acc,
        });
        (
            s.events.clone(),
            s.stable_dt.clamp(0.005, 0.05) as f64,
            nav::KeysDown::read(s),
            s.modifiers,
            s.smooth_scroll_delta.y,
            s.pointer.hover_pos(),
            raw,
        )
    });
    let mode = app.panels[i].nav_mode;
    let effective = nav::effective(mode, &app.experiment.views[i]);
    if effective == nav::Mode::Fly && (hovered || captured) && scroll != 0. {
        app.prefs.nav.speed =
            (app.prefs.nav.speed * (scroll as f64 * 0.002).exp()).clamp(0.005, 50.);
    }
    let input = nav::Input {
        events: &events,
        rect,
        can_start: can_start && !dragging_panel,
        hovered,
        keyboard,
        dt,
        raw_motion: raw,
        scroll: if hovered { scroll } else { 0. },
        pointer,
        modifiers,
        keys_down: keys,
    };
    let settings = app.prefs.nav.clone();
    let mut outcome = nav::handle(
        mode,
        &settings,
        &mut app.experiment.views[i],
        &mut app.panels[i].nav,
        &input,
    );
    if app.panels[i].detail.orbit_running {
        app.experiment.views[i].yaw += dt * 0.25;
        outcome.changed = true;
    }
    if outcome.changed {
        app.panels[i].nav.last_interaction = Some(now);
        ctx.request_repaint();
        if app.experiment.linked {
            let a = app.experiment.views[i].clone();
            for (k, b) in app.experiment.views.iter_mut().enumerate() {
                if k == i {
                    continue;
                }
                b.zoom = a.zoom;
                b.pan = a.pan;
                b.yaw = a.yaw;
                b.pitch = a.pitch;
                if a.visual.perspective && b.visual.perspective {
                    b.visual.fly_target = a.visual.fly_target;
                    b.visual.eye_distance = a.visual.eye_distance;
                }
            }
        }
    }
    let moving = app.panels[i]
        .nav
        .last_interaction
        .is_some_and(|t| now - t < 0.18)
        || app.panels[i].nav.drag.is_some()
        || app.transition.is_some();
    app.panels[i].nav.moving = moving;
    if moving {
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
    }
    // Free-flight mouse capture on a plain click.
    if effective == nav::Mode::Fly && response.clicked() && !captured {
        app.capture(ctx, i);
    }
    if keyboard
        && effective == nav::Mode::Fly
        && (keys.w || keys.a || keys.s || keys.d || keys.q || keys.e || keys.space)
    {
        ctx.request_repaint();
    }
    // --- drawing ---
    let view = &app.experiment.views[i];
    let bg = view.visual.background;
    painter.rect_filled(rect, 4., Color32::from_rgb(bg[0], bg[1], bg[2]));
    if view.visual.pixel_dense {
        let ppp = ctx.pixels_per_point();
        let mut factor = if app.prefs.preview_limit == 0 { ppp } else {
            let limit = app.prefs.preview_limit as f32;
            (limit / rect.width()).min(limit / rect.height()).min(ppp)
        };
        if app.prefs.adaptive_preview && moving { factor *= 0.5; }
        let size = [(rect.width() * factor).max(1.) as usize, (rect.height() * factor).max(1.) as usize];
        let panel = &mut app.panels[i];
        panel.pixel_dense.draw(ctx, painter, rect, view, &panel.data, size);
        return;
    }
    let Some(cfg) = cfg else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if app.panels[i].receiver.is_some() {
                "Computing…"
            } else {
                "Waiting for data"
            },
            egui::FontId::proportional(15.),
            theme::MUTED,
        );
        return;
    };
    let mut rendered = view.clone();
    rendered.settings = cfg.clone();
    if view.three_d && view.visual.dimensions >= 3 {
        // Native (0): the panel's physical pixels; otherwise capped at the limit.
        let ppp = ctx.pixels_per_point();
        let mut factor = if app.prefs.preview_limit == 0 { ppp } else { let l = app.prefs.preview_limit as f32; (l / rect.width()).min(l / rect.height()).min(1.) };
        if app.prefs.adaptive_preview && moving {
            factor *= 0.5;
        }
        let size = [
            (rect.width() * factor).max(1.) as usize,
            (rect.height() * factor).max(1.) as usize,
        ];
        let local =
            egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(size[0] as f32, size[1] as f32));
        let render_key = format!(
            "{}|{:?}|{:?}|{:?}",
            serde_json::to_string(&rendered).unwrap(),
            rendered.visual.spatial_morph,
            size,
            app.panel_time(i)
        );
        if app.panels[i].render_key != render_key {
            let (_, items) = visual::scene(&app.panels[i].data, cfg, &rendered, local);
            let mut buffer = render3d::Buffer::new(size[0], size[1], view.visual.background);
            buffer.draw(&items);
            buffer.apply_fog(view.visual.fog, view.visual.background);
            let p = &mut app.panels[i];
            if let Some(texture) = &mut p.texture {
                texture.set(buffer.image, egui::TextureOptions::LINEAR);
            } else {
                p.texture = Some(ctx.load_texture(
                    format!("depth-view-{i}"),
                    buffer.image,
                    egui::TextureOptions::LINEAR,
                ));
            }
            p.render_key = render_key;
        }
        painter.image(
            app.panels[i].texture.as_ref().unwrap().id(),
            rect,
            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
            Color32::WHITE,
        );
    } else {
        let (_, items) = visual::scene(&app.panels[i].data, cfg, &rendered, rect);
        visual::paint(painter, &items);
    }
    // --- axes ---
    let view = &app.experiment.views[i];
    if view.visual.axes {
        for (axis, col) in [
            (0, Color32::from_rgb(200, 80, 80)),
            (1, Color32::from_rgb(80, 200, 110)),
            (2, Color32::from_rgb(90, 130, 240)),
        ] {
            if axis < view.visual.dimensions.min(3) && (axis < 2 || view.three_d) {
                let mut end = [0.; 3];
                end[axis] = 1.;
                if let (Some(a), Some(b)) = (screen([0.; 3], view, rect), screen(end, view, rect)) {
                    painter.line_segment([a, b], egui::Stroke::new(1., col));
                    painter.text(
                        b,
                        egui::Align2::LEFT_TOP,
                        ["X", "Y", "Z"][axis],
                        egui::FontId::monospace(11.),
                        col,
                    );
                }
            }
        }
    }
    // --- selection ring and picking ---
    let picking = (response.clicked() || response.double_clicked())
        && !captured
        && effective != nav::Mode::Fly;
    let selected = app.panels[i].selected;
    if picking || selected.is_some() {
        let view = app.experiment.views[i].clone();
        let points = app.projected(i).to_vec();
        if let Some(j) = selected {
            if let Some(pos) = points.get(j).and_then(|q| screen(*q, &view, rect)) {
                if rect.contains(pos) {
                    painter.circle_stroke(pos, 5., egui::Stroke::new(2., Color32::WHITE));
                }
            }
        }
        if picking {
            if let Some(mouse) = response.interact_pointer_pos() {
                let mut best = None;
                let mut distance = 144.;
                for (j, q) in points.iter().enumerate() {
                    if let Some(pos) = screen(*q, &view, rect) {
                        let d = mouse.distance_sq(pos);
                        if d < distance {
                            distance = d;
                            best = Some(j);
                        }
                    }
                }
                if response.clicked() {
                    app.panels[i].selected = best;
                    if let (Some(j), true) = (best, app.experiment.linked) {
                        for (k, other) in app.panels.iter_mut().enumerate() {
                            if k != i && !other.data.rows.is_empty() {
                                other.selected = Some(j.min(other.data.rows.len() - 1));
                            }
                        }
                    }
                }
                if response.double_clicked() {
                    if let Some(j) = best {
                        app.open_orbit_from_sample(i, j, cfg);
                    }
                }
            }
        }
    }
    // --- overlay of the second panel onto the first ---
    if app.experiment.overlay && i == 0 && app.panels.len() > 1 && app.panels[1].computed.is_some()
    {
        let view = app.experiment.views[0].clone();
        for q in app.projected(1).to_vec() {
            if let Some(pos) = screen(q, &view, rect) {
                if rect.contains(pos) {
                    painter.circle_filled(pos, 1.3, Color32::from_rgb(255, 160, 75));
                }
            }
        }
    }
}

impl App {
    /// Double-clicking a Mandelbrot or Mandelbulb sample opens its orbit in a companion panel:
    /// an existing orbit panel is reused, otherwise a new one is added and shown.
    pub fn open_orbit_from_sample(&mut self, i: usize, j: usize, source: &Settings) {
        if !matches!(source.source, Source::Mandelbrot | Source::Mandelbulb) {
            return;
        }
        let Some(row) = self.panels[i].data.rows.get(j) else {
            return;
        };
        let s = row.fields;
        let wanted = if source.source == Source::Mandelbulb {
            Source::MandelbulbOrbit
        } else {
            Source::QuadraticOrbit
        };
        let target_index = match (0..self.panel_count())
            .find(|k| *k != i && self.experiment.views[*k].settings.source == wanted)
        {
            Some(k) => k,
            None => match self.add_panel(View::default(), String::new(), None) {
                Ok(k) => k,
                Err(e) => return self.toast_error(e),
            },
        };
        let target = &mut self.experiment.views[target_index];
        target.detail.enabled = false;
        target.transform = Transform::default();
        target.transform.color = 6;
        target.visual.dimensions = 3;
        target.visual.points = true;
        target.visual.lines = true;
        target.visual.fill = false;
        target.visual.perspective = false;
        target.three_d = true;
        target.settings.steps = source.steps;
        target.settings.source = wanted;
        if wanted == Source::MandelbulbOrbit {
            target.settings.bulb_center = [s[0], s[1], s[9]];
            target.settings.bulb_power = source.bulb_power;
            target.transform.axes = [2, 3, 9];
        } else {
            target.settings.c = [s[0], s[1]];
            target.transform.axes = [2, 3, 6];
        }
        self.panels[target_index].fit_pending = true;
        self.launch(target_index);
        let n = self.panel_count();
        self.experiment.layout.reveal(target_index, n);
        self.active = i;
        self.toast(format!(
            "Opened the orbit of sample {j} in {}",
            self.panel_name(target_index)
        ));
    }
    pub fn capture(&mut self, ctx: &egui::Context, i: usize) {
        for k in 0..self.panel_count() {
            if k != i && self.panels[k].nav.captured {
                self.release_capture(ctx, k);
            }
        }
        let n = &mut self.panels[i].nav;
        n.captured = true;
        n.settle = 2;
        n.drag = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(
            egui::CursorGrab::Confined,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(false));
    }
    pub fn release_capture(&mut self, ctx: &egui::Context, i: usize) {
        if let Some(p) = self.panels.get_mut(i) {
            if p.nav.captured {
                p.nav.captured = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::CursorGrab::None));
                ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(true));
            }
        }
    }
    pub fn release_all_captures(&mut self, ctx: &egui::Context) {
        for k in 0..self.panels.len() {
            self.release_capture(ctx, k);
        }
    }
    pub fn set_nav_mode(&mut self, i: usize, mode: nav::Mode) {
        // Leaving free flight releases a captured mouse on the next frame (see `panel`).
        let (views, panels) = (&mut self.experiment.views, &mut self.panels);
        let v = &mut views[i];
        if mode == nav::Mode::Fly {
            if v.visual.dimensions < 3 {
                self.toasts.push(Toast::error(
                    "Free flight needs a 3-D embedding (3D or more under Dimensions).",
                    self.now,
                ));
                return;
            }
            v.three_d = true;
            if !v.visual.perspective {
                nav::enable_perspective(v, &panels[i].data);
                self.toasts.push(Toast::info("Switched to a perspective camera for free flight. Click the view to capture the mouse; Esc releases it.", self.now));
            }
        }
        panels[i].nav_mode = mode;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panels_can_be_added_duplicated_shown_and_closed_without_losing_settings() {
        let mut app = App::default();
        assert_eq!(app.panel_count(), 1, "new workspaces start with one view");
        app.experiment.views[0].yaw = 1.25;
        app.duplicate_active();
        assert_eq!(app.panel_count(), 2);
        assert_eq!(app.experiment.views[1].yaw, 1.25);
        // In a single-cell layout a new panel replaces the view like a tab; the first is kept.
        assert_eq!(app.experiment.layout.visible(), vec![1]);
        app.set_grid(2, 2);
        assert_eq!(
            app.experiment.layout.cells,
            vec![Some(1), Some(0), None, None]
        );
        app.new_panel_from_template(0);
        assert_eq!(app.panel_count(), 3);
        assert_eq!(
            app.experiment.layout.cells[2],
            Some(2),
            "new panel fills the empty cell"
        );
        app.set_grid(1, 1);
        app.show_in_active_cell(0);
        assert_eq!(app.experiment.layout.visible(), vec![0]);
        assert_eq!(
            app.experiment.views[0].yaw, 1.25,
            "switching layouts never changes views"
        );
        app.close_panel(0);
        assert_eq!(app.panel_count(), 2);
        assert!(app.experiment.layout.visible().iter().all(|p| *p < 2));
        app.close_panel(0);
        app.close_panel(0);
        assert_eq!(app.panel_count(), 1, "the last panel cannot be closed");
    }
    #[test]
    fn selecting_free_flight_switches_to_perspective_without_changing_data() {
        let mut app = App::default();
        app.duplicate_panel(0).unwrap();
        let c = app.experiment.views[0].settings.clone();
        app.panels[0].data = generate(&c).unwrap();
        app.panels[0].computed = Some(c.clone());
        let before = app.experiment.views[0].settings.clone();
        app.set_nav_mode(0, nav::Mode::Fly);
        assert!(app.experiment.views[0].visual.perspective);
        assert_eq!(app.experiment.views[0].settings, before);
        assert_eq!(
            nav::effective(app.panels[0].nav_mode, &app.experiment.views[0]),
            nav::Mode::Fly
        );
        // A 2-D embedding refuses flight but keeps the request harmless.
        app.experiment.views[1].visual.dimensions = 2;
        app.set_nav_mode(1, nav::Mode::Fly);
        assert!(!app.experiment.views[1].visual.perspective);
        assert_eq!(
            nav::effective(app.panels[1].nav_mode, &app.experiment.views[1]),
            nav::Mode::Pan
        );
    }
}
