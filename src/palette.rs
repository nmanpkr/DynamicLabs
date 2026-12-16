//! Command palette (Ctrl+K): type a few letters to find any action, setting group, source,
//! preset or bookmark. Every command is also reachable from menus or the inspector; the palette
//! is the fast path for discovery.
use super::*;
use crate::{nav, theme};

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Generate,
    Fit,
    ResetCamera,
    Nav(nav::Mode),
    /// Grid columns × rows.
    Grid(usize, usize),
    /// Show (and edit) panel N.
    ShowPanel(usize),
    NewPanel(usize),
    DuplicatePanel,
    NodeEditor,
    Discover,
    ClosePanel,
    Maximize,
    Focus,
    Sidebar,
    Timeline,
    Dimensions(usize),
    Toggle(&'static str),
    Preset(usize),
    Look(usize),
    Source(Source),
    Section(&'static str),
    Bookmark(u64),
    SaveBookmark,
    /// Render dialog: image of the active panel (false) or the layout (true).
    Png(bool),
    Video(bool),
    ZoomVideo,
    Save,
    SaveAs,
    Open,
    Undo,
    Redo,
    Key,
    DeleteKey,
    Play,
    Cache,
    Dense,
    Export,
    Help,
    RecoverAutosave,
    /// The built-in guide, at topic N.
    Guide(usize),
    /// Highlight on-screen text N of the search snapshot.
    Flash(usize),
    /// Art preset: 0 lace snowflake, 1 Koch snowflake (exact).
    Art(usize),
}
pub struct Entry {
    pub cmd: Cmd,
    pub title: String,
    pub detail: String,
    pub shortcut: &'static str,
    /// Extra searchable text that is not shown (guide topic bodies).
    pub search: String,
}
fn entry(
    cmd: Cmd,
    title: impl Into<String>,
    detail: impl Into<String>,
    shortcut: &'static str,
) -> Entry {
    Entry {
        cmd,
        title: title.into(),
        detail: detail.into(),
        shortcut,
        search: String::new(),
    }
}
pub fn entries(app: &App) -> Vec<Entry> {
    let panel = app.panel_name(app.active);
    let mut e = vec![
        entry(
            Cmd::Generate,
            "Generate source data",
            format!("Recompute {panel} from its source settings"),
            "Ctrl+Enter",
        ),
        entry(
            Cmd::Fit,
            "Fit view to data",
            "Frame all samples in the active panel",
            "Home",
        ),
        entry(
            Cmd::ResetCamera,
            "Reset camera",
            "Default orientation, then fit",
            "",
        ),
        entry(
            Cmd::Nav(nav::Mode::Orbit),
            "Navigation: Orbit",
            "Drag rotates the camera around the scene",
            "O",
        ),
        entry(
            Cmd::Nav(nav::Mode::Pan),
            "Navigation: Pan",
            "Drag slides the view; wheel zooms at the cursor",
            "P",
        ),
        entry(
            Cmd::Nav(nav::Mode::Fly),
            "Navigation: Free flight",
            "WASD flies relative to the view; click to capture the mouse",
            "F",
        ),
        entry(
            Cmd::DuplicatePanel,
            "New panel: duplicate active",
            "Same view, data and animation",
            "Ctrl+Shift+N",
        ),
        entry(Cmd::NodeEditor, "Open node editor (pipeline)", "Build the mapping from math, formula, transform and dimension nodes", ""),
        entry(Cmd::Discover, "Discover: find minibrots / Julia likeness", "Search the active Mandelbrot panel for miniature copies and Julia-set similarity", ""),
        entry(
            Cmd::ClosePanel,
            "Close active panel",
            "Ctrl+Z restores it",
            "",
        ),
        entry(
            Cmd::Maximize,
            "Maximize / restore active panel",
            "Show one panel over the whole grid",
            "Ctrl+M",
        ),
        entry(
            Cmd::Focus,
            "Focus mode (full-screen viewport)",
            "Hide all controls; Esc or F11 restores them",
            "F11",
        ),
        entry(Cmd::Sidebar, "Show / hide inspector", "", "Ctrl+B"),
        entry(Cmd::Timeline, "Show / hide timeline", "", "Ctrl+T"),
        entry(
            Cmd::SaveBookmark,
            "Bookmark this view",
            "Save a named return point",
            "Ctrl+D",
        ),
        entry(Cmd::Png(false), "Render PNG: active panel", "", "Ctrl+R"),
        entry(
            Cmd::Png(true),
            "Render PNG: layout as arranged",
            "Every visible cell",
            "",
        ),
        entry(
            Cmd::Video(false),
            "Render MP4: timeline (active panel)",
            "Timeline frame range",
            "",
        ),
        entry(
            Cmd::Video(true),
            "Render MP4: timeline (layout)",
            "Timeline frame range, all visible cells",
            "",
        ),
        entry(
            Cmd::ZoomVideo,
            "Render zoom flight video",
            "Dense panel: current view to the autopilot target",
            "",
        ),
        entry(Cmd::Save, "Save Project", "", "Ctrl+S"),
        entry(Cmd::SaveAs, "Save Project As…", "", ""),
        entry(Cmd::Open, "Open Project…", "", "Ctrl+O"),
        entry(Cmd::Undo, "Undo", "", "Ctrl+Z"),
        entry(Cmd::Redo, "Redo", "", "Ctrl+Y"),
        entry(
            Cmd::Key,
            "Set / update keyframe at current frame",
            "Captures every panel",
            "K",
        ),
        entry(
            Cmd::DeleteKey,
            "Delete keyframe at current frame",
            "",
            "Shift+K",
        ),
        entry(Cmd::Play, "Play / pause timeline", "", "Space"),
        entry(
            Cmd::Cache,
            "Cache timeline preview",
            "Low-resolution frames for smooth playback",
            "",
        ),
        entry(
            Cmd::Dense,
            "Toggle dense pixel renderer",
            "Mandelbrot / Julia escape-time image",
            "",
        ),
        entry(
            Cmd::Export,
            "Export active view data (CSV, SVG, OBJ, JSON)",
            "",
            "",
        ),
        entry(
            Cmd::Help,
            "Keyboard shortcuts and navigation help",
            "",
            "F1",
        ),
        entry(
            Cmd::RecoverAutosave,
            "Recover last autosaved session",
            "",
            "",
        ),
    ];
    for (label, cols, rows, hint) in crate::layout::PRESETS {
        e.push(entry(
            Cmd::Grid(cols, rows),
            format!("Layout: {hint}"),
            format!("{cols} × {rows} cells; panels are kept when they do not fit"),
            match label {
                "1" => "Ctrl+1",
                "2" => "Ctrl+2",
                "3" => "Ctrl+3",
                "4" => "Ctrl+4",
                "6" => "Ctrl+6",
                "8" => "Ctrl+8",
                _ => "",
            },
        ));
    }
    for k in 0..app.panel_count() {
        e.push(entry(
            Cmd::ShowPanel(k),
            format!("Show panel {}: {}", k + 1, app.panel_name(k)),
            presets::source_name(app.experiment.views[k].settings.source),
            if k < 9 {
                [
                    "Alt+1", "Alt+2", "Alt+3", "Alt+4", "Alt+5", "Alt+6", "Alt+7", "Alt+8", "Alt+9",
                ][k]
            } else {
                ""
            },
        ));
    }
    for (k, (name, _)) in presets::templates().iter().enumerate() {
        e.push(entry(
            Cmd::NewPanel(k),
            format!("New panel: {name}"),
            "",
            "",
        ));
    }
    for n in 1..=9 {
        e.push(entry(
            Cmd::Dimensions(n),
            format!("Data embedding: {n}D"),
            if n > 3 {
                "Project extra fields into XYZ (a lossy embedding, not new mathematics)"
            } else {
                "Number of mapped fields shown"
            },
            "",
        ));
    }
    for (key, title) in [
        ("points", "Toggle points (dot cloud)"),
        ("lines", "Toggle connecting lines"),
        ("fill", "Toggle filled surfaces"),
        ("wireframe", "Toggle wireframe"),
        ("lighting", "Toggle surface lighting"),
        ("axes", "Toggle axes"),
        ("perspective", "Toggle perspective camera"),
        ("linked", "Toggle linked cameras"),
    ] {
        e.push(entry(Cmd::Toggle(key), title, "", ""));
    }
    for (k, (name, detail)) in presets::QUICK_VIEWS.iter().enumerate() {
        e.push(entry(
            Cmd::Preset(k),
            format!("Quick view: {name}"),
            *detail,
            "",
        ));
    }
    for (k, look) in presets::LOOKS.iter().enumerate() {
        e.push(entry(
            Cmd::Look(k),
            format!("Appearance: {}", look.0),
            look.1,
            "",
        ));
    }
    for s in SOURCES {
        e.push(entry(
            Cmd::Source(s),
            format!("Source: {}", presets::source_name(s)),
            presets::source_blurb(s),
            "",
        ));
    }
    for s in inspector::SECTIONS {
        e.push(entry(
            Cmd::Section(s.id),
            format!("Go to: {}", s.title),
            s.keywords,
            "",
        ));
    }
    for b in &app.bookmarks.bookmarks {
        e.push(entry(
            Cmd::Bookmark(b.id),
            format!("Bookmark: {}", b.name),
            b.summary(),
            "",
        ));
    }
    e
}
/// Case-insensitive match where every query word must appear (as substring) in the title or
/// detail. Title matches rank first; earlier matches rank higher.
pub fn score(query: &str, e: &Entry) -> Option<i32> {
    let title = e.title.to_lowercase();
    let detail = e.detail.to_lowercase();
    let mut total = 0;
    for word in query.to_lowercase().split_whitespace() {
        if let Some(p) = title.find(word) {
            total += 100 - p.min(90) as i32;
        } else if detail.contains(word) {
            total += 10;
        } else if e.search.contains(word) {
            total += 4;
        } else {
            return None;
        }
    }
    Some(total)
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    /// Text on screen when the search opened (search results can highlight it).
    pub screen: Vec<crate::docs_ui::UiText>,
    pub indexed: bool,
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.palette.open {
        return;
    }
    let mut all = entries(app);
    // Guide topics (searching their text too) and anything visible on screen.
    for (k, t) in crate::docs_ui::topics().into_iter().enumerate() {
        let mut e = entry(Cmd::Guide(k), format!("Guide: {}", t.title), "help topic", "");
        e.search = format!("{} {}", t.keywords, t.lines.iter().map(|l| crate::docs_ui::plain(l)).collect::<Vec<_>>().join(" ")).to_lowercase();
        all.push(e);
    }
    all.push(entry(Cmd::Art(0), "Preset: Lace snowflake", "art · icy chaos-game Koch snowflake, replaces this panel's view", ""));
    all.push(entry(Cmd::Art(1), "Preset: Koch snowflake (exact)", "art · filled snowflake with exact edges", ""));
    if !app.palette.query.trim().is_empty() {
        for (k, t) in app.palette.screen.iter().enumerate() {
            all.push(entry(Cmd::Flash(k), t.text.clone(), "on screen · highlight it", ""));
        }
    }
    let mut matches: Vec<(i32, &Entry)> = all
        .iter()
        // Text that is merely on screen ranks below real commands and settings.
        .filter_map(|e| score(&app.palette.query, e).map(|s| (if matches!(e.cmd, Cmd::Flash(_)) { s / 4 } else { s }, e)))
        .collect();
    matches.sort_by(|a, b| b.0.cmp(&a.0));
    matches.truncate(60);
    let count = matches.len();
    let (down, up, enter) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
        )
    });
    if down {
        app.palette.selected = (app.palette.selected + 1).min(count.saturating_sub(1));
    }
    if up {
        app.palette.selected = app.palette.selected.saturating_sub(1);
    }
    let mut run = None;
    if enter {
        run = matches.get(app.palette.selected).map(|m| m.1.cmd.clone());
    }
    let modal = egui::Modal::new(egui::Id::new("command-palette"))
        .area(
            egui::Modal::default_area(egui::Id::new("command-palette"))
                .anchor(egui::Align2::CENTER_TOP, egui::vec2(0., 70.)),
        )
        .show(ctx, |ui| {
            ui.set_width(560.);
            let r = ui.add(
                egui::TextEdit::singleline(&mut app.palette.query)
                    .hint_text("Type a command, setting, bookmark, guide topic or anything on screen…")
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Heading),
            );
            if r.changed() {
                app.palette.selected = 0;
            }
            r.request_focus();
            ui.add_space(4.);
            egui::ScrollArea::vertical()
                .max_height(420.)
                .show(ui, |ui| {
                    for (k, (_, e)) in matches.iter().enumerate() {
                        let selected = k == app.palette.selected;
                        let mut clicked = false;
                        let resp = ui
                            .horizontal(|ui| {
                                ui.set_width(ui.available_width());
                                let rt = egui::RichText::new(&e.title);
                                clicked = ui
                                    .add(
                                        egui::Button::selectable(
                                            selected,
                                            if selected {
                                                rt.color(egui::Color32::WHITE)
                                            } else {
                                                rt
                                            },
                                        )
                                        .frame_when_inactive(false),
                                    )
                                    .clicked();
                                if !e.detail.is_empty() {
                                    ui.label(
                                        egui::RichText::new(&e.detail).small().color(theme::MUTED),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if !e.shortcut.is_empty() {
                                            ui.label(
                                                egui::RichText::new(e.shortcut)
                                                    .small()
                                                    .monospace()
                                                    .color(theme::MUTED),
                                            );
                                        }
                                    },
                                );
                            })
                            .response;
                        if selected && (down || up) {
                            resp.scroll_to_me(None);
                        }
                        if clicked || resp.interact(egui::Sense::click()).clicked() {
                            run = Some(e.cmd.clone());
                        }
                    }
                    if count == 0 {
                        theme::note(
                            ui,
                            "No matches. Try a shorter word, e.g. “light”, “zoom” or “4D”.",
                        );
                    }
                });
            ui.add_space(2.);
            theme::note(ui, "Up/Down to choose · Enter to run · Esc to close");
        });
    if modal.should_close() {
        app.palette.open = false;
    }
    if let Some(cmd) = run {
        app.palette.open = false;
        app.palette.query.clear();
        app.run(cmd, ctx);
    }
    if !app.palette.open {
        app.palette.screen.clear();
        app.palette.indexed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_finds_settings_by_plain_words() {
        let app = App::default();
        let all = entries(&app);
        let best = |q: &str| {
            all.iter()
                .filter_map(|e| score(q, e).map(|s| (s, e)))
                .max_by_key(|x| x.0)
                .map(|x| x.1.cmd.clone())
        };
        assert_eq!(best("free fli"), Some(Cmd::Nav(nav::Mode::Fly)));
        assert_eq!(best("png layout"), Some(Cmd::Png(true)));
        assert_eq!(best("2 × 2"), Some(Cmd::Grid(2, 2)));
        assert_eq!(best("zoom video"), Some(Cmd::ZoomVideo));
        assert_eq!(best("toggle light"), Some(Cmd::Toggle("lighting")));
        assert!(matches!(best("4d"), Some(Cmd::Dimensions(4))));
        assert_eq!(best("zzzz-nothing"), None);
        // Every inspector section is reachable.
        for s in inspector::SECTIONS {
            assert!(all.iter().any(|e| e.cmd == Cmd::Section(s.id)));
        }
    }
}
