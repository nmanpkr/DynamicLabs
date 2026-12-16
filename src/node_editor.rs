//! Node editor: shown in place of a panel's viewport. Build the panel's display pipeline by
//! connecting nodes; changes apply live to the view when you switch back.
use super::*;
use crate::nodes::{Graph, Op};
use crate::theme;

thread_local! {
    /// Canvas zoom of the editor being drawn (set at the start of `show`).
    static ZOOM: std::cell::Cell<f32> = const { std::cell::Cell::new(1.) };
}
fn zoom() -> f32 {
    ZOOM.with(|z| z.get())
}
#[allow(non_snake_case)]
fn W() -> f32 {
    178. * zoom()
}
#[allow(non_snake_case)]
fn ROW() -> f32 {
    21. * zoom()
}
#[allow(non_snake_case)]
fn HEAD() -> f32 {
    24. * zoom()
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    /// Renaming a Variable / choosing a Get's variable: (node, name being typed).
    renaming: Option<(u32, String)>,
    /// Comment box whose editor is open, and the nodes a dragged comment carries.
    comment_edit: Option<u32>,
    comment_drag: Option<Vec<u32>>,
    /// Edit this panel's pipeline instead of our own (a nodes panel broken out of panel N).
    pub target: Option<usize>,
    pub pan: Vec2,
    pub selected: Option<u32>,
    /// Canvas zoom (mouse wheel), 1 = 100%.
    pub zoom: f32,
    /// Dragging a new link from (node, output).
    pending: Option<(u32, usize)>,
    dragging_node: Option<u32>,
    cache_key: String,
    ranges: std::collections::HashMap<(u32, usize), (f64, f64, usize)>,
    pub error: Option<String>,
    add_at: Option<[f32; 2]>,
    /// A link dropped on empty canvas: offer to add a node there, connected to this output.
    link_drop: Option<((u32, usize), [f32; 2], Pos2)>,
    search: String,
}

fn rows(n: &nodes::Node) -> usize {
    let s = n.op.spec();
    n.input_count() + s.params.len() + n.output_count() + usize::from(matches!(n.op, Op::Expression | Op::Iterate | Op::LoopStart | Op::LoopEnd | Op::IfStart | Op::IfEnd | Op::IntConst | Op::ArrayNew | Op::ArrayGet | Op::ArraySet | Op::ArrayLen)) * 2
}
/// Node width and extra height, including what the user dragged it out to.
fn nw(n: &nodes::Node) -> f32 {
    W() + (auto_w(n) + n.size[0].max(0.)) * zoom()
}
/// Expression nodes widen to fit their longest formula line (about 7 canvas units per
/// monospace character), up to a sensible limit; longer lines scroll inside the box.
fn auto_w(n: &nodes::Node) -> f32 {
    // A node the user has resized keeps exactly their size.
    if n.op != Op::Expression || n.size != [0.; 2] {
        return 0.;
    }
    let longest = n.text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
    (longest * 7.2 + 34. - 178.).clamp(0., 420.)
}
fn extra_h(n: &nodes::Node) -> f32 {
    n.size[1].max(0.) * zoom()
}
/// Reroute knots are a small dot (wires meet at its centre line).
fn knot_r() -> f32 {
    7. * zoom().max(0.6)
}
fn node_rect(n: &nodes::Node, origin: Pos2) -> egui::Rect {
    if n.op == Op::Reroute {
        return egui::Rect::from_center_size(origin + Vec2::new(n.pos[0], n.pos[1]) * zoom(), Vec2::splat(2. * knot_r()));
    }
    egui::Rect::from_min_size(origin + Vec2::new(n.pos[0], n.pos[1]) * zoom(), Vec2::new(nw(n), HEAD() + ROW() * rows(n) as f32 + 6. * zoom() + extra_h(n)))
}
fn input_pos(n: &nodes::Node, origin: Pos2, port: usize) -> Pos2 {
    let r = node_rect(n, origin);
    if n.op == Op::Reroute {
        return r.left_center();
    }
    Pos2::new(r.left(), r.top() + HEAD() + ROW() * (port as f32 + 0.5))
}
fn output_pos(n: &nodes::Node, origin: Pos2, port: usize) -> Pos2 {
    let r = node_rect(n, origin);
    if n.op == Op::Reroute {
        return r.right_center();
    }
    let s = n.op.spec();
    let before = n.input_count() + s.params.len() + usize::from(matches!(n.op, Op::Expression | Op::Iterate | Op::LoopStart | Op::LoopEnd | Op::IfStart | Op::IfEnd | Op::IntConst | Op::ArrayNew | Op::ArrayGet | Op::ArraySet | Op::ArrayLen)) * 2;
    let grow = if n.op == Op::Expression { extra_h(n) } else { 0. };
    Pos2::new(r.right(), r.top() + HEAD() + grow + ROW() * ((before + port) as f32 + 0.5))
}
fn category_color(c: &str) -> Color32 {
    match c {
        "Input" => Color32::from_rgb(70, 130, 110),
        "Math" => Color32::from_rgb(70, 95, 150),
        "Shape" => Color32::from_rgb(110, 90, 150),
        "Statistics" => Color32::from_rgb(140, 110, 60),
        "Complex" => Color32::from_rgb(150, 75, 110),
        "Transform" => Color32::from_rgb(60, 120, 150),
        "Dimension" => Color32::from_rgb(150, 100, 60),
        "Custom" => Color32::from_rgb(120, 120, 60),
        "Variables" => Color32::from_rgb(150, 80, 160),
        "Generator" => Color32::from_rgb(170, 90, 50),
        "Domain" => Color32::from_rgb(60, 130, 90),
        "Loop" => Color32::from_rgb(190, 120, 40),
        "Logic" => Color32::from_rgb(120, 100, 170),
        "Integer" => Color32::from_rgb(90, 120, 130),
        "Memory" => Color32::from_rgb(130, 110, 80),
        "Program" => Color32::from_rgb(180, 70, 70),
        "Utility" => Color32::from_rgb(90, 90, 100),
        _ => Color32::from_rgb(170, 70, 70),
    }
}
/// Distance from `p` to the wire drawn between `a` and `b` (sampled Bézier).
fn link_distance(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    let dx = ((b.x - a.x).abs() * 0.5).max(40.);
    let (c1, c2) = (a + Vec2::new(dx, 0.), b - Vec2::new(dx, 0.));
    let at = |t: f32| {
        let u = 1. - t;
        (a.to_vec2() * u * u * u + c1.to_vec2() * 3. * u * u * t + c2.to_vec2() * 3. * u * t * t + b.to_vec2() * t * t * t).to_pos2()
    };
    let mut best = f32::INFINITY;
    let mut prev = a;
    for k in 1..=24 {
        let q = at(k as f32 / 24.);
        let seg = q - prev;
        let t = ((p - prev).dot(seg) / seg.length_sq().max(1e-6)).clamp(0., 1.);
        best = best.min((prev + seg * t).distance(p));
        prev = q;
    }
    best
}
fn link_shape(a: Pos2, b: Pos2, color: Color32) -> egui::Shape {
    let dx = ((b.x - a.x).abs() * 0.5).max(40.);
    egui::epaint::CubicBezierShape::from_points_stroke([a, a + Vec2::new(dx, 0.), b - Vec2::new(dx, 0.), b], false, Color32::TRANSPARENT, egui::Stroke::new(2., color)).into()
}

