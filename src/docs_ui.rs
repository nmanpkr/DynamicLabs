//! The built-in guide (`docs/guide.dlhelp`, compiled into the binary), its window, the
//! on-screen text index used by search, and the blue "here it is" highlight.
//!
//! Guide format: `@ Title | keywords` starts a topic; following lines are its text; lines
//! starting `- ` are bullets; `[label](action:arg)` is a link. Links can only run the
//! built-in editor actions in [`run_link`]: no files, URLs, programs or shell, and `set:`
//! patches go through the same validation as any other view edit.
use crate::*;

const GUIDE: &str = include_str!("../docs/guide.dlhelp");

#[derive(Clone, Debug)]
pub struct Topic {
    pub title: String,
    pub keywords: String,
    pub lines: Vec<String>,
}
pub fn topics() -> Vec<Topic> {
    let mut out: Vec<Topic> = vec![];
    for line in GUIDE.lines() {
        if let Some(h) = line.strip_prefix("@ ") {
            let (title, kw) = h.split_once('|').unwrap_or((h, ""));
            out.push(Topic { title: title.trim().into(), keywords: kw.trim().into(), lines: vec![] });
        } else if let Some(t) = out.last_mut() {
            if !line.trim().is_empty() {
                t.lines.push(line.to_string());
            }
        }
    }
    out
}
/// Text without link syntax (for search and plain display).
pub fn plain(line: &str) -> String {
    let mut s = String::new();
    for part in parse(line) {
        match part {
            Part::Text(t) => s += &t,
            Part::Link(l, _) => s += &l,
        }
    }
    s
}
enum Part {
    Text(String),
    Link(String, String),
}
fn parse(line: &str) -> Vec<Part> {
    let mut out = vec![];
    let mut rest = line;
    while let Some(a) = rest.find('[') {
        let Some(b) = rest[a..].find("](").map(|b| a + b) else { break };
        // The action may contain JSON with brackets; it ends at the matching ')'.
        let mut depth = 0;
        let mut end = None;
        for (k, c) in rest[b + 2..].char_indices() {
            match c {
                '(' | '{' | '[' => depth += 1,
                ')' if depth == 0 => {
                    end = Some(b + 2 + k);
                    break;
                }
                ')' | '}' | ']' => depth -= 1,
                _ => {}
            }
        }
        let Some(e) = end else { break };
        out.push(Part::Text(rest[..a].to_string()));
        out.push(Part::Link(rest[a + 1..b].to_string(), rest[b + 2..e].to_string()));
        rest = &rest[e + 1..];
    }
    out.push(Part::Text(rest.to_string()));
    out
}
/// One piece of text visible on screen last frame.
#[derive(Clone, Debug)]
pub struct UiText {
    pub text: String,
    pub rect: egui::Rect,
}
/// Every text shape painted this frame, except in `skip` (the search box itself).
pub fn index_screen(ctx: &egui::Context, skip: &[egui::Id]) -> Vec<UiText> {
    let layers: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
    let mut out = vec![];
    fn walk(s: &egui::Shape, clip: egui::Rect, out: &mut Vec<UiText>) {
        match s {
            egui::Shape::Text(t) => {
                let text = t.galley.text().trim().to_string();
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                if (2..=120).contains(&text.chars().count()) && clip.intersects(rect) {
                    out.push(UiText { text, rect: rect.intersect(clip) });
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
            _ => {}
        }
    }
    ctx.graphics(|g| {
        for l in layers {
            if skip.contains(&l.id) {
                continue;
            }
            if let Some(list) = g.get(l) {
                for c in list.all_entries() {
                    walk(&c.shape, c.clip_rect, &mut out);
                }
            }
        }
    });
    // One entry per distinct text (the first, usually the visible one).
    let mut seen = std::collections::HashSet::new();
    out.retain(|t| seen.insert(t.text.to_lowercase()));
    out
}
#[derive(Default)]
pub struct State {
    pub open: bool,
    pub detached: bool,
    pub topic: usize,
    pub search: String,
    /// Highlight: screen rect and when it started.
    pub flash: Option<(egui::Rect, f64)>,
}
impl App {
    /// Briefly highlight a screen area in blue (search results, guide links).
    pub fn flash(&mut self, rect: egui::Rect) {
        self.docs.flash = Some((rect.expand(3.), self.now));
    }
    /// Highlight the first on-screen text matching `needle`.
    pub fn flash_text(&mut self, ctx: &egui::Context, needle: &str) -> bool {
        let n = needle.to_lowercase();
        let hit = index_screen(ctx, &[]).into_iter().find(|t| t.text.to_lowercase().contains(&n));
        match hit {
            Some(t) => {
                self.flash(t.rect);
                true
            }
            None => false,
        }
    }
    pub fn open_topic(&mut self, k: usize) {
        self.docs.open = true;
        self.docs.topic = k;
    }
}
/// Run a guide link. Only built-in editor actions exist here.
pub fn run_link(app: &mut App, ctx: &egui::Context, action: &str) -> Result<(), String> {
    let (kind, arg) = action.split_once(':').ok_or("not a link")?;
    use palette::Cmd;
    match kind {
        "cmd" => {
            let cmd = match arg {
                "palette" => {
                    app.palette.open = true;
                    return Ok(());
                }
                "generate" => Cmd::Generate,
                "fit" => Cmd::Fit,
                "reset" => Cmd::ResetCamera,
                "save" => Cmd::Save,
                "undo" => Cmd::Undo,
                "redo" => Cmd::Redo,
                "png" => Cmd::Png(false),
                "zoomvideo" => Cmd::ZoomVideo,
                "timeline" => Cmd::Timeline,
                "discover" => Cmd::Discover,
                "savebookmark" => Cmd::SaveBookmark,
                "export" => Cmd::Export,
                "sidebar" => Cmd::Sidebar,
                "focus" => Cmd::Focus,
                _ => return Err(format!("unknown command {arg}")),
            };
            app.run(cmd, ctx);
        }
        "section" => {
            let s = inspector::SECTIONS.iter().find(|s| s.id == arg).ok_or("unknown section")?;
            app.run(Cmd::Section(s.id), ctx);
        }
        "panel" => {
            let view = match arg {
                "content" => PanelView::Content,
                "storage" => PanelView::Storage,
                "network" => PanelView::Network,
                "audio" => PanelView::Audio,
                "nodes" => PanelView::Nodes,
                "image" => PanelView::Image,
                "perf" => PanelView::Perf,
                _ => return Err("unknown panel".into()),
            };
            match view {
                PanelView::Nodes => {
                    let i = (0..app.panels.len()).find(|&k| app.panel_view(k) == PanelView::Image).unwrap_or(app.active);
                    app.open_nodes_panel_for(i)?
                }
                PanelView::Image => app.show_panel_view(app.active, PanelView::Image),
                v => app.open_view_panel(v, match v { PanelView::Content => "Content", PanelView::Storage => "Storage", PanelView::Network => "Network", PanelView::Perf => "Performance", _ => "Audio" }),
            }
        }
        "window" => match arg {
            "tasks" => app.tasks_open = true,
            "audio" => app.audio_window = true,
            "netfarm" => app.net_ui.open = true,
            "jobs" => app.render_ui.jobs_open = true,
            _ => return Err("unknown window".into()),
        },
        "tool" => {
            let i = (0..app.panels.len()).find(|&k| app.panel_view(k) == PanelView::Image && app.experiment.views[k].detail.enabled).ok_or("open a Pixel image panel first")?;
            app.panels[i].tools.tool = match arg {
                "dive" => tools::Tool::Dive,
                "point" => tools::Tool::Point,
                "ruler" => tools::Tool::Ruler,
                "orbit" => tools::Tool::Orbit,
                _ => return Err("unknown tool".into()),
            };
            app.active = i;
        }
        "find" => {
            if !app.flash_text(ctx, arg) {
                return Err(format!("“{arg}” is not on screen right now"));
            }
        }
        "set" => {
            // A view patch, validated like any other edit (undo restores the previous view).
            let patch: serde_json::Value = serde_json::from_str(arg).map_err(|e| e.to_string())?;
            if !patch.is_object() {
                return Err("set needs a JSON object".into());
            }
            let i = app.active;
            let mut v = serde_json::to_value(&app.experiment.views[i]).map_err(|e| e.to_string())?;
            control::merge(&mut v, &patch);
            let view: View = serde_json::from_value(v).map_err(|e| e.to_string())?;
            control::validate_view(&view)?;
            app.experiment.views[i] = view;
            app.panels[i].detail.force = true;
        }
        "topic" => {
            let k = topics().iter().position(|t| t.title.eq_ignore_ascii_case(arg)).ok_or("unknown topic")?;
            app.open_topic(k);
        }
        _ => return Err(format!("links cannot do “{kind}”")),
    }
    Ok(())
}
/// The guide window (or its own OS window when popped out), plus the highlight overlay.
pub fn window(app: &mut App, ctx: &egui::Context) {
    // Highlight: a blue box that fades over 1.2 s.
    if let Some((r, t0)) = app.docs.flash {
        let age = (app.now - t0) as f32;
        if age > 1.2 {
            app.docs.flash = None;
        } else {
            let a = (1. - age / 1.2).clamp(0., 1.);
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("flash")));
            p.rect_filled(r, 4., theme::ACCENT.gamma_multiply(0.35 * a));
            p.rect_stroke(r, 4., egui::Stroke::new(2.5, theme::ACCENT.gamma_multiply(a)), egui::StrokeKind::Outside);
            ctx.request_repaint();
        }
    }
    if !app.docs.open {
        return;
    }
    let all = topics();
    let mut open = true;
    let mut link: Option<String> = None;
    let mut toggle = false;
    let detached = app.docs.detached;
    let mut body = |ui: &mut egui::Ui, st: &mut State| {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut st.search).hint_text("Search the guide…").desired_width(220.));
            if ui.small_button(if detached { "⧉ Dock" } else { "⧉ Pop out" }).clicked() {
                toggle = true;
            }
        });
        ui.separator();
        let q = st.search.to_lowercase();
        ui.columns(2, |cols| {
            cols[0].set_max_width(200.);
            egui::ScrollArea::vertical().id_salt("guide-topics").show(&mut cols[0], |ui| {
                for (k, t) in all.iter().enumerate() {
                    let text = format!("{} {} {}", t.title, t.keywords, t.lines.iter().map(|l| plain(l)).collect::<Vec<_>>().join(" ")).to_lowercase();
                    if q.split_whitespace().all(|w| text.contains(w)) && ui.selectable_label(st.topic == k, &t.title).clicked() {
                        st.topic = k;
                    }
                }
            });
            let ui = &mut cols[1];
            if let Some(t) = all.get(st.topic) {
                egui::ScrollArea::vertical().id_salt("guide-body").show(ui, |ui| {
                    ui.heading(&t.title);
                    for line in &t.lines {
                        let (bullet, line) = match line.strip_prefix("- ") {
                            Some(l) => (true, l),
                            None => (false, line.as_str()),
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.;
                            if bullet {
                                ui.label("•  ");
                            }
                            for part in parse(line) {
                                match part {
                                    Part::Text(s) => {
                                        ui.label(s);
                                    }
                                    Part::Link(label, action) => {
                                        if ui.link(egui::RichText::new(label).color(theme::ACCENT)).on_hover_text("Takes you there in the editor").clicked() {
                                            link = Some(action);
                                        }
                                    }
                                }
                            }
                        });
                        ui.add_space(3.);
                    }
                });
            }
        });
    };
    let mut st = std::mem::take(&mut app.docs);
    if detached {
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("guide-native"),
            egui::ViewportBuilder::default().with_title("Guide - Dynamics Laboratory").with_icon(theme::app_icon()).with_inner_size([820., 560.]),
            |ui, _| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    open = false;
                }
                egui::CentralPanel::default().show(ui, |ui| body(ui, &mut st));
            },
        );
    } else {
        egui::Window::new("Guide").id(egui::Id::new("guide")).open(&mut open).default_size([760., 480.]).show(ctx, |ui| body(ui, &mut st));
    }
    app.docs = st;
    if toggle {
        app.docs.detached = !detached;
    }
    if !open {
        app.docs.open = false;
    }
    if let Some(a) = link {
        if let Err(e) = run_link(app, ctx, &a) {
            app.toast_error(e);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guide_parses_and_every_link_is_a_known_action() {
        let all = topics();
        assert!(all.len() >= 15);
        let mut links = 0;
        for t in &all {
            assert!(!t.lines.is_empty(), "{} has no text", t.title);
            for l in &t.lines {
                for p in parse(l) {
                    if let Part::Link(label, action) = p {
                        links += 1;
                        let (kind, arg) = action.split_once(':').unwrap_or_else(|| panic!("{label}: {action}"));
                        assert!(["cmd", "section", "panel", "window", "tool", "find", "set", "topic"].contains(&kind), "{action}");
                        if kind == "set" {
                            assert!(serde_json::from_str::<serde_json::Value>(arg).is_ok(), "{action}");
                        }
                        if kind == "section" {
                            assert!(inspector::SECTIONS.iter().any(|s| s.id == arg), "{action}");
                        }
                    }
                }
            }
        }
        assert!(links > 15);
        assert_eq!(plain("a [b](set:{\"x\":(1)}) c"), "a b c");
        // Links cannot reach files, URLs or programs.
        let mut app = App::default();
        let ctx = egui::Context::default();
        for bad in ["file:C:/x", "url:https://x", "run:calc", "cmd:rm", "set:[1]"] {
            assert!(run_link(&mut app, &ctx, bad).is_err(), "{bad}");
        }
        assert!(run_link(&mut app, &ctx, "set:{\"detail\":{\"palette\":\"Carnival\"}}").is_ok());
        assert_eq!(app.experiment.views[app.active].detail.palette, detail::Palette::Carnival);
    }
}