impl App {
    /// Switch panel `i` to one view (the image, node editor, audio or network), closing the others.
    pub fn show_panel_view(&mut self, i: usize, view: crate::PanelView) {
        use crate::PanelView::*;
        let p = &mut self.panels[i];
        p.audio_view = view == Audio;
        p.network_view = view == Network;
        p.storage_view = view == Storage;
        p.content_view = view == Content;
        p.perf_view = view == Perf;
        if view == Nodes {
            self.open_node_editor(i);
        } else {
            self.panels[i].editor.open = false;
        }
        self.active = i;
    }
    /// Open the network map as its own panel (a copy of the active one switched to the map),
    /// rather than taking over a panel that shows a picture.
    pub fn open_network_panel(&mut self) {
        self.open_view_panel(crate::PanelView::Network, "Network");
    }
    /// Open a tool view (network, storage) as its own panel, or show the one already open.
    pub fn open_view_panel(&mut self, view: crate::PanelView, name: &str) {
        if let Some(k) = (0..self.panels.len()).find(|&k| self.panel_view(k) == view) {
            self.show_in_active_cell(k);
            self.active = k;
            return;
        }
        self.duplicate_active();
        let k = self.active;
        self.show_panel_view(k, view);
        self.experiment.names[k] = name.into();
    }
    /// Break the node pipeline of panel `i` out into a panel of its own (edits panel `i`).
    pub fn open_nodes_panel_for(&mut self, i: usize) -> Result<(), String> {
        if let Some(k) = (0..self.panels.len()).find(|&k| k != i && self.panels[k].editor.open && self.panels[k].editor.target == Some(i)) {
            self.show_in_active_cell(k);
            self.active = k;
            return Ok(());
        }
        let base = self.panel_name(i);
        let name = if base.ends_with(" · nodes") { base } else { format!("{base} · nodes") };
        let k = self.add_panel(self.experiment.views[i].clone(), name, None)?;
        self.place_new_panel(k);
        self.open_node_editor(i);
        self.panels[i].editor.open = false;
        self.panels[k].editor.open = true;
        self.panels[k].editor.target = Some(i);
        self.active = k;
        Ok(())
    }
    pub fn panel_view(&self, i: usize) -> crate::PanelView {
        let p = &self.panels[i];
        if p.perf_view {
            crate::PanelView::Perf
        } else if p.content_view {
            crate::PanelView::Content
        } else if p.storage_view {
            crate::PanelView::Storage
        } else if p.audio_view {
            crate::PanelView::Audio
        } else if p.network_view {
            crate::PanelView::Network
        } else if p.editor.open {
            crate::PanelView::Nodes
        } else {
            crate::PanelView::Image
        }
    }
    pub fn open_node_editor(&mut self, i: usize) {
        if self.experiment.views[i].transform.graph.nodes.is_empty() {
            let source = self.experiment.views[i].settings.source;
            let t = &mut self.experiment.views[i].transform;
            t.graph = Graph::for_view(t, source);
            t.graph.enabled = false;
        }
        self.panels[i].editor.open = true;
        self.active = i;
    }
}

/// Draw the editor for panel `i` inside `rect`.
pub fn show(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, i: usize, rect: egui::Rect) {
    // A broken-out nodes panel edits another panel's pipeline.
    let vi = target(app, i);
    sync_draft(app, vi);
    // The wheel (or pinch) zooms the canvas about the pointer, as in a material graph; popups
    // and menus over the canvas keep their own scrolling.
    if app.panels[i].editor.zoom <= 0. {
        app.panels[i].editor.zoom = 1.;
    }
    if let Some(p) = ctx.input(|s| s.pointer.hover_pos()).filter(|p| rect.contains(*p) && ctx.layer_id_at(*p) == Some(ui.layer_id())) {
        let factor = ctx.input(|s| s.zoom_delta() * (1. + s.smooth_scroll_delta.y * 0.0015));
        if (factor - 1.).abs() > 1e-4 {
            let st = &mut app.panels[i].editor;
            (st.pan, st.zoom) = zoom_about(st.pan, st.zoom, factor, p, rect.min);
        }
    }
    let z = app.panels[i].editor.zoom;
    ZOOM.with(|c| c.set(z));
    // Scale widget text and widget metrics with the canvas, so zoomed-out nodes stay inside
    // their boxes.
    {
        let st = ui.style_mut();
        for font in st.text_styles.values_mut() {
            font.size *= z;
        }
        let sp = &mut st.spacing;
        sp.interact_size *= z;
        sp.button_padding *= z;
        sp.item_spacing *= z;
        sp.icon_width *= z;
        sp.icon_width_inner *= z;
        sp.icon_spacing *= z;
        sp.combo_width *= z;
        sp.text_edit_width *= z;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4., Color32::from_rgb(14, 16, 21));
    // Background grid.
    let pan = app.panels[i].editor.pan;
    let origin = rect.min + pan + Vec2::new(24., 64.);
    let step = 24.;
    let mut x = rect.left() + (pan.x % step + step) % step;
    while x < rect.right() {
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], egui::Stroke::new(1., Color32::from_gray(22)));
        x += step;
    }
    let mut y = rect.top() + (pan.y % step + step) % step;
    while y < rect.bottom() {
        painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], egui::Stroke::new(1., Color32::from_gray(22)));
        y += step;
    }
    let canvas = ui.interact(rect, egui::Id::new(("node-canvas", i)), egui::Sense::click_and_drag());
    if canvas.dragged() && app.panels[i].editor.dragging_node.is_none() && app.panels[i].editor.pending.is_none() {
        app.panels[i].editor.pan += canvas.drag_delta();
    }
    if canvas.clicked() {
        app.panels[i].editor.selected = None;
    }
    if canvas.secondary_clicked() {
        app.panels[i].editor.add_at = canvas.interact_pointer_pos().map(|p| [(p.x - origin.x) / z, (p.y - origin.y) / z]);
    }
    let mut add: Option<(Op, [f32; 2])> = None;
    let mut add_comment = ctx.input(|s| s.key_pressed(egui::Key::C) && s.modifiers.is_none()) && !ctx.egui_wants_keyboard_input() && rect.contains(ctx.input(|s| s.pointer.hover_pos()).unwrap_or_default());
    canvas.context_menu(|ui| {
        let at = app.panels[i].editor.add_at.unwrap_or([40., 40.]);
        let mut search = std::mem::take(&mut app.panels[i].editor.search);
        add_menu_search(ui, &mut search, &mut |op| add = Some((op, at)));
        ui.separator();
        if ui.button("Comment box").on_hover_text("A labelled, coloured box to group nodes (around the selected node, if any). C also adds one.").clicked() {
            add_comment = true;
            ui.close();
        }
        app.panels[i].editor.search = search;
    });
    // Evaluate for previews when the graph or data changed.
    let graph = app.node_drafts[&vi].1.clone();
    let key = format!("{:?}|{}|{:?}|{}", graph, app.panels[i].data.rows.len(), app.panels[i].computed, if graph.uses_time() { nodes::time() } else { 0. });
    if app.panels[i].editor.cache_key != key {
        let evaluated = graph.evaluate(&app.panels[i].data);
        let st = &mut app.panels[i].editor;
        st.ranges.clear();
        st.error = graph.validate().err();
        match evaluated {
            Ok((_, cols)) => {
                for (id, outs) in cols {
                    for (k, c) in outs.iter().enumerate() {
                        let (mut lo, mut hi, mut bad) = (f64::INFINITY, f64::NEG_INFINITY, 0);
                        for v in c {
                            if v.is_finite() {
                                lo = lo.min(*v);
                                hi = hi.max(*v);
                            } else {
                                bad += 1;
                            }
                        }
                        st.ranges.insert((id, k), (lo, hi, bad));
                    }
                }
            }
            Err(e) => st.error = Some(e),
        }
        st.cache_key = key;
    }
    // Comment boxes (under the wires and nodes): drag the header to move the box with the
    // nodes inside it, the corner to resize, double-click the header to edit.
    let mut cedits: Vec<Box<dyn FnOnce(&mut Graph)>> = vec![];
    for c in &graph.comments {
        let r = egui::Rect::from_min_size(origin + Vec2::new(c.rect[0], c.rect[1]) * z, Vec2::new(c.rect[2], c.rect[3]) * z);
        if !r.intersects(rect) {
            continue;
        }
        let col = Color32::from_rgb(c.color[0], c.color[1], c.color[2]);
        painter.rect(r, 6., col.gamma_multiply(0.14), egui::Stroke::new(1.5, col.gamma_multiply(0.8)), egui::StrokeKind::Inside);
        let head = egui::Rect::from_min_size(r.min, Vec2::new(r.width(), 26. * z));
        painter.rect_filled(head, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, col.gamma_multiply(0.85));
        painter.text(head.left_center() + Vec2::new(10., 0.), egui::Align2::LEFT_CENTER, &c.title, egui::FontId::proportional(14. * z), Color32::WHITE);
        if !c.desc.is_empty() {
            let galley = painter.layout(c.desc.clone(), egui::FontId::proportional(11.5 * z), Color32::from_gray(200), (r.width() - 20.).max(20.));
            painter.galley(head.left_bottom() + Vec2::new(10., 6.), galley, Color32::from_gray(200));
        }
        let hr = ui.interact(head, egui::Id::new(("comment", i, c.id)), egui::Sense::click_and_drag()).on_hover_text("Drag to move the box and the nodes inside · double-click to edit title, notes and colour");
        if hr.drag_started() {
            let inside: Vec<u32> = graph.nodes.iter().filter(|n| r.contains_rect(node_rect(n, origin))).map(|n| n.id).collect();
            app.panels[i].editor.comment_drag = Some(inside);
        }
        if hr.dragged() {
            let (cid, d, carried) = (c.id, hr.drag_delta() / z, app.panels[i].editor.comment_drag.clone().unwrap_or_default());
            cedits.push(Box::new(move |g: &mut Graph| {
                if let Some(c) = g.comments.iter_mut().find(|c| c.id == cid) {
                    c.rect[0] += d.x;
                    c.rect[1] += d.y;
                }
                for n in g.nodes.iter_mut().filter(|n| carried.contains(&n.id)) {
                    n.pos = [n.pos[0] + d.x, n.pos[1] + d.y];
                }
            }));
        }
        if hr.drag_stopped() {
            app.panels[i].editor.comment_drag = None;
        }
        if hr.double_clicked() {
            app.panels[i].editor.comment_edit = Some(c.id);
        }
        let grip = egui::Rect::from_min_size(r.max - Vec2::splat(16.), Vec2::splat(16.));
        painter.line_segment([grip.right_top() + Vec2::new(-2., 4.), grip.left_bottom() + Vec2::new(4., -2.)], egui::Stroke::new(1.5, col));
        let gr = ui.interact(grip, egui::Id::new(("comment-grip", i, c.id)), egui::Sense::drag());
        if gr.hovered() || gr.dragged() {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        if gr.dragged() {
            let (cid, d) = (c.id, gr.drag_delta() / z);
            cedits.push(Box::new(move |g: &mut Graph| {
                if let Some(c) = g.comments.iter_mut().find(|c| c.id == cid) {
                    c.rect[2] = (c.rect[2] + d.x).max(140.);
                    c.rect[3] = (c.rect[3] + d.y).max(80.);
                }
            }));
        }
    }
    // Links.
    let pointer = ctx.input(|s| s.pointer.hover_pos());
    let alt = ctx.input(|s| s.modifiers.alt);
    // The wire under the pointer (not over a node): highlighted; Alt+click breaks it,
    // double-click adds a reroute knot on it.
    let over_node = pointer.is_some_and(|p| graph.nodes.iter().any(|n| node_rect(n, origin).contains(p)));
    let hovered_link = pointer.filter(|p| rect.contains(*p) && !over_node && app.panels[i].editor.pending.is_none()).and_then(|p| {
        graph
            .links
            .iter()
            .filter_map(|l| Some((l, link_distance(output_pos(graph.node(l.from.0)?, origin, l.from.1), input_pos(graph.node(l.to.0)?, origin, l.to.1), p))))
            .filter(|(_, d)| *d < 7.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(l, _)| (l.from, l.to))
    });
    for l in &graph.links {
        if let (Some(a), Some(b)) = (graph.node(l.from.0), graph.node(l.to.0)) {
            let hot = hovered_link == Some((l.from, l.to));
            let color = if hot { Color32::WHITE } else { category_color(a.op.spec().category).gamma_multiply(1.6) };
            let shape = link_shape(output_pos(a, origin, l.from.1), input_pos(b, origin, l.to.1), color);
            if hot {
                if let egui::Shape::CubicBezier(mut c) = shape.clone() {
                    c.stroke = egui::Stroke::new(4., color).into();
                    painter.add(c);
                }
            }
            painter.add(shape);
        }
    }
    if let (Some(_), Some(p)) = (hovered_link, pointer) {
        painter.text(p + Vec2::new(12., -14.), egui::Align2::LEFT_BOTTOM, "Alt+click: break · double-click: reroute", egui::FontId::proportional(11.), theme::MUTED);
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let mut break_link: Option<((u32, usize), (u32, usize))> = None;
    let mut reroute: Option<((u32, usize), (u32, usize), [f32; 2])> = None;
    if let (Some(l), Some(p)) = (hovered_link, pointer) {
        if canvas.double_clicked() {
            reroute = Some((l.0, l.1, [(p.x - origin.x) / z, (p.y - origin.y) / z]));
        } else if canvas.clicked() && alt {
            break_link = Some(l);
        }
    } else if canvas.double_clicked() {
        // Double-click empty canvas: search for a node to add right here.
        if let Some(p) = pointer {
            app.panels[i].editor.link_drop = Some(((u32::MAX, 0), [(p.x - origin.x) / z, (p.y - origin.y) / z], p));
        }
    }
    if let (Some((id, port)), Some(p)) = (app.panels[i].editor.pending, pointer) {
        if let Some(n) = graph.node(id) {
            painter.add(link_shape(output_pos(n, origin, port), p, theme::ACCENT));
        }
    }
    // Nodes.
    let mut edits: Vec<Box<dyn FnOnce(&mut Graph)>> = vec![];
    let mut connect: Option<((u32, usize), (u32, usize))> = None;
    let mut start_link: Option<(u32, usize)> = None;
    let mut detach: Option<(u32, usize)> = None;
    let released = ctx.input(|s| s.pointer.any_released());
    for n in &graph.nodes {
        let r = node_rect(n, origin);
        if !r.intersects(rect) {
            continue;
        }
        let spec = n.op.spec();
        let selected = app.panels[i].editor.selected == Some(n.id);
        if n.op == Op::Reroute {
            // A knot: drag it anywhere; wires go in on the left and out on the right. Drop a
            // wire on it to connect (in), drag from it to connect onward (out).
            let linked_in = graph.links.iter().any(|l| l.to == (n.id, 0));
            let col = graph.links.iter().find(|l| l.to == (n.id, 0)).and_then(|l| graph.node(l.from.0)).map_or(Color32::from_gray(150), |a| category_color(a.op.spec().category).gamma_multiply(1.6));
            painter.circle(r.center(), knot_r(), if linked_in { col } else { Color32::from_gray(60) }, egui::Stroke::new(if selected { 2. } else { 1. }, if selected { theme::ACCENT } else { Color32::from_gray(200) }));
            let hit = ui.interact(r.expand(4.), egui::Id::new(("knot", i, n.id)), egui::Sense::click_and_drag()).on_hover_text("Reroute knot · drag to move · drag from its right edge to wire onward · Delete removes");
            if hit.hovered() && released {
                if let Some(from) = app.panels[i].editor.pending {
                    connect = Some((from, (n.id, 0)));
                }
            }
            // Dragging from the right half starts a wire; from the left half moves the knot.
            let start_wire = hit.drag_started() && hit.interact_pointer_pos().is_some_and(|p| p.x > r.center().x + knot_r() * 0.3);
            if hit.clicked() || hit.drag_started() {
                app.panels[i].editor.selected = Some(n.id);
            }
            if start_wire {
                start_link = Some((n.id, 0));
            } else if hit.dragged() && app.panels[i].editor.pending.is_none() {
                let (d, id) = (hit.drag_delta() / z, n.id);
                edits.push(Box::new(move |g: &mut Graph| {
                    if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                        m.pos[0] += d.x;
                        m.pos[1] += d.y;
                    }
                }));
            }
            continue;
        }
        painter.rect(r, 6., Color32::from_rgb(28, 31, 38), egui::Stroke::new(if selected { 2. } else { 1. }, if selected { theme::ACCENT } else { theme::LINE }), egui::StrokeKind::Inside);
        let head = egui::Rect::from_min_size(r.min, Vec2::new(nw(n), HEAD()));
        painter.rect_filled(head.shrink(1.), egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, category_color(spec.category));
        let title = match n.op {
            Op::Var => format!("Var  $${}", n.text),
            Op::Get => format!("Get  $${}", n.text),
            _ => spec.title.to_string(),
        };
        painter.text(head.left_center() + Vec2::new(8., 0.), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(12.5 * z), Color32::WHITE);
        let hr = ui.interact(head, egui::Id::new(("node-head", i, n.id)), egui::Sense::click_and_drag()).on_hover_text(spec.help);
        // Corner grip: drag to resize (wider rows, taller formula box), double-click to reset.
        let grip = egui::Rect::from_min_size(r.max - Vec2::splat(14.), Vec2::splat(14.));
        for k in 1..=3 {
            let o = k as f32 * 3.5;
            painter.line_segment([Pos2::new(r.right() - o, r.bottom() - 2.), Pos2::new(r.right() - 2., r.bottom() - o)], egui::Stroke::new(1., Color32::from_gray(110)));
        }
        let gr = ui.interact(grip, egui::Id::new(("node-grip", i, n.id)), egui::Sense::click_and_drag()).on_hover_text("Drag to resize · double-click to reset");
        if gr.hovered() || gr.dragged() {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        if gr.dragged() || gr.double_clicked() {
            let (id, d, reset) = (n.id, gr.drag_delta() / z, gr.double_clicked());
            edits.push(Box::new(move |g: &mut Graph| {
                if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                    // Start from the automatic width so the first drag does not jump.
                    let base = if m.size == [0.; 2] { auto_w(m) } else { m.size[0] };
                    m.size = if reset { [0.; 2] } else { [(base + d.x).clamp(0.5, 900.), (m.size[1] + d.y).clamp(0., 900.)] };
                }
            }));
        }
        if hr.double_clicked() && matches!(n.op, Op::Var | Op::Get) {
            app.panels[i].editor.renaming = Some((n.id, n.text.clone()));
        }
        if hr.drag_started() || hr.clicked() {
            app.panels[i].editor.selected = Some(n.id);
        }
        if hr.drag_started() {
            app.panels[i].editor.dragging_node = Some(n.id);
        }
        if hr.dragged() {
            let d = hr.drag_delta() / z;
            let id = n.id;
            edits.push(Box::new(move |g: &mut Graph| {
                if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                    m.pos[0] += d.x;
                    m.pos[1] += d.y;
                }
            }));
        }
        if hr.drag_stopped() {
            app.panels[i].editor.dragging_node = None;
        }
        if n.op != Op::Output {
            let close = egui::Rect::from_center_size(head.right_center() - Vec2::new(12., 0.), Vec2::splat(16.));
            if ui.put(close, egui::Button::new(egui::RichText::new("×").small()).frame(false)).on_hover_text("Delete node").clicked() {
                let id = n.id;
                edits.push(Box::new(move |g: &mut Graph| g.remove(id)));
            }
        }
        let mut row = 0usize;
        let expr_rows = n.input_count() + n.op.spec().params.len() + 2;
        let grow = if n.op == Op::Expression { extra_h(n) } else { 0. };
        let row_rect = |k: usize| egui::Rect::from_min_size(Pos2::new(r.left() + 10., r.top() + HEAD() + ROW() * k as f32 + if k >= expr_rows { grow } else { 0. }), Vec2::new(nw(n) - 20., ROW()));
        // Inputs.
        let names = n.input_names();
        for (p, name) in names.iter().enumerate() {
            let name = name.as_str();
            let pos = input_pos(n, origin, p);
            let linked = graph.links.iter().any(|l| l.to == (n.id, p));
            painter.circle(pos, 5., if linked { theme::ACCENT } else { Color32::from_gray(60) }, egui::Stroke::new(1., Color32::from_gray(140)));
            let port = ui.interact(egui::Rect::from_center_size(pos, Vec2::splat(14.)), egui::Id::new(("in", i, n.id, p)), egui::Sense::click_and_drag());
            if port.hovered() && released {
                if let Some(from) = app.panels[i].editor.pending {
                    connect = Some((from, (n.id, p)));
                }
            }
            if linked && alt && port.clicked() {
                let to = (n.id, p);
                edits.push(Box::new(move |g: &mut Graph| g.links.retain(|l| l.to != to)));
            } else if linked && (port.clicked() || port.drag_started()) {
                detach = Some((n.id, p));
            }
            let rr = row_rect(row);
            if n.op == Op::Output && p == 3 && !linked {
                ui.put(rr, egui::Label::new(egui::RichText::new("Colour — not connected (panel colour)").small().color(theme::MUTED)));
            } else if linked {
                ui.put(rr, egui::Label::new(egui::RichText::new(name).small().color(theme::TEXT)));
            } else {
                let mut v = n.defaults.get(p).copied().unwrap_or(0.);
                let resp = ui.put(rr, egui::DragValue::new(&mut v).speed(0.01).prefix(format!("{name} ")));
                if resp.changed() {
                    let id = n.id;
                    edits.push(Box::new(move |g: &mut Graph| {
                        if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                            m.defaults.resize(m.input_count(), 0.);
                            m.defaults[p] = v;
                        }
                    }));
                }
            }
            row += 1;
        }
        // Parameters.
        for (k, (name, _)) in spec.params.iter().enumerate() {
            let rr = row_rect(row);
            let id = n.id;
            if n.op == Op::Field {
                let mut f = (n.param(0) as usize).min(FIELDS.len() - 1);
                let before = f;
                ui.scope_builder(egui::UiBuilder::new().max_rect(rr), |ui| {
                    egui::ComboBox::from_id_salt(("field", i, n.id)).selected_text(FIELDS[f]).width(nw(n) - 24.).show_ui(ui, |ui| {
                        for (j, name) in FIELDS.iter().enumerate() {
                            ui.selectable_value(&mut f, j, *name).on_hover_text(inspector::FIELD_HINTS[j]);
                        }
                    });
                });
                if f != before {
                    edits.push(Box::new(move |g: &mut Graph| {
                        if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                            m.params = vec![f as f64];
                        }
                    }));
                }
            } else {
                let mut v = n.param(k);
                if ui.put(rr, egui::DragValue::new(&mut v).speed(0.01).prefix(format!("{name} "))).changed() {
                    edits.push(Box::new(move |g: &mut Graph| {
                        if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                            let defaults: Vec<f64> = m.op.spec().params.iter().map(|p| p.1).collect();
                            m.params.resize(defaults.len(), 0.);
                            for (j, d) in defaults.iter().enumerate() {
                                if j >= m.params.len() {
                                    m.params.push(*d);
                                }
                            }
                            m.params[k] = v;
                        }
                    }));
                }
            }
            row += 1;
        }
        if matches!(n.op, Op::Expression | Op::Iterate | Op::LoopStart | Op::LoopEnd | Op::IfStart | Op::IfEnd | Op::IntConst | Op::ArrayNew | Op::ArrayGet | Op::ArraySet | Op::ArrayLen) {
            let rr = egui::Rect::from_min_size(row_rect(row).min, Vec2::new(nw(n) - 20., ROW() * 2. - 4. + extra_h(n)));
            let mut text = n.text.clone();
            let ok = match n.op {
                Op::Iterate => crate::formula::Program::parse(&text).is_ok(),
                Op::LoopStart | Op::LoopEnd | Op::IfStart | Op::IfEnd => !nodes::loop_decl(&text).0.is_empty(),
                Op::IntConst => text.trim().parse::<u64>().is_ok(),
                Op::ArrayNew | Op::ArrayGet | Op::ArraySet | Op::ArrayLen => !text.trim().is_empty(),
                _ => nodes::expr::parse_program(&text).is_ok(),
            };
            // No wrapping: the box scrolls both ways when the formula outgrows the node.
            let chars = text.lines().map(|l| l.chars().count()).max().unwrap_or(0).max(8) as f32;
            let text_w = (chars + 2.) * 7.2 * z;
            let resp = ui
                .scope_builder(egui::UiBuilder::new().max_rect(rr), |ui| {
                    egui::ScrollArea::both().id_salt(("expr-scroll", i, n.id)).max_width(rr.width()).max_height(rr.height()).auto_shrink([false; 2]).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(text_w.max(rr.width() - 12.)).min_size(Vec2::new(0., (rr.height() - 12.).max(0.))).desired_rows(2).text_color(if ok { theme::TEXT } else { theme::ERROR }))
                    }).inner
                })
                .inner;
            if resp.changed() {
                let id = n.id;
                edits.push(Box::new(move |g: &mut Graph| {
                    if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                        m.text = text;
                        // $name pins that disappeared take their links with them.
                        let (count, outs) = (m.input_count(), m.output_count());
                        g.links.retain(|l| !(l.to.0 == id && l.to.1 >= count) && !(l.from.0 == id && l.from.1 >= outs));
                    }
                }));
            }
            row += 2;
        }
        // Outputs with live value ranges.
        let out_names = n.output_names();
        for (p, name) in out_names.iter().enumerate() {
            let name = name.as_str();
            let pos = output_pos(n, origin, p);
            painter.circle(pos, 5., category_color(spec.category).gamma_multiply(1.5), egui::Stroke::new(1., Color32::from_gray(160)));
            let port = ui.interact(egui::Rect::from_center_size(pos, Vec2::splat(14.)), egui::Id::new(("out", i, n.id, p)), egui::Sense::click_and_drag());
            if port.clicked() && alt {
                let from = (n.id, p);
                edits.push(Box::new(move |g: &mut Graph| g.links.retain(|l| l.from != from)));
            } else if port.drag_started() {
                start_link = Some((n.id, p));
            }
            port.on_hover_text("Drag to connect · Alt+click breaks every link from here");
            let rr = row_rect(row);
            let range = app.panels[i].editor.ranges.get(&(n.id, p)).map(|(lo, hi, bad)| {
                if lo.is_finite() { format!("{} {}…{}{}", name, short(*lo), short(*hi), if *bad > 0 { format!(" ({bad} gaps)") } else { String::new() }) } else { format!("{name} — no finite values") }
            });
            painter.text(rr.right_center(), egui::Align2::RIGHT_CENTER, range.unwrap_or_else(|| name.to_string()), egui::FontId::proportional(10.5 * z), theme::MUTED);
            row += 1;
        }
    }
    let editor = &mut app.panels[i].editor;
    if let Some(s) = start_link {
        editor.pending = Some(s);
    }
    let g = &mut app.node_drafts.get_mut(&vi).unwrap().1;
    if let Some(to) = detach {
        if let Some(pos) = g.links.iter().position(|l| l.to == to) {
            let l = g.links.remove(pos);
            editor.pending = Some(l.from);
        }
    }
    for e in edits {
        e(g);
    }
    for e in cedits {
        e(g);
    }
    if add_comment {
        let id = g.next_comment_id();
        let rect = match editor.selected.and_then(|s| g.node(s)) {
            // Around the selected node, with room for a title.
            Some(n) => [n.pos[0] - 30., n.pos[1] - 50., 178. + n.size[0] + 60., 220. + n.size[1]],
            None => {
                let at = editor.add_at.unwrap_or([40., 40.]);
                [at[0], at[1], 420., 260.]
            }
        };
        g.comments.push(nodes::Comment { id, rect, ..Default::default() });
        editor.comment_edit = Some(id);
    }
    // Rename a Variable (Gets and $$ references follow) or point a Get at another variable.
    if let Some((id, mut name)) = editor.renaming.take() {
        let mut keep = true;
        let op = g.node(id).map(|n| n.op);
        let vars: Vec<String> = g.var_names();
        let at = g.node(id).map(|n| node_rect(n, origin).left_top()).unwrap_or(rect.center());
        let mut apply = false;
        egui::Area::new(egui::Id::new(("rename-var", i))).order(egui::Order::Foreground).fixed_pos(at - Vec2::new(0., 70.)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(egui::RichText::new(if op == Some(Op::Get) { "Read which variable?" } else { "Variable name" }).small().color(theme::MUTED));
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(200.).hint_text("letters, digits, _"));
                r.request_focus();
                if op == Some(Op::Get) {
                    ui.horizontal_wrapped(|ui| {
                        for v in &vars {
                            if ui.small_button(format!("$${v}")).clicked() {
                                name = v.clone();
                                apply = true;
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() || ctx.input(|s| s.key_pressed(egui::Key::Enter)) {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() || ctx.input(|s| s.key_pressed(egui::Key::Escape)) {
                        keep = false;
                    }
                });
            });
        });
        if apply {
            let name = name.trim().to_string();
            if !nodes::expr::valid_name(&name) {
                editor.error = Some(format!("“{name}” is not a valid name (letters, digits, _; not starting with a digit)"));
            } else if op == Some(Op::Var) {
                let old = g.node(id).map(|n| n.text.clone()).unwrap_or_default();
                if !old.eq_ignore_ascii_case(&name) && g.var_source(&name).is_some() {
                    editor.error = Some(format!("A variable named {name} already exists"));
                } else {
                    g.rename_var(&old, &name);
                    editor.error = None;
                }
            } else if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                m.text = name;
                editor.error = None;
            }
            keep = false;
        }
        if keep {
            editor.renaming = Some((id, name));
        }
    }
    // Comment editor: title, notes, colour (swatches or full picker), delete (nodes stay).
    if let Some(cid) = editor.comment_edit {
        let mut close = false;
        let mut delete = false;
        if let Some(c) = g.comments.iter_mut().find(|c| c.id == cid) {
            let at = origin + Vec2::new(c.rect[0], c.rect[1]) * z - Vec2::new(0., 8.);
            egui::Area::new(egui::Id::new(("comment-edit", i))).order(egui::Order::Foreground).fixed_pos(at).pivot(egui::Align2::LEFT_BOTTOM).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(320.);
                    ui.add(egui::TextEdit::singleline(&mut c.title).desired_width(300.).hint_text("Title"));
                    ui.add(egui::TextEdit::multiline(&mut c.desc).desired_width(300.).desired_rows(3).hint_text("Notes (what this group does)"));
                    ui.horizontal_wrapped(|ui| {
                        for rgb in [[70, 110, 170], [60, 140, 110], [150, 110, 50], [160, 70, 80], [120, 80, 160], [90, 90, 100], [40, 130, 150], [170, 140, 60]] {
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(18., 18.), egui::Sense::click());
                            ui.painter().rect(r, 3., Color32::from_rgb(rgb[0], rgb[1], rgb[2]), egui::Stroke::new(if c.color == rgb { 2. } else { 0.5 }, Color32::WHITE), egui::StrokeKind::Inside);
                            if resp.clicked() {
                                c.color = rgb;
                            }
                        }
                        ui.separator();
                        egui::color_picker::color_edit_button_srgb(ui, &mut c.color).on_hover_text("Any colour");
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Done").clicked() {
                            close = true;
                        }
                        if ui.add(egui::Button::new(egui::RichText::new("Delete box").color(theme::ERROR))).on_hover_text("Removes the box; the nodes inside stay where they are").clicked() {
                            delete = true;
                        }
                    });
                });
            });
        } else {
            close = true;
        }
        if delete {
            g.comments.retain(|c| c.id != cid);
            close = true;
        }
        if close {
            editor.comment_edit = None;
        }
    }
    if let Some((from, to)) = break_link {
        g.links.retain(|l| !(l.from == from && l.to == to));
    }
    if let Some((from, to, at)) = reroute {
        g.links.retain(|l| !(l.from == from && l.to == to));
        let k = g.add(Op::Reroute, at);
        let _ = g.connect(from, (k, 0));
        let _ = g.connect((k, 0), to);
        editor.selected = Some(k);
    }
    if let Some((from, to)) = connect {
        if let Err(e) = g.connect(from, to) {
            editor.error = Some(e);
        }
        editor.pending = None;
    }
    if released && connect.is_none() {
        // Dropped on empty canvas: offer a node to connect to.
        if let (Some(from), Some(p)) = (editor.pending, pointer) {
            if rect.contains(p) && !graph.nodes.iter().any(|n| node_rect(n, origin).contains(p)) {
                editor.link_drop = Some((from, [(p.x - origin.x) / z, (p.y - origin.y) / z], p));
            }
        }
        editor.pending = None;
    }
    if let Some((op, at)) = add {
        let id = g.add(op, at);
        editor.selected = Some(id);
    }
    if let Some(sel) = editor.selected {
        if ctx.input(|s| s.key_pressed(egui::Key::Delete)) && !ctx.egui_wants_keyboard_input() {
            g.remove(sel);
            editor.selected = None;
        }
    }
    // Ctrl+D duplicates the selected node (parameters, defaults and expression; not links).
    if let Some(sel) = editor.selected.filter(|_| ctx.input(|s| s.modifiers.command && s.key_pressed(egui::Key::D)) && !ctx.egui_wants_keyboard_input()) {
        if let Some(n) = g.node(sel).filter(|n| n.op != Op::Output).cloned() {
            let id = g.add(n.op, [n.pos[0] + 30., n.pos[1] + 30.]);
            if let Some(m) = g.nodes.iter_mut().find(|m| m.id == id) {
                m.params = n.params.clone();
                m.defaults = n.defaults.clone();
                m.text = n.text.clone();
            }
            editor.selected = Some(id);
        }
    }
    // F frames every node.
    if ctx.input(|s| s.key_pressed(egui::Key::F)) && !ctx.egui_wants_keyboard_input() {
        frame_all(app, i, rect);
    }
    let editor = &mut app.panels[i].editor;
    if let Some((from, at, screen)) = editor.link_drop {
        let mut chosen = None;
        let mut close = false;
        egui::Area::new(egui::Id::new(("link-drop", i))).order(egui::Order::Foreground).fixed_pos(screen).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(egui::RichText::new(if from.0 == u32::MAX { "Add a node here" } else { "Add a node connected to this output" }).small().color(theme::MUTED));
                let mut search = std::mem::take(&mut editor.search);
                add_menu_search(ui, &mut search, &mut |op| chosen = Some(op));
                editor.search = search;
                if ui.small_button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if ctx.input(|s| s.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        // A click anywhere else (canvas, panels) dismisses it; clicks in the popup or its
        // sub-menus (foreground layers) do not.
        if let Some(pos) = ctx.input(|s| s.pointer.any_pressed().then(|| s.pointer.interact_pos()).flatten()) {
            if ctx.layer_id_at(pos).is_none_or(|l| l.order != egui::Order::Foreground) {
                close = true;
            }
        }
        if let Some(op) = chosen {
            let g = &mut app.node_drafts.get_mut(&vi).unwrap().1;
            let id = g.add(op, at);
            if from.0 != u32::MAX && !op.spec().inputs.is_empty() {
                if let Err(e) = g.connect(from, (id, 0)) {
                    app.panels[i].editor.error = Some(e);
                }
            }
            app.panels[i].editor.selected = Some(id);
            close = true;
        }
        if close {
            app.panels[i].editor.link_drop = None;
        }
    }
    toolbar(app, ctx, i, rect);
}

/// Zoom the canvas by `factor` about `pointer`, keeping the canvas point under it fixed.
/// Returns the new (pan, zoom); zoom is clamped to 30–250%.
/// Keep the draft in step with the view's graph when it changes from outside the editor
/// (undo, bookmarks, JSON, another editor); a draft with unapplied edits is replaced then.
fn sync_draft(app: &mut App, vi: usize) {
    let live = &app.experiment.views[vi].transform.graph;
    let e = app.node_drafts.entry(vi).or_insert_with(|| (live.clone(), live.clone()));
    if e.0 != *live {
        *e = (live.clone(), live.clone());
    }
}
/// Apply the draft to the view (after validating it).
fn compile(app: &mut App, i: usize, vi: usize) {
    let draft = app.node_drafts[&vi].1.clone();
    if !draft.nodes.is_empty() {
        if let Err(e) = draft.validate() {
            app.panels[i].editor.error = Some(format!("Not compiled: {e}"));
            return;
        }
    }
    app.panels[i].editor.error = None;
    app.experiment.views[vi].transform.graph = draft.clone();
    app.node_drafts.insert(vi, (draft.clone(), draft));
}
/// The panel whose pipeline panel `i`'s editor edits.
pub fn target(app: &App, i: usize) -> usize {
    app.panels[i].editor.target.filter(|&k| k < app.experiment.views.len() && k != i).unwrap_or(i)
}
fn zoom_about(pan: Vec2, zoom: f32, factor: f32, pointer: Pos2, rect_min: Pos2) -> (Vec2, f32) {
    let next = (zoom * factor).clamp(0.3, 2.5);
    let origin = rect_min + pan + Vec2::new(24., 64.);
    let world = (pointer - origin) / zoom;
    (pan + (pointer - origin) - world * next, next)
}
/// Pan so every node is visible (centred in the canvas).
fn frame_all(app: &mut App, i: usize, rect: egui::Rect) {
    // A broken-out nodes panel edits another panel's pipeline.
    let vi = target(app, i);
    let g = &app.node_drafts[&vi].1;
    if g.nodes.is_empty() {
        return;
    }
    let mut b = egui::Rect::NOTHING;
    for n in &g.nodes {
        b = b.union(node_rect(n, Pos2::ZERO));
    }
    // origin = rect.min + pan + (24, 64): choose pan so b's centre lands on the canvas centre.
    let want = rect.center() - b.center().to_vec2();
    let _ = zoom();
    app.panels[i].editor.pan = want - rect.min - Vec2::new(24., 64.);
}
fn short(x: f64) -> String {
    if x == 0. {
        "0".into()
    } else if x.abs() >= 1e4 || x.abs() < 1e-3 {
        format!("{x:.2e}")
    } else {
        format!("{x:.3}")
    }
}

/// Add-node menu with a search box: typing lists matching nodes across all categories.
pub fn add_menu_search(ui: &mut egui::Ui, search: &mut String, add: &mut dyn FnMut(Op)) {
    let r = ui.add(egui::TextEdit::singleline(search).hint_text("Search nodes…").desired_width(180.));
    r.request_focus();
    let q = search.trim().to_lowercase();
    if q.is_empty() {
        add_menu(ui, add);
        return;
    }
    let mut any = false;
    for op in Op::ALL.iter().filter(|o| !matches!(o, Op::Iterate | Op::Zeta | Op::Surface | Op::Random | Op::CPowF | Op::Grid | Op::Sequence | Op::Volume | Op::Samples)) {
        let s = op.spec();
        if s.title.to_lowercase().contains(&q) || s.help.to_lowercase().contains(&q) || s.category.to_lowercase().contains(&q) {
            any = true;
            if ui.button(format!("{}  ·  {}", s.title, s.category)).on_hover_text(s.help).clicked() {
                add(*op);
                search.clear();
                ui.close();
            }
        }
    }
    if !any {
        ui.label(egui::RichText::new("No matching nodes").small().color(theme::MUTED));
    }
}
pub fn add_menu(ui: &mut egui::Ui, add: &mut dyn FnMut(Op)) {
    for cat in ["Input", "Program", "Loop", "Logic", "Integer", "Memory", "Domain", "Generator", "Variables", "Math", "Shape", "Statistics", "Complex", "Transform", "Dimension", "Custom", "Utility"] {
        ui.menu_button(cat, |ui| {
            // Big single-purpose nodes stay loadable in old graphs but are not offered: build
            // from basic nodes (loops, ifs, maths, arrays, Emit) instead.
            for op in Op::ALL.iter().filter(|o| o.spec().category == cat && !matches!(o, Op::Iterate | Op::Zeta | Op::Surface | Op::Random | Op::CPowF | Op::Grid | Op::Sequence | Op::Volume | Op::Samples)) {
                let s = op.spec();
                if ui.button(s.title).on_hover_text(s.help).clicked() {
                    add(*op);
                    ui.close();
                }
            }
        });
    }
}

fn toolbar(app: &mut App, ctx: &egui::Context, i: usize, rect: egui::Rect) {
    // A broken-out nodes panel edits another panel's pipeline.
    let vi = target(app, i);
    sync_draft(app, vi);
    egui::Area::new(egui::Id::new(("node-toolbar", i)))
        .order(egui::Order::Middle)
        .fixed_pos(rect.left_top() + Vec2::new(8., 8.))
        .constrain_to(rect)
        .show(ctx, |ui| {
            egui::Frame::new().fill(Color32::from_rgba_unmultiplied(16, 18, 23, 230)).corner_radius(8).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                // Wrap onto more rows in narrow panels rather than running off the edge.
                ui.set_max_width((rect.width() - 32.).max(200.));
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("⏺").color(theme::tint(i)));
                    let name = app.panel_name(vi);
                    ui.allocate_ui(egui::vec2(220., 20.), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(format!("{name} — pipeline")).strong()).truncate()).on_hover_text(format!("Pipeline of {name}"));
                    });
                    if ui.add(egui::Button::new("⏴ Back to view").fill(theme::ACCENT_DIM)).on_hover_text("Show the result (Esc)").clicked() {
                        app.panels[i].editor.open = false;
                    }
                    ui.separator();
                    let mut on = app.experiment.views[vi].transform.graph.enabled;
                    if ui.checkbox(&mut on, "Use this pipeline").on_hover_text("When off, the panel uses the simple field mapping from the inspector; the graph is kept. Applies at once.").changed() {
                        // Immediate, in the live graph and the draft alike.
                        app.experiment.views[vi].transform.graph.enabled = on;
                        let d = app.node_drafts.get_mut(&vi).unwrap();
                        d.0.enabled = on;
                        d.1.enabled = on;
                    }
                    let mut add = None;
                    let mut search = std::mem::take(&mut app.panels[i].editor.search);
                    ui.menu_button("+ Add node", |ui| add_menu_search(ui, &mut search, &mut |op| add = Some(op)));
                    app.panels[i].editor.search = search;
                    let g = &mut app.node_drafts.get_mut(&vi).unwrap().1;
                    if crate::json_io::menu(ui, &format!("graph-{i}"), "visual-nodes", g, &|g: &nodes::Graph| if g.nodes.is_empty() { Ok(()) } else { g.validate() }) {
                        app.panels[i].fit_pending = true;
                    }
                    if ui.button("Frame all").on_hover_text("Pan so every node is visible (F)").clicked() {
                        frame_all(app, i, rect);
                    }
                    let zoom = app.panels[i].editor.zoom;
                    if ui.small_button(format!("{:.0}%", zoom * 100.)).on_hover_text("Canvas zoom (mouse wheel over the canvas). Click to reset to 100%.").clicked() {
                        app.panels[i].editor.zoom = 1.;
                    }
                    if let Some(op) = add {
                        let st = &app.panels[i].editor;
                        let at = [120. - st.pan.x, 60. - st.pan.y];
                        let id = app.node_drafts.get_mut(&vi).unwrap().1.add(op, at);
                        app.panels[i].editor.selected = Some(id);
                    }
                    if ui.button("Reset from mapping").on_hover_text("Rebuild the graph from the inspector's field mapping and transforms").clicked() {
                        let t = &app.experiment.views[vi].transform;
                        let mut g = Graph::for_view(t, app.experiment.views[vi].settings.source);
                        g.enabled = t.graph.enabled;
                        app.node_drafts.get_mut(&vi).unwrap().1 = g;
                    }
                    ui.menu_button("Examples", |ui| {
                        for (name, build) in examples() {
                            if ui.button(name).clicked() {
                                let enabled = app.experiment.views[vi].transform.graph.enabled;
                                app.node_drafts.get_mut(&vi).unwrap().1 = build().spread(1.45);
                                app.node_drafts.get_mut(&vi).unwrap().1.enabled = enabled;
                                ui.close();
                            }
                        }
                    });
                    // Compile: copy the draft into the view. Green when the view already runs
                    // what you see, blue when there are edits to apply.
                    let (base, draft) = &app.node_drafts[&vi];
                    let dirty = base != draft;
                    let (text, fill, tip) = if dirty {
                        ("⟳ Compile", theme::ACCENT, "Apply the edited pipeline to the view (Ctrl+Enter)")
                    } else {
                        ("✓ Compiled", egui::Color32::from_rgb(46, 125, 70), "The view runs this pipeline; nothing to apply")
                    };
                    let pressed = ui.add(egui::Button::new(egui::RichText::new(text).color(egui::Color32::WHITE)).fill(fill)).on_hover_text(tip).clicked()
                        || (dirty && ctx.input(|s| s.modifiers.command && s.key_pressed(egui::Key::Enter)));
                    if pressed && dirty {
                        compile(app, i, vi);
                    }
                });
                let st = &app.panels[i].editor;
                if let Some(e) = &st.error {
                    ui.label(egui::RichText::new(e).small().color(theme::ERROR));
                } else if !app.experiment.views[vi].transform.graph.enabled {
                    ui.label(egui::RichText::new("Pipeline is off — tick “Use this pipeline” to apply it.").small().color(theme::WARN));
                } else {
                    ui.label(egui::RichText::new("Drag from an output dot to an input dot to connect (drop on empty canvas to add a connected node) · double-click the canvas or right-click to add · Alt+click a wire or pin breaks it · double-click a wire adds a reroute · drag a header to move · Ctrl+D duplicates · the wheel zooms · F frames all · Delete removes · edits apply when you press Compile (Ctrl+Enter)").small().color(theme::MUTED));
                }
            });
        });
    if ctx.input(|s| s.key_pressed(egui::Key::Escape)) && !ctx.egui_wants_keyboard_input() {
        app.panels[i].editor.open = false;
    }
}

/// Ready-made pipelines that show what the nodes can do.
pub fn examples() -> Vec<(&'static str, fn() -> Graph)> {
    fn field(g: &mut Graph, f: usize, x: f32, y: f32) -> u32 {
        let id = g.add(Op::Field, [x, y]);
        g.nodes.last_mut().unwrap().params = vec![f as f64];
        id
    }
    vec![
        ("Rippling crown: waves lift the shape into 3D, tilted and spinning (⏱ Realtime)", || {
            let mut g = Graph { enabled: true, ..Default::default() };
            let (a, b) = (field(&mut g, 0, 0., 0.), field(&mut g, 1, 0., 90.));
            // Z: circular waves travelling outward over time.
            let z = g.add(Op::Expression, [200., 200.]);
            g.nodes.last_mut().unwrap().text = "0.35*sin(9*hypot(re, im) - 2.5*time)*exp(-0.6*hypot(re, im))".into();
            let t = g.add(Op::Time, [200., 320.]);
            g.nodes.last_mut().unwrap().params = vec![0.4, 4.];
            let k = g.add(Op::Reroute, [420., 340.]);
            // A fixed tilt (pitch) so the relief reads as 3D, plus the spin (+yaw).
            let r = g.add(Op::Rotate3, [580., 40.]);
            g.nodes.last_mut().unwrap().params = vec![0., -1.05, 0.];
            let o = g.add(Op::Output, [800., 40.]);
            g.connect((a, 0), (r, 0)).unwrap();
            g.connect((b, 0), (r, 1)).unwrap();
            g.connect((z, 0), (r, 2)).unwrap();
            g.connect((t, 0), (k, 0)).unwrap();
            g.connect((k, 0), (r, 3)).unwrap();
            for p in 0..3 {
                g.connect((r, p), (o, p)).unwrap();
            }
            g.connect((z, 0), (o, 3)).unwrap();
            g
        }),
        ("Spinning 3D (Time → Rotate 3D; turn on ⏱ Realtime)", || {
            let mut g = Graph { enabled: true, ..Default::default() };
            let (a, b, n) = (field(&mut g, 0, 0., 0.), field(&mut g, 1, 0., 90.), field(&mut g, 6, 0., 180.));
            let l = g.add(Op::SignedLog, [200., 180.]);
            let s = g.add(Op::Rescale, [380., 180.]);
            let t = g.add(Op::Time, [200., 300.]);
            // speed 0.5 rad/s through a knot (rerouted wire) into +yaw.
            g.nodes.last_mut().unwrap().params = vec![0.5, 4.];
            let k = g.add(Op::Reroute, [420., 320.]);
            let r = g.add(Op::Rotate3, [580., 40.]);
            let o = g.add(Op::Output, [800., 40.]);
            g.connect((n, 0), (l, 0)).unwrap();
            g.connect((l, 0), (s, 0)).unwrap();
            g.connect((a, 0), (r, 0)).unwrap();
            g.connect((b, 0), (r, 1)).unwrap();
            g.connect((s, 0), (r, 2)).unwrap();
            g.connect((t, 0), (k, 0)).unwrap();
            g.connect((k, 0), (r, 3)).unwrap();
            for p in 0..3 {
                g.connect((r, p), (o, p)).unwrap();
            }
            g.connect((s, 0), (o, 3)).unwrap();
            g
        }),
        ("Escape-height surface: (Re c, Im c, slog n)", || {
            let mut g = Graph { enabled: true, ..Default::default() };
            let (a, b, n) = (field(&mut g, 0, 0., 0.), field(&mut g, 1, 0., 90.), field(&mut g, 6, 0., 180.));
            let l = g.add(Op::SignedLog, [200., 180.]);
            let s = g.add(Op::Rescale, [380., 180.]);
            let o = g.add(Op::Output, [580., 40.]);
            g.connect((n, 0), (l, 0)).unwrap();
            g.connect((l, 0), (s, 0)).unwrap();
            g.connect((a, 0), (o, 0)).unwrap();
            g.connect((b, 0), (o, 1)).unwrap();
            g.connect((s, 0), (o, 2)).unwrap();
            g.connect((s, 0), (o, 3)).unwrap();
            g
        }),
        ("Squared plane: c² (complex power)", || {
            let mut g = Graph { enabled: true, ..Default::default() };
            let (a, b, m) = (field(&mut g, 0, 0., 0.), field(&mut g, 1, 0., 90.), field(&mut g, 4, 0., 200.));
            let p = g.add(Op::CPow, [200., 20.]);
            let o = g.add(Op::Output, [420., 40.]);
            g.connect((a, 0), (p, 0)).unwrap();
            g.connect((b, 0), (p, 1)).unwrap();
            g.connect((p, 0), (o, 0)).unwrap();
            g.connect((p, 1), (o, 1)).unwrap();
            g.connect((m, 0), (o, 2)).unwrap();
            g
        }),
        ("4-D rotation: rotate magnitude into X", || {
            let mut g = Graph { enabled: true, ..Default::default() };
            let (a, b, z, w) = (field(&mut g, 0, 0., 0.), field(&mut g, 1, 0., 90.), field(&mut g, 4, 0., 180.), field(&mut g, 5, 0., 270.));
            let r = g.add(Op::Rotate2, [200., 120.]);
            g.nodes.last_mut().unwrap().params = vec![0.6];
            let o = g.add(Op::Output, [420., 40.]);
            g.connect((a, 0), (r, 0)).unwrap();
            g.connect((w, 0), (r, 1)).unwrap();
            g.connect((r, 0), (o, 0)).unwrap();
            g.connect((b, 0), (o, 1)).unwrap();
            g.connect((z, 0), (o, 2)).unwrap();
            g
        }),
        ("Custom formula: sin(re·n)/(1+mag)", || {
            let mut g = Graph { enabled: true, ..Default::default() };
            let (a, b) = (field(&mut g, 0, 0., 0.), field(&mut g, 1, 0., 90.));
            let e = g.add(Op::Expression, [200., 160.]);
            g.nodes.last_mut().unwrap().text = "sin(re*n/20)/(1+mag)".into();
            let o = g.add(Op::Output, [440., 40.]);
            g.connect((a, 0), (o, 0)).unwrap();
            g.connect((b, 0), (o, 1)).unwrap();
            g.connect((e, 0), (o, 2)).unwrap();
            g
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zooming_keeps_the_point_under_the_pointer_fixed() {
        let rect_min = Pos2::new(100., 50.);
        let (mut pan, mut zoom) = (Vec2::new(-40., 25.), 1.0f32);
        let pointer = Pos2::new(420., 310.);
        // Canvas (world) coordinates of the pointer: (pointer − origin)/zoom.
        let world = |pan: Vec2, zoom: f32| (pointer - (rect_min + pan + Vec2::new(24., 64.))) / zoom;
        let w0 = world(pan, zoom);
        for factor in [1.25, 1.25, 0.5, 3.0, 0.1] {
            (pan, zoom) = zoom_about(pan, zoom, factor, pointer, rect_min);
            assert!((0.3..=2.5).contains(&zoom));
            let w = world(pan, zoom);
            assert!((w - w0).length() < 1e-3, "point drifted: {w0:?} → {w:?} at zoom {zoom}");
        }
        // Node geometry scales with the zoom.
        ZOOM.with(|z| z.set(2.));
        assert_eq!((W(), ROW(), HEAD()), (356., 42., 48.));
        ZOOM.with(|z| z.set(1.));
    }
    #[test]
    fn ctrl_scroll_in_the_real_editor_zooms_about_the_pointer() {
        use eframe::egui::{Event, Modifiers, MouseWheelUnit, RawInput, TouchPhase};
        let mut app = App::default();
        app.open_node_editor(0);
        let ctx = egui::Context::default();
        let at = Pos2::new(500., 400.);
        let run = |app: &mut App, events: Vec<Event>| {
            let raw = RawInput { events, screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 700.))), ..Default::default() };
            let mut rect = egui::Rect::NOTHING;
            let _ = ctx.run_ui(raw, |ui| {
                rect = ui.max_rect();
                show(app, ui, &ui.ctx().clone(), 0, rect);
            });
            rect
        };
        let rect = run(&mut app, vec![Event::PointerMoved(at)]);
        let world = |app: &App| {
            let st = &app.panels[0].editor;
            (at - (rect.min + st.pan + Vec2::new(24., 64.))) / st.zoom.max(1e-6)
        };
        let before = world(&app);
        run(&mut app, vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerMoved(at), Event::MouseWheel { unit: MouseWheelUnit::Line, delta: Vec2::new(0., 3.), phase: TouchPhase::Move, modifiers: Modifiers::COMMAND }]);
        for _ in 0..5 {
            run(&mut app, vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerMoved(at)]);
        }
        let z = app.panels[0].editor.zoom;
        assert!(z > 1.01, "Ctrl+scroll should zoom the canvas in (zoom {z})");
        assert!((world(&app) - before).length() < 0.5, "the canvas point under the pointer moved: {before:?} → {:?}", world(&app));
    }
    #[test]
    fn examples_are_valid_and_editor_draws() {
        let mut c = math::Settings::default();
        c.resolution = 16;
        let d = math::generate(&c).unwrap();
        for (name, build) in examples() {
            let g = build();
            g.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
            let (o, _) = g.evaluate(&d).unwrap();
            assert!(o.xyz.iter().any(|p| p.iter().all(|x| x.is_finite())), "{name}");
        }
        let mut app = App::default();
        app.panels[0].data = d;
        app.panels[0].computed = Some(c);
        app.open_node_editor(0);
        assert!(app.panels[0].editor.open);
        assert!(!app.experiment.views[0].transform.graph.enabled, "opening the editor never changes the view");
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = ui.max_rect();
            show(&mut app, ui, &ui.ctx().clone(), 0, rect);
        });
        assert!(app.panels[0].editor.ranges.len() > 3, "previews were evaluated");
    }
}
