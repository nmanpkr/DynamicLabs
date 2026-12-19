//! The inspector: grouped, progressively disclosed controls for the active panel.
//!
//! The groups follow the actual processing pipeline so the relationships are visible:
//! Source (what is computed) → Field mapping (which sample fields become axes/colour) →
//! Dimensions & projection (how many fields form a point, and how extra ones reach XYZ) →
//! Camera & navigation (how the resulting 3-D/2-D points are viewed) → Appearance.
use super::*;
use crate::{nav, prefs::SidebarTab, presets, theme};

pub struct Section {
    pub id: &'static str,
    pub title: &'static str,
    pub keywords: &'static str,
    pub hint: &'static str,
    pub default_open: bool,
}
pub const SECTIONS: [Section; 8] = [
    Section {
        id: "source",
        title: "Source",
        keywords: "equation parameters resolution iterations bounds generate mandelbrot julia mandelbulb zeta orbit logistic lissajous refine resample",
        hint: "What is computed: the equation, its parameters and how densely it is sampled.",
        default_open: true,
    },
    Section {
        id: "quality",
        title: "Quality",
        keywords: "quality resolution samples preview native ultra fine sharp fast antialiasing aa supersample raster point size detail",
        hint: "How sharp the panel is: samples, preview size, antialiasing. Final renders set their own size in Render & export.",
        default_open: true,
    },
    Section {
        id: "mapping",
        title: "Mapping",
        keywords: "axes x y z colour color fields transform scale shift rotate log polar normalize equation node graph pipeline expression formula 1d 2d 3d 4d 5d 6d 7d 8d 9d dimensions projection embedding",
        hint: "How sample fields become displayed X, Y, Z and colour: a simple mapping, or a node pipeline with math, formulas, transforms and dimension shifts.",
        default_open: true,
    },
    Section {
        id: "camera",
        title: "Camera & navigation",
        keywords: "sphere panorama hdri orbit pan free flight fly perspective orthographic fit reset speed sensitivity link autopilot mouse look",
        hint: "How the projected points are viewed. Moving the camera never adds samples.",
        default_open: true,
    },
    Section {
        id: "appearance",
        title: "Appearance",
        keywords: "points dots cloud lines fill surface wireframe colour color background opacity point size axes seams stride look light lighting ambient highlights material fog",
        hint: "Drawing style, colours and sizes. Does not change the mathematics.",
        default_open: false,
    },
    Section {
        id: "dense",
        title: "Pixel image",
        keywords: "pixel deep zoom precision double-double iterations palette autopilot flight span centre center escape time banded",
        hint: "Location, iterations, colouring and quality of the escape-time image (deep zoom).",
        default_open: false,
    },
    Section {
        id: "render",
        title: "Render & export",
        keywords: "png mp4 video export csv svg obj pre-render sequence quality preview resolution final",
        hint: "Final-quality images and video, and data export.",
        default_open: false,
    },
    Section {
        id: "workspace",
        title: "Workspace",
        keywords: "overlay mcp automation preferences ui scale accessibility reduce motion fullscreen",
        hint: "Panel overlay, remote control (MCP) and interface preferences.",
        default_open: false,
    },
];
pub const FIELD_HINTS: [&str; 10] = [
    "Real part of the sample's input (c for Mandelbrot, s for zeta, t for Lissajous)",
    "Imaginary part of the sample's input",
    "Real part of the value where iteration stopped (or the curve's x)",
    "Imaginary part of that value (or the curve's y)",
    "|output| — magnitude where iteration stopped",
    "arg(output) in radians; wraps at ±π, so it can create seams",
    "Iteration index, or escape count for grids",
    "Source parameter (r for logistic, t for Lissajous)",
    "Numeric diagnostic (zeta |N64−N96|, Lissajous third sine)",
    "Third spatial coordinate (Mandelbulb volume)",
];

pub fn field_picker(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    index: &mut usize,
) -> bool {
    let previous = *index;
    egui::ComboBox::from_id_salt(id)
        .selected_text(FIELDS[*index])
        .width(150.)
        .show_ui(ui, |ui| {
            for (k, name) in FIELDS.iter().enumerate() {
                ui.selectable_value(index, k, *name)
                    .on_hover_text(FIELD_HINTS[k]);
            }
        })
        .response
        .on_hover_text(FIELD_HINTS[*index]);
    *index != previous
}

fn matches_filter(s: &Section, filter: &str) -> bool {
    let hay = format!("{} {}", s.title, s.keywords).to_lowercase();
    filter
        .to_lowercase()
        .split_whitespace()
        .all(|w| hay.contains(w))
}

/// The sidebar keeps the width the user gave it: wide rows wrap, or scroll sideways, and
/// never push the panel (and the picture beside it) around.
pub fn sidebar(app: &mut App, ui: &mut egui::Ui) {
    let rect = ui.available_rect_before_wrap();
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    inner.set_clip_rect(rect.expand(4.).intersect(ui.clip_rect()));
    tabs(app, &mut inner);
    ui.advance_cursor_after_rect(rect);
}
fn tabs(app: &mut App, ui: &mut egui::Ui) {
    ui.add_space(6.);
    ui.horizontal(|ui| {
        let mut tab = app.prefs.sidebar_tab;
        theme::segmented(
            ui,
            &mut tab,
            &[
                (
                    SidebarTab::Controls,
                    "Controls",
                    "Settings for the active panel",
                ),
                (
                    SidebarTab::Bookmarks,
                    &format!("★ Bookmarks ({})", app.bookmarks.bookmarks.len()),
                    "Saved views you can return to",
                ),
            ],
        );
        app.prefs.sidebar_tab = tab;
    });
    ui.add_space(4.);
    match app.prefs.sidebar_tab {
        SidebarTab::Bookmarks => bookmarks::tab(app, ui),
        SidebarTab::Controls => controls(app, ui),
    }
}

/// The one choice that decides what most other controls mean: sampled points or a pixel image.
fn display_mode(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    if !dense_applies(&app.experiment.views[i]) {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Show as").color(theme::MUTED));
        let v = &mut app.experiment.views[i];
        let mut on = v.detail.enabled;
        theme::segmented(ui, &mut on, &[
            (false, "Points / surface", "Sampled geometry: dot cloud, surfaces, higher-dimensional projections. Uses Source sampling, Mapping and Appearance."),
            (true, "Pixel image", "Escape-time image recomputed for every view, with deep-zoom precision. Uses the Pixel image section."),
        ]);
        if on != v.detail.enabled {
            v.detail.enabled = on;
            v.visual.pixel_dense = on;
            app.panels[i].detail.force = on;
        }
        let v = &mut app.experiment.views[i];
        if ui.selectable_label(v.visual.sphere.enabled, "◎ Sphere").on_hover_text("View from inside a sphere (2-D panorama of the pixel image)").clicked() {
            v.visual.sphere.enabled = !v.visual.sphere.enabled;
            if v.visual.sphere.enabled {
                v.detail.enabled = true;
                app.panels[i].detail.force = true;
            }
        }
    });
    ui.add_space(2.);
}
fn controls(app: &mut App, ui: &mut egui::Ui) {
    header(app, ui);
    display_mode(app, ui);
    ui.add(
        egui::TextEdit::singleline(&mut app.inspector_filter)
            .hint_text("Filter controls…  (Ctrl+K searches everything)")
            .desired_width(f32::INFINITY),
    );
    ui.add_space(2.);
    let filter = app.inspector_filter.trim().to_string();
    let jump = app.jump.take();
    egui::ScrollArea::both()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let mut shown = 0;
            // One over-wide row must not widen the rows after it.
            let width = ui.available_width();
            let v = &app.experiment.views[app.active];
            let pixels = v.detail.enabled && dense_applies(v);
            // In pixel mode the pixel section comes right after Source, and the point-only
            // sections (mapping, appearance) step aside instead of looking active.
            let order: Vec<&Section> = if pixels {
                ["source", "quality", "appearance", "dense", "camera", "render", "workspace"].iter().filter_map(|id| SECTIONS.iter().find(|s| s.id == *id)).collect()
            } else {
                SECTIONS.iter().filter(|s| s.id != "dense").collect()
            };
            for s in order {
                if !filter.is_empty() && !matches_filter(s, &filter) {
                    continue;
                }
                if s.id == "dense" && !dense_applies(&app.experiment.views[app.active]) {
                    continue;
                }
                shown += 1;
                let mut open = *app.prefs.open(s.id, s.default_open || (pixels && s.id == "dense"));
                if !filter.is_empty() || jump == Some(s.id) {
                    open = true;
                }
                let badge = badge(app, s.id);
                let response = ui.scope(|ui| {
                    ui.set_max_width(width);
                    theme::section(ui, &mut open, s.title, badge, s.hint, |ui| {
                        body(app, ui, s.id)
                    })
                }).inner;
                if jump == Some(s.id) {
                    response.scroll_to_me(Some(egui::Align::TOP));
                }
                if filter.is_empty() {
                    *app.prefs.open(s.id, s.default_open) = open;
                }
            }
            if pixels && filter.is_empty() {
                theme::note(ui, "Mapping and Appearance apply to Points / surface; switch “Show as” above to use them.");
            }
            if shown == 0 {
                theme::note(
                    ui,
                    "No control groups match. Ctrl+K searches actions and bookmarks too.",
                );
            }
        });
}

fn badge(app: &App, id: &str) -> Option<(String, Color32)> {
    let i = app.active;
    let v = &app.experiment.views[i];
    let p = &app.panels[i];
    match id {
        "source" => Some(if p.receiver.is_some() {
            ("computing…".into(), theme::ACCENT)
        } else if p.computed.as_ref() != Some(&v.settings) {
            ("changed — Generate".into(), theme::WARN)
        } else {
            (presets::source_name(v.settings.source).into(), theme::MUTED)
        }),
        "embedding" => Some((
            if v.visual.dimensions > 3 {
                format!("{}D in 3D", v.visual.dimensions)
            } else {
                format!("{}D", v.visual.dimensions)
            },
            theme::MUTED,
        )),
        "camera" => Some((
            format!(
                "{} · {}",
                camera_label(v),
                nav::effective(app.panels[i].nav_mode, v).label()
            ),
            theme::MUTED,
        )),
        "dense" => dense_applies(v).then(|| {
            if v.detail.enabled {
                ("on".into(), theme::OK)
            } else {
                ("off".into(), theme::MUTED)
            }
        }),
        "workspace" => Some(if app.mcp_enabled {
            ("MCP on".into(), theme::OK)
        } else {
            (String::new(), theme::MUTED)
        }),
        _ => None,
    }
}
pub fn dense_applies(v: &View) -> bool {
    matches!(v.settings.source, Source::Mandelbrot | Source::Julia) || crate::sieves::applies(v.settings.source)
        || (v.settings.source == Source::Null && v.transform.graph.nodes.iter().any(|n| n.op == crate::nodes::Op::Iterate))
}
pub fn camera_label(v: &View) -> &'static str {
    if v.visual.sphere.enabled { "Inside sphere" } else if !nav::camera_is_3d(v) {
        "2D plane"
    } else if v.visual.perspective {
        "3D perspective"
    } else {
        "3D orthographic"
    }
}

/// Active-panel selector and a compact summary of the panel's processing pipeline.
fn header(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Editing").color(theme::MUTED));
        ui.label(egui::RichText::new("⏺").color(theme::tint(i)));
        let mut picked = None;
        egui::ComboBox::from_id_salt("active-panel")
            .selected_text(app.panel_name(i))
            .width(120.)
            .show_ui(ui, |ui| {
                for k in 0..app.panel_count() {
                    let label = format!(
                        "{}  {} — {}",
                        k + 1,
                        app.panel_name(k),
                        presets::source_name(app.experiment.views[k].settings.source)
                    );
                    if ui.selectable_label(k == i, label).clicked() {
                        picked = Some(k);
                    }
                }
            })
            .response
            .on_hover_text(
                "Which panel these controls edit (Alt+1…9). Clicking a viewport also selects it.",
            );
        if let Some(k) = picked {
            app.show_in_active_cell(k);
        }
        ui.add(
            egui::TextEdit::singleline(&mut app.experiment.names[i])
                .hint_text(format!("Panel {}", i + 1))
                .desired_width(ui.available_width()),
        )
        .on_hover_text("Panel name (shown in the strip, timeline and renders)");
    });
    let i = app.active;
    let v = &app.experiment.views[i];
    let dense = v.detail.enabled && dense_applies(v);
    let rows: [(&str, String, &'static str); 4] = [
        (
            "Source",
            format!(
                "{} — {}",
                presets::source_name(v.settings.source),
                presets::source_nature(v.settings.source)
            ),
            "source",
        ),
        (
            "Axes",
            if dense {
                "pixels: escape time over the complex plane".into()
            } else {
                format!(
                    "x={}  y={}  z={}",
                    FIELDS[v.transform.axes[0]],
                    FIELDS[v.transform.axes[1]],
                    FIELDS[v.transform.axes[2]]
                )
            },
            "mapping",
        ),
        (
            "Dimensions",
            if dense {
                "2-D image".into()
            } else if v.visual.dimensions > 3 {
                format!(
                    "{}D of derived fields, projected to 3D",
                    v.visual.dimensions
                )
            } else {
                format!("{}D", v.visual.dimensions)
            },
            "mapping",
        ),
        (
            "Camera",
            if v.visual.sphere.enabled { "inside sphere · live fractal zoom".into() } else if dense {
                "image pan / zoom".into()
            } else {
                format!(
                    "{} · {}",
                    camera_label(v),
                    nav::effective(app.panels[i].nav_mode, v).label()
                )
            },
            "camera",
        ),
    ];
    egui::Frame::new()
        .fill(theme::RAISED)
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("pipeline")
                .num_columns(2)
                .spacing([8., 3.])
                .show(ui, |ui| {
                    for (k, (label, value, section)) in rows.iter().enumerate() {
                        ui.label(
                            egui::RichText::new(format!(
                                "{}{label}",
                                if k == 0 { "" } else { "› " }
                            ))
                            .small()
                            .color(theme::MUTED),
                        );
                        if ui
                            .add(
                                egui::Label::new(egui::RichText::new(value).small())
                                    .sense(egui::Sense::click())
                                    .truncate(),
                            )
                            .on_hover_text(format!("{value}\nClick to open these controls"))
                            .clicked()
                        {
                            app.jump = Some(section);
                        }
                        ui.end_row();
                    }
                });
        });
    ui.add_space(4.);
}

fn body(app: &mut App, ui: &mut egui::Ui, id: &str) {
    match id {
        "source" => source(app, ui),
        "quality" => quality(app, ui, app.active),
        "mapping" => pipeline(app, ui),
        "camera" => camera(app, ui),
        "appearance" => {
            appearance(app, ui);
            ui.collapsing("Lighting & material", |ui| lighting(app, ui));
        }

        "dense" => detail_ui::section(app, ui),
        "render" => render(app, ui),
        "workspace" => workspace(app, ui),
        _ => {}
    }
}

fn source(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let busy = app.panels[i].receiver.is_some();
    let mut picked = None;
    {
        let v = &app.experiment.views[i];
        egui::ComboBox::from_id_salt(("source", i))
            .selected_text(presets::source_name(v.settings.source))
            .width(ui.available_width() - 8.)
            .show_ui(ui, |ui| {
                for s in SOURCES {
                    if ui
                        .selectable_label(v.settings.source == s, presets::source_name(s))
                        .on_hover_text(presets::source_blurb(s))
                        .clicked()
                    {
                        picked = Some(s);
                    }
                }
            })
            .response
            .on_hover_text("Changing the source resets mappings to sensible defaults for it and computes new data.");
    }
    if let Some(s) = picked {
        if s != app.experiment.views[i].settings.source {
            presets::switch_source(&mut app.experiment.views[i], s);
            app.launch(i);
        }
    }

    // Presets live in one clearly labelled menu (as in Blender / Houdini preset menus): they
    // replace the whole view, so they should not look like ordinary parameter buttons.
    let mut lace = false;
    let mut koch = false;
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!busy, |ui| {
            ui.menu_button("🗐 Load preset ⏷", |ui| {
                ui.set_min_width(300.);
                let item = |ui: &mut egui::Ui, name: &str, hint: &str| {
                    ui.add(egui::Button::new(egui::RichText::new(name).strong()))
                        .on_hover_text(hint)
                        .clicked()
                };
                ui.label(egui::RichText::new("MANDELBROT VIEWS").small().weak());
                for k in [5, 1, 0, 2, 4, 3] {
                    if item(ui, presets::QUICK_VIEWS[k].0, presets::QUICK_VIEWS[k].1) {
                        app.quick_view_request = Some(k);
                        ui.close();
                    }
                }
                ui.separator();
                ui.label(egui::RichText::new("ART").small().weak());
                if item(ui, "❄ Lace snowflake", "Koch snowflake drawn by the chaos game (7 equal-weight copies) in icy blue: lacy density texture, unlimited zoom into any point") {
                    lace = true;
                    ui.close();
                }
                if item(ui, "Koch snowflake (exact)", "Filled Koch snowflake with exact edges and unlimited zoom") {
                    koch = true;
                    ui.close();
                }
            })
            .response
            .on_hover_text("Ready-made views. Loading one replaces this panel's source, mapping and camera (Ctrl+Z undoes it).");
        });
        ui.label(egui::RichText::new("replaces this panel's view · Ctrl+Z undoes").small().weak());
    });
    if lace {
        presets::lace_snowflake(&mut app.experiment.views[i]);
        app.panels[i].detail.force = true;
        app.toast("Loaded preset: Lace snowflake (Ctrl+Z to undo)");
    }
    if koch {
        presets::switch_source(&mut app.experiment.views[i], Source::KochSnowflake);
        app.launch(i);
        app.toast("Loaded preset: Koch snowflake (Ctrl+Z to undo)");
    }
    let v = &app.experiment.views[i];
    if v.detail.enabled && dense_applies(v) {
        theme::note(ui, "Iterations, location and colours of the image are in Pixel image below.");
        ui.collapsing("Point sampling (used by Points / surface)", |ui| sampling(app, ui, i, busy));
        return;
    }
    sampling(app, ui, i, busy);
}
fn sampling(app: &mut App, ui: &mut egui::Ui, i: usize, busy: bool) {
    let v = &mut app.experiment.views[i];
    theme::subheading(ui, "Parameters");
    let s = v.settings.source;
    egui::Grid::new(("source-params", i)).num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        let st = &mut v.settings;
        match s {
            Source::MandelbrotBifurcation => {
                theme::row(ui,"Parameter grid","Samples per side of the complex parameter plane.",|ui|ui.add(egui::Slider::new(&mut st.resolution,24..=220)));
                theme::row(ui,"Burn-in iterations","Discard these iterations before recording attractor branches.",|ui|ui.add(egui::Slider::new(&mut st.steps,32..=2000)));
                theme::row(ui,"Orbit samples","Late iterates retained for each parameter. Higher resolves more branches.",|ui|ui.add(egui::Slider::new(&mut st.bifurcation_samples,4..=128)));
                bounds(ui,&mut st.bounds,"Re(c) range","Im(c) range");
            }
            Source::SierpinskiTriangle | Source::SierpinskiCarpet | Source::Vicsek | Source::CantorDust | Source::KochSnowflake => {
                theme::row(ui,"Resolution","Samples per axis for point and surface views.",|ui|ui.add(egui::Slider::new(&mut st.resolution,16..=400)));
                theme::row(ui,"Subdivision depth","Finite construction depth.",|ui|ui.add(egui::Slider::new(&mut st.steps,1..=24)));
                bounds(ui,&mut st.bounds,"X range","Y range");
            }
            Source::Mandelbulb => {
                theme::row(ui, "Volume resolution", "Samples per axis of the 3-D volume (24–112). Cost grows with the cube.", |ui| ui.add(egui::Slider::new(&mut st.resolution, 24..=112)));
                theme::row(ui, "Iterations", "Iteration cap for the occupancy test. Higher shows finer bulbs, but voxel spacing still limits detail.", |ui| ui.add(egui::Slider::new(&mut st.steps, 4..=64)));
                theme::row(ui, "Power", "Spherical power n in the White–Nylander map; 8 is the classic bulb.", |ui| ui.add(egui::Slider::new(&mut st.bulb_power, 2..=16)));
                theme::row(ui, "Half-extent", "Half the side length of the sampled cube. Smaller = zoomed-in volume (resample).", |ui| ui.add(egui::Slider::new(&mut st.bulb_extent, 1e-9..=3.).logarithmic(true)));
                theme::row(ui, "Volume centre", "Centre of the sampled cube (x, y, z).", |ui| {
                    for x in &mut st.bulb_center {
                        ui.add(egui::DragValue::new(x).speed(0.01).range(-4. ..=4.));
                    }
                });
            }
            Source::MandelbulbOrbit => {
                theme::row(ui, "Parameter c", "3-D parameter of the orbit (usually picked by double-clicking a Mandelbulb sample).", |ui| {
                    for x in &mut st.bulb_center {
                        ui.add(egui::DragValue::new(x).speed(0.005).range(-4. ..=4.));
                    }
                });
                theme::row(ui, "Power", "Spherical power of the map.", |ui| ui.add(egui::Slider::new(&mut st.bulb_power, 2..=16)));
                theme::row(ui, "Iterations", "Maximum number of iterates; stops early on escape.", |ui| ui.add(egui::Slider::new(&mut st.steps, 1..=2000).logarithmic(true)));
            }
            Source::Mandelbrot | Source::Julia | Source::Zeta => {
                theme::row(ui, "Resolution", "Samples per side of the grid (16–400). 400 = 160,000 samples.", |ui| ui.add(egui::Slider::new(&mut st.resolution, 16..=400)));
                if s != Source::Zeta {
                    theme::row(ui, "Iterations", "Escape-time cap. Points that have not escaped are 'unresolved', not proven members.", |ui| ui.add(egui::Slider::new(&mut st.steps, 1..=2000).logarithmic(true)));
                }
                bounds(ui, &mut st.bounds, "Re range", "Im range");
                if s == Source::Julia {
                    theme::row(ui, "Julia c", "The fixed parameter c of the Julia set (re, im).", |ui| {
                        for x in &mut st.c {
                            ui.add(egui::DragValue::new(x).speed(0.005));
                        }
                    });
                }
            }
            Source::ZetaPath => {
                theme::row(ui, "Samples", "Number of points along the path.", |ui| ui.add(egui::Slider::new(&mut st.resolution, 16..=400)));
                theme::row(ui, "Re s", "Real coordinate of the vertical line (0.5 = critical line).", |ui| ui.add(egui::DragValue::new(&mut st.c[0]).speed(0.01)));
                theme::row(ui, "Im range", "Imaginary extent of the path.", |ui| {
                    ui.add(egui::DragValue::new(&mut st.bounds[2]).speed(0.1));
                    ui.add(egui::DragValue::new(&mut st.bounds[3]).speed(0.1));
                });
            }
            Source::QuadraticOrbit | Source::AdditiveZeta => {
                theme::row(ui, "Parameter c", "Complex parameter (re, im). Double-click a Mandelbrot sample to pick one.", |ui| {
                    for x in &mut st.c {
                        ui.add(egui::DragValue::new(x).speed(0.005));
                    }
                });
                theme::row(ui, "Iterations", "Number of iterates.", |ui| ui.add(egui::Slider::new(&mut st.steps, 1..=2000).logarithmic(true)));
            }
            Source::Lissajous => {
                theme::row(ui, "Resolution", "Curve samples = 12 × resolution.", |ui| ui.add(egui::Slider::new(&mut st.resolution, 16..=400)));
                theme::row(ui, "Frequencies", "x, y and the third (diagnostic) sine frequency.", |ui| {
                    for f in &mut st.frequency {
                        ui.add(egui::DragValue::new(f).speed(0.01));
                    }
                });
                theme::row(ui, "Phase", "Phase offset of the x component.", |ui| ui.add(egui::Slider::new(&mut st.phase, -6.28..=6.28)));
            }
            Source::Null => {
                theme::row(ui, "Resolution", "Grid samples per axis (the generator nodes run once per sample).", |ui| ui.add(egui::Slider::new(&mut st.resolution, 16..=400)));
                bounds(ui, &mut st.bounds, "Re range", "Im range");
            }
            Source::Logistic => {
                theme::row(ui, "Resolution", "Parameter samples = 3 × resolution; 80 iterates are kept for each.", |ui| ui.add(egui::Slider::new(&mut st.resolution, 16..=400)));
                theme::row(ui, "Burn-in", "Iterations discarded before recording.", |ui| ui.add(egui::Slider::new(&mut st.steps, 1..=2000).logarithmic(true)));
                theme::row(ui, "r range", "Range of the growth parameter r (0–4 are used).", |ui| {
                    ui.add(egui::DragValue::new(&mut st.bounds[0]).speed(0.01));
                    ui.add(egui::DragValue::new(&mut st.bounds[1]).speed(0.01));
                });
            }
        }
    });
    if s == Source::MandelbrotBifurcation {
        ui.label("Height = Re(z). Rotate to see the real-axis bifurcation tree.");
        ui.label("Period colours: 1 cyan · 2 gold · 3 violet · 4 coral · 8 pink. Chaotic samples lavender; unresolved periods muted blue.");
    }
    // Generator: edit the Iterate node's settings here too (they drive points and pixels).
    if s == Source::Null {
        generator_controls(app, ui, i);
    }
    let v = &app.experiment.views[i];
    if presets::node_buildable(&v.settings) || v.settings.node_origin.is_some() {
        use presets::GenMode;
        let mut mode = presets::gen_mode(v);
        let before = mode;
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Generate with").color(theme::MUTED));
            theme::segmented(ui, &mut mode, &[
                (GenMode::Builtin, "Built-in", "The source's own native code (fastest)."),
                (GenMode::Simple, "Nodes: simple", "The built-in source as one node (all its sample values as outputs); add nodes after it to map, transform and colour."),
                (GenMode::Advanced, "Nodes: advanced", "The whole fractal as a node program of basic nodes (loops, ifs, maths, integers, arrays, Emit), compiled to bytecode; edit anything. Bit-for-bit the same samples as the built-in source. Slower than built-in for now (see docs/node-generators-roadmap.md)."),
            ]);
        });
        if mode != before && presets::set_gen_mode(&mut app.experiment.views[i], mode) {
            app.launch(i);
            if mode != GenMode::Builtin {
                app.toast("Open the node editor (☰ → Nodes) to see and edit it");
            }
        }
    }
    if s == Source::Lissajous {
        ui.horizontal(|ui| {
            ui.checkbox(&mut app.animate, "Animate phase").on_hover_text("Sweeps the phase continuously, regenerating each step.");
            ui.checkbox(&mut app.animate_loop, "Loop").on_hover_text("Wrap around at the end of the turn and keep going; off stops at the end.");
        });
    }
    let v = &app.experiment.views[i];
    let valid = v.settings.validate();
    if let Err(e) = &valid {
        theme::warn(ui, e.clone());
    }
    let stale = app.panels[i].computed.as_ref() != Some(&v.settings);
    ui.add_space(4.);
    ui.horizontal(|ui| {
        let (text, fill) = if busy {
            ("Computing…".to_string(), theme::RAISED)
        } else if stale {
            ("⟲ Generate".to_string(), theme::ACCENT_DIM)
        } else {
            ("Up to date".to_string(), theme::RAISED)
        };
        let button = egui::Button::new(text).fill(fill).min_size(egui::vec2(120., 28.));
        if ui
            .add_enabled(!busy && valid.is_ok(), button)
            .on_hover_text("Recompute this panel from its source settings (Ctrl+Enter). Camera and appearance changes never need this.")
            .clicked()
        {
            app.launch(i);
        }
        if busy {
            ui.spinner();
        } else {
            theme::note(ui, format!("{} samples", app.panels[i].data.rows.len()));
        }
    });
    if stale && !busy {
        theme::warn(ui, "Showing the previous data until you Generate.");
    }
    // Refinement: resampling, not camera zoom, is what reveals new detail.
    if matches!(s, Source::Mandelbrot | Source::Julia | Source::Mandelbulb) {
        let selected = app.panels[i].selected.is_some();
        ui.add_space(2.);
        if ui
            .add_enabled(selected && !busy && !stale, theme::action("⟳ Resample finer around selected sample"))
            .on_hover_text("Zooming the camera only magnifies existing samples. This recomputes a smaller region at higher resolution around the selected sample. Click a sample in the viewport first.")
            .clicked()
        {
            detail_ui::refine(app, i);
        }
    }
}

fn bounds(ui: &mut egui::Ui, b: &mut [f64; 4], x: &str, y: &str) {
    theme::row(
        ui,
        x,
        "Minimum and maximum of the horizontal input coordinate.",
        |ui| {
            ui.add(egui::DragValue::new(&mut b[0]).speed(0.01));
            ui.add(egui::DragValue::new(&mut b[1]).speed(0.01));
        },
    );
    theme::row(
        ui,
        y,
        "Minimum and maximum of the vertical input coordinate.",
        |ui| {
            ui.add(egui::DragValue::new(&mut b[2]).speed(0.01));
            ui.add(egui::DragValue::new(&mut b[3]).speed(0.01));
        },
    );
}

/// One place for "how fields become the picture": the simple mapping or a node pipeline.
fn pipeline(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let mut nodes_on = app.experiment.views[i].transform.graph.enabled;
    ui.horizontal(|ui| {
        theme::segmented(ui, &mut nodes_on, &[
            (false, "Simple mapping", "Pick a field for each axis, with optional transforms and an N-D projection."),
            (true, "Nodes", "Build the mapping from nodes: math, custom formulas, complex functions, transforms, statistics and dimension shifts."),
        ]);
    });
    if nodes_on != app.experiment.views[i].transform.graph.enabled {
        let source = app.experiment.views[i].settings.source;
        let t = &mut app.experiment.views[i].transform;
        if nodes_on && t.graph.nodes.is_empty() {
            t.graph = nodes::Graph::for_view(t, source);
        }
        t.graph.enabled = nodes_on;
    }
    if nodes_on {
        let g = &app.experiment.views[i].transform.graph;
        match g.validate() {
            Err(e) => theme::warn(ui, e),
            Ok(()) => theme::note(ui, format!("{} nodes, {} links.", g.nodes.len(), g.links.len())),
        }
        ui.add(egui::Label::new(egui::RichText::new(g.describe()).monospace().small()).wrap());
        if ui.add(theme::action("⊞ Open nodes in panel").min_size(egui::vec2(160., 28.))).on_hover_text("Switches this panel to the editor (also: right-click the view). Esc or “Back to view” returns.").clicked() {
            app.open_node_editor(i);
        }
        ui.collapsing("Dimensions (applied after the pipeline)", |ui| embedding(app, ui));
        return;
    }
    mapping(app, ui);
    theme::subheading(ui, "Dimensions");
    embedding(app, ui);
}
fn mapping(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let v = &mut app.experiment.views[i];
    egui::Grid::new(("axes", i))
        .num_columns(2)
        .spacing([8., 6.])
        .show(ui, |ui| {
            for k in 0..3 {
                let label = ["X axis", "Y axis", "Z axis"][k];
                ui.label(egui::RichText::new(label).color(theme::MUTED));
                if field_picker(ui, ("axis", i, k), &mut v.transform.axes[k]) {
                    v.transform.scale[k] = 1.;
                    v.transform.shift[k] = 0.;
                }
                ui.end_row();
            }
            ui.label(egui::RichText::new("Colour").color(theme::MUTED));
            field_picker(ui, ("colour", i), &mut v.transform.color);
            ui.end_row();
        });
    if v.visual.dimensions < 3 {
        theme::note(
            ui,
            format!(
                "Only the first {} axis(es) are used at {}D.",
                v.visual.dimensions, v.visual.dimensions
            ),
        );
    }
    ui.collapsing("Transforms (advanced)", |ui| {
        theme::note(ui, "Order: fields › polar XY › signed log › normalise › scale › XY rotation › shift.");
        ui.checkbox(&mut v.transform.polar, "Cartesian to polar (XY)").on_hover_text("Replace (x, y) by (radius, angle). The angle wraps, so seams can appear.");
        ui.checkbox(&mut v.transform.log, "Signed log1p").on_hover_text("sign(v)·ln(1+|v|): compresses large values, e.g. magnitudes near escape.");
        ui.checkbox(&mut v.transform.normalize, "Normalise each field").on_hover_text("Subtract the dataset mean and divide by its standard deviation. Depends on the current samples.");
        ui.add(egui::Slider::new(&mut v.transform.rotation, -3.14159..=3.14159).text("XY rotation")).on_hover_text("Rotation in the XY plane, in radians.");
        egui::Grid::new(("scale-shift", i)).num_columns(2).show(ui, |ui| {
            theme::row(ui, "Scale", "Per-axis multiplier, e.g. 1/240 to bring an iteration count into [0, 1].", |ui| {
                for x in &mut v.transform.scale {
                    ui.add(egui::DragValue::new(x).speed(0.01));
                }
            });
            theme::row(ui, "Shift", "Per-axis offset added last.", |ui| {
                for x in &mut v.transform.shift {
                    ui.add(egui::DragValue::new(x).speed(0.01));
                }
            });
        });
        ui.collapsing("Equation", |ui| {
            ui.add(egui::Label::new(egui::RichText::new(v.visual.equation(&v.transform)).monospace().small()).wrap());
        });
    });
}

fn embedding(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let (views, panels) = (&mut app.experiment.views, &app.panels);
    let v = &mut views[i];
    if v.detail.enabled && dense_applies(v) {
        theme::note(
            ui,
            "The dense pixel renderer is on; these settings apply to the point/surface view (turn the pixel renderer off to see them).",
        );
    }
    if projection_ui::dimensions(ui, v, &panels[i].data) {
        app.toast("Camera switched to 3D so the Z axis is visible. Choose “2D plane” under Camera to look straight down.");
    }
    let v = &mut app.experiment.views[i];
    let n = v.visual.dimensions;
    theme::note(
        ui,
        match n {
            1 => "1D: only X is used; points lie on a line.",
            2 => "2D: X and Y. The camera shows the plane.",
            3 => "3D: X, Y and Z come straight from the field mapping.",
            _ => {
                "Extra fields (D4…) are combined into XYZ by the projection below. They are derived quantities of the same samples — often correlated — so this is a lossy embedding, not new independent dimensions."
            }
        },
    );
    if n > 3 {
        projection_ui::controls_body(ui, v, &app.panels[i].data);
        if ui.button("Open in a larger window…").clicked() {
            app.projection_window = true;
        }
    }
}

fn camera(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    crate::sphere::controls(ui, &mut app.experiment.views[i].visual.sphere);
    if app.experiment.views[i].visual.sphere.enabled { return; }
    let dense = dense_applies(&app.experiment.views[i]) && app.experiment.views[i].detail.enabled;
    if dense {
        theme::note(
            ui,
            "Dense renderer: drag pans, wheel zooms at the cursor, WASD pans, Q/E zoom. Coordinates and span are under Dense renderer.",
        );
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Cam {
        Flat,
        Ortho,
        Persp,
    }
    let v = &app.experiment.views[i];
    let has_depth = v.visual.dimensions >= 3;
    let mut cam = if !v.three_d || !has_depth {
        Cam::Flat
    } else if v.visual.perspective {
        Cam::Persp
    } else {
        Cam::Ortho
    };
    theme::subheading(ui, "Camera");
    let old = cam;
    ui.add_enabled_ui(has_depth, |ui| {
        theme::segmented(ui, &mut cam, &[
            (Cam::Flat, "2D plane", "Look straight down the Z axis; Z is ignored. With the original Mandelbrot mapping this is exactly the familiar parameter plane."),
            (Cam::Ortho, "3D ortho", "Rotate around the scene without perspective: parallel lines stay parallel; sizes do not change with depth."),
            (Cam::Persp, "3D perspective", "Nearer things look larger. Required for free flight."),
        ]);
    });
    if !has_depth {
        theme::note(
            ui,
            "The data embedding is 1D/2D, so there is no depth to view. Choose 3D or more under Dimensions.",
        );
    }
    if cam != old {
        let (views, panels) = (&mut app.experiment.views, &mut app.panels);
        let v = &mut views[i];
        match cam {
            Cam::Flat => v.three_d = false,
            Cam::Ortho => {
                v.three_d = true;
                v.visual.perspective = false;
                if panels[i].nav_mode == nav::Mode::Fly {
                    panels[i].nav_mode = nav::Mode::Orbit;
                }
                visual::fit(v, &panels[i].data);
            }
            Cam::Persp => {
                v.three_d = true;
                nav::enable_perspective(v, &panels[i].data);
            }
        }
    }
    theme::subheading(ui, "Navigation");
    let mut mode = app.panels[i].nav_mode;
    let effective = nav::effective(mode, &app.experiment.views[i]);
    if theme::segmented(
        ui,
        &mut mode,
        &[
            (
                nav::Mode::Orbit,
                "Orbit",
                "O — drag rotates around the scene; right/middle drag pans; wheel zooms at the cursor.",
            ),
            (
                nav::Mode::Pan,
                "Pan",
                "P — drag slides the view; wheel zooms at the cursor.",
            ),
            (
                nav::Mode::Fly,
                "Free flight",
                "F — fly through the scene: click to capture the mouse, WASD to move, Esc to release.",
            ),
        ],
    ) {
        app.set_nav_mode(i, mode);
    }
    if effective != app.panels[i].nav_mode {
        theme::note(
            ui,
            format!(
                "{} is active because the camera is {}.",
                effective.label(),
                camera_label(&app.experiment.views[i])
            ),
        );
    }
    theme::note(
        ui,
        match nav::effective(app.panels[i].nav_mode, &app.experiment.views[i]) {
            nav::Mode::Orbit => {
                "Drag: orbit · Right/middle drag or Shift-drag: pan · Wheel: zoom at cursor · Home: fit"
            }
            nav::Mode::Pan => "Drag: pan · Wheel: zoom at cursor · Home: fit",
            nav::Mode::Fly => {
                "Click viewport to capture mouse · WASD move · Q/E down/up · Shift ×4, Alt ×¼ · Wheel: speed · Esc releases"
            }
        },
    );
    let nav_settings = &mut app.prefs.nav;
    egui::Grid::new("nav-settings").num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        if app.panels[i].nav_mode == nav::Mode::Fly {
            theme::row(ui, "Flight speed", "Distance per second, relative to the scene's focus distance. The mouse wheel also changes it while flying.", |ui| ui.add(egui::Slider::new(&mut nav_settings.speed, 0.005..=50.).logarithmic(true)));
            theme::row(ui, "Look sensitivity", "How far the view turns per pixel of mouse movement.", |ui| ui.add(egui::Slider::new(&mut nav_settings.look_sensitivity, 0.0002..=0.02).logarithmic(true).custom_formatter(|x, _| format!("{:.2}", x * 1000.))));
            theme::row(ui, "Invert Y", "Moving the mouse up looks down.", |ui| ui.checkbox(&mut nav_settings.invert_y, ""));
        } else {
            theme::row(ui, "Orbit sensitivity", "How far the scene rotates per pixel of drag.", |ui| ui.add(egui::Slider::new(&mut nav_settings.orbit_sensitivity, 0.001..=0.05).logarithmic(true).custom_formatter(|x, _| format!("{:.1}", x * 100.))));
        }
    });
    ui.horizontal(|ui| {
        if ui
            .button("⛶ Fit view")
            .on_hover_text("Frame all samples (Home).")
            .clicked()
        {
            app.run(palette::Cmd::Fit, ui.ctx());
        }
        if ui
            .button("↺ Reset camera")
            .on_hover_text("Default orientation, then fit.")
            .clicked()
        {
            app.run(palette::Cmd::ResetCamera, ui.ctx());
        }
    });
    ui.checkbox(&mut app.experiment.linked, "Link both cameras")
        .on_hover_text("Camera gestures in one panel are copied to the other. Selection then links by row index only — not a mathematical correspondence.");
    ui.checkbox(&mut app.panels[i].detail.orbit_running, "Orbit autopilot")
        .on_hover_text("Slowly rotates the camera around the scene.");
    let (views, panels) = (&mut app.experiment.views, &app.panels);
    let v = &mut views[i];
    ui.collapsing("Exact camera values", |ui| {
        egui::Grid::new(("cam-values", i))
            .num_columns(2)
            .show(ui, |ui| {
                theme::row(ui, "Yaw / pitch", "Camera rotation in radians.", |ui| {
                    ui.add(egui::DragValue::new(&mut v.yaw).speed(0.01));
                    ui.add(egui::DragValue::new(&mut v.pitch).speed(0.01));
                });
                theme::row(
                    ui,
                    "Zoom",
                    "Screen magnification (focal length in perspective).",
                    |ui| {
                        ui.add(
                            egui::DragValue::new(&mut v.zoom)
                                .speed(0.01)
                                .range(1e-5..=1e8),
                        )
                    },
                );
                theme::row(ui, "Pan", "Screen-plane offset.", |ui| {
                    for x in &mut v.pan {
                        ui.add(egui::DragValue::new(x).speed(0.01));
                    }
                });
                if v.visual.perspective {
                    theme::row(
                        ui,
                        "Focus distance",
                        "Distance from the eye to the focus point.",
                        |ui| {
                            ui.add(
                                egui::DragValue::new(&mut v.visual.eye_distance)
                                    .speed(0.02)
                                    .range(1e-9..=1e6),
                            )
                        },
                    );
                    theme::row(
                        ui,
                        "Focus point",
                        "World position the camera looks at.",
                        |ui| {
                            for x in &mut v.visual.fly_target {
                                ui.add(egui::DragValue::new(x).speed(0.01));
                            }
                        },
                    );
                }
            });
        let _ = panels;
    });
    theme::note(
        ui,
        "Camera movement changes the view only. To see finer structure, resample the source (Source › Resample, or the dense renderer).",
    );
}

fn appearance(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let v = &mut app.experiment.views[i];
    let builtin = dense_applies(v);
    let mut pixels = v.visual.pixel_dense || (builtin && v.detail.enabled);
    if ui.checkbox(&mut pixels, "Pixel dense").on_hover_text("Render a pixel image instead of circular dots. Independent 2D pixel-loop programs are sampled again at the visible coordinates when you pan or zoom. Other sources rasterize their existing geometry.").changed() {
        v.visual.pixel_dense = pixels;
        if builtin { v.detail.enabled = pixels; }
    }
    if builtin && v.detail.enabled {
        ui.small("Configure the image in the Pixel image section.");
        return;
    }
    theme::subheading(ui, "Looks");
    ui.horizontal_wrapped(|ui| {
        for (name, hint, f) in presets::LOOKS {
            if ui.button(name).on_hover_text(hint).clicked() {
                f(&mut v.visual);
            }
        }
    });
    theme::subheading(ui, "Geometry");
    if v.visual.pixel_dense {
        ui.small("Pixel-loop maps: fresh samples on zoom. Other geometry: rasterized samples.");
    }
    let grid = matches!(
        v.settings.source,
        Source::Mandelbrot | Source::Julia | Source::Zeta | Source::Mandelbulb
    );
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut v.visual.points, "Points").on_hover_text("Draw each sample as a dot — the dot cloud.");
        ui.checkbox(&mut v.visual.lines, "Lines").on_hover_text("Connect consecutive samples (curves) or grid neighbours.");
        if ui.add_enabled(grid, egui::Checkbox::new(&mut v.visual.fill, "Fill")).on_hover_text("Fill sampled faces (grids and volumes only; curves have no faces). Turning fill off returns to the dot cloud.").on_disabled_hover_text("Curves and orbits have no faces to fill.").changed() && !v.visual.fill {
            v.visual.points = true;
        }
        ui.add_enabled(grid, egui::Checkbox::new(&mut v.visual.wireframe, "Wireframe")).on_hover_text("Draw the sampled grid edges.");
        ui.checkbox(&mut v.visual.axes, "Axes").on_hover_text("Show X/Y/Z axis indicators (red/green/blue).");
    });
    if !(v.visual.points || v.visual.lines || v.visual.fill || v.visual.wireframe) {
        theme::warn(
            ui,
            "Nothing is drawn — enable points, lines, fill or wireframe.",
        );
    }
    theme::subheading(ui, "Colour");
    ui.horizontal(|ui| {
        ui.checkbox(&mut v.visual.field_colors, "Colour from field").on_hover_text("Colour each sample by the field chosen under Field mapping › Colour. Off: a single material colour.");
        if !v.visual.field_colors {
            ui.color_edit_button_srgb(&mut v.visual.surface_color).on_hover_text("Material colour");
        }
    });
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Background").color(theme::MUTED));
        let c = v.visual.background;
        if ui
            .add(egui::Button::new("      ").fill(Color32::from_rgb(c[0], c[1], c[2])))
            .on_hover_text("Open the background colour picker (this panel only).")
            .clicked()
        {
            app.color_picker = Some(i);
        }
    });
    let v = &mut app.experiment.views[i];
    theme::subheading(ui, "Sizes");
    egui::Grid::new(("sizes", i))
        .num_columns(2)
        .spacing([8., 6.])
        .show(ui, |ui| {
            theme::row(ui, "Point radius", "Pixel radius of each dot.", |ui| {
                ui.add(egui::Slider::new(&mut v.visual.point_size, 0.2..=12.))
            });
            theme::row(
                ui,
                "Line width",
                "Pixel width of lines and wireframe.",
                |ui| ui.add(egui::Slider::new(&mut v.visual.line_width, 0.2..=8.)),
            );
            theme::row(
                ui,
                "Opacity",
                "Lower values reveal overlapping structure, but blending is order dependent.",
                |ui| ui.add(egui::Slider::new(&mut v.visual.opacity, 0.05..=1.)),
            );
        });
    theme::subheading(ui, "Depth & final quality");
    egui::Grid::new(("depth-quality", i)).num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        theme::row(ui, "Depth fog", "Fade distant geometry toward the background — helps read depth in dense clouds. 0 = off.", |ui| ui.add(egui::Slider::new(&mut v.visual.fog, 0. ..=1.)));
        theme::row(ui, "Final antialiasing", "Supersampling for final 3-D renders (PNG/MP4). The viewport stays a fast preview.", |ui| {
            for (n, label) in [(1, "Off"), (2, "2×2"), (3, "3×3"), (4, "4×4")] {
                ui.selectable_value(&mut v.visual.final_supersample, n, label);
            }
        });
    });
    ui.collapsing("Mesh details (advanced)", |ui| {
        ui.add(egui::Slider::new(&mut v.visual.mesh_stride, 1..=16).text("Mesh stride")).on_hover_text("Use every n-th grid sample for faces and wireframe. Higher is coarser and faster.");
        ui.checkbox(&mut v.visual.break_seams, "Break seams at escape changes").on_hover_text("Leave holes where escape status changes or iteration counts jump by more than one, instead of stretching faces across them.");
    });
}

pub fn lighting(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let v = &mut app.experiment.views[i];
    if !v.visual.fill {
        theme::note(
            ui,
            "Lighting shades filled surfaces; enable Fill under Appearance to see it.",
        );
    }
    ui.checkbox(&mut v.visual.lighting, "Surface lighting")
        .on_hover_text("Diffuse shading with highlights from smooth vertex normals.");
    egui::Grid::new(("light", i))
        .num_columns(2)
        .spacing([8., 6.])
        .show(ui, |ui| {
            theme::row(
                ui,
                "Ambient",
                "Light that reaches every face, even facing away.",
                |ui| ui.add(egui::Slider::new(&mut v.visual.ambient, 0.05..=1.)),
            );
            theme::row(ui, "Highlights", "Strength of specular highlights.", |ui| {
                ui.add(egui::Slider::new(&mut v.visual.specular, 0. ..=1.))
            });
            theme::row(
                ui,
                "Azimuth",
                "Light direction around the view axis (radians).",
                |ui| {
                    ui.add(egui::Slider::new(
                        &mut v.visual.light_azimuth,
                        -3.14159..=3.14159,
                    ))
                },
            );
            theme::row(
                ui,
                "Elevation",
                "Light height above the horizon (radians).",
                |ui| {
                    ui.add(egui::Slider::new(
                        &mut v.visual.light_elevation,
                        -1.57..=1.57,
                    ))
                },
            );
            theme::row(
                ui,
                "Material",
                "Surface colour when not colouring by field.",
                |ui| ui.color_edit_button_srgb(&mut v.visual.surface_color),
            );
        });
}

fn render(app: &mut App, ui: &mut egui::Ui) {
    theme::note(
        ui,
        format!(
            "The viewport is a preview: a CPU raster {}{}. Renders below are computed at their own full resolution.",
            if app.prefs.preview_limit == 0 { "at the panel's native pixels".to_string() } else { format!("capped at {} px", app.prefs.preview_limit) },
            if app.prefs.adaptive_preview {
                ", reduced further while moving"
            } else {
                ""
            }
        ),
    );
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("🖼 Image (PNG)…")
            .on_hover_text("Render the current frame of a panel or of the whole layout.")
            .clicked()
        {
            app.render_ui
                .open(render_ui::Tab::Image, app.render_target(false));
        }
        if ui
            .button("🎞 Video (MP4)…")
            .on_hover_text("Render a timeline frame range.")
            .clicked()
        {
            app.render_ui.open(
                render_ui::Tab::Video,
                app.render_target(app.experiment.layout.visible().len() > 1),
            );
        }
        if ui
            .button("Sequences…")
            .on_hover_text("Dense stills and zoom flights, or a 3-D orbit, as PNG sequences.")
            .clicked()
        {
            app.render_ui
                .open(render_ui::Tab::Sequence, app.render_target(false));
        }
    });
    if ui.add(theme::action("⮋ Export data (CSV · SVG · OBJ · JSON)")).on_hover_text("Active panel samples, projected coordinates, vector snapshot, mesh and provenance, written to desktop/exports.").clicked() {
        app.run(palette::Cmd::Export, ui.ctx());
    }
    theme::note(ui, "Preview sharpness is in the Quality section.");
}

/// Sample-count presets for a source: (label, samples per axis).
/// The Null source's Iterate node, edited from the sidebar: formula, iterations, escape
/// radius and (Julia wiring) the constant c.
fn generator_controls(app: &mut App, ui: &mut egui::Ui, i: usize) {
    use crate::nodes::Op;
    let v = &mut app.experiment.views[i];
    let g = &mut v.transform.graph;
    let julia = g.nodes.iter().find(|n| n.op == Op::Iterate).is_some_and(|it| g.links.iter().any(|l| l.to == (it.id, 2)) && !g.links.iter().any(|l| l.to == (it.id, 0)));
    let Some(it) = g.nodes.iter_mut().find(|n| n.op == Op::Iterate) else {
        theme::note(ui, "No Iterate node yet: add one in the node editor (Generator → Iterate), or pick a preset below.");
        if ui.button("Build the Mandelbrot generator").clicked() {
            v.transform.graph = presets::generator_graph(Source::Mandelbrot, &v.settings);
            app.launch(i);
        }
        return;
    };
    let mut changed = false;
    theme::subheading(ui, "Generator (Iterate node)");
    egui::Grid::new(("gen", i)).num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        theme::row(ui, "Formula", "z ← f(z, c): z^2 + c, z^3 + c, abs(z)^2 + c (burning ship), sin(z)*c … ';' alternates per step. Same as the formula box in the Iterate node.", |ui| {
            let ok = crate::formula::Program::parse(&it.text).is_ok();
            changed |= ui.add(egui::TextEdit::singleline(&mut it.text).font(egui::TextStyle::Monospace).desired_width(200.).text_color(if ok { theme::TEXT } else { theme::ERROR })).changed();
        });
        theme::row(ui, "Iterations", "Iteration cap (points; pixel images use it unless Auto iterations is on).", |ui| {
            let mut n = it.param(0);
            let speed = n * 0.01 + 1.;
            if ui.add(egui::DragValue::new(&mut n).range(1.0..=1e6).speed(speed)).changed() {
                it.params.resize(2, 4.);
                it.params[0] = n.round();
                changed = true;
            }
        });
        theme::row(ui, "Escape radius", "|z| beyond this counts as escaped.", |ui| {
            let mut b = it.param(1);
            if ui.add(egui::DragValue::new(&mut b).range(2.0..=1e6).speed(0.05)).changed() {
                it.params.resize(2, 4.);
                it.params[1] = b;
                changed = true;
            }
        });
        if julia {
            theme::row(ui, "Julia c", "The constant c (Iterate's c inputs) while the sample is wired into z₀.", |ui| {
                it.defaults.resize(4, 0.);
                changed |= ui.add(egui::DragValue::new(&mut it.defaults[0]).speed(0.002).prefix("re ")).changed();
                changed |= ui.add(egui::DragValue::new(&mut it.defaults[1]).speed(0.002).prefix("im ")).changed();
            });
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Presets").color(theme::MUTED));
        for (name, f) in [("Mandelbrot", "z^2 + c"), ("Cubic", "z^3 + c"), ("Burning ship", "abs(z)^2 + c"), ("Tricorn", "conj(z)^2 + c"), ("Quartic", "z^4 + c")] {
            if ui.small_button(name).clicked() {
                it.text = f.into();
                changed = true;
            }
        }
    });
    if changed {
        app.launch(i);
    }
}
fn sample_presets(s: Source) -> [(&'static str, usize); 4] {
    match s {
        Source::Mandelbulb => [("Draft", 32), ("Fine", 56), ("Ultra", 80), ("Max", 112)],
        Source::MandelbrotBifurcation => [("Draft", 60), ("Fine", 120), ("Ultra", 180), ("Max", 220)],
        _ => [("Draft", 100), ("Fine", 220), ("Ultra", 320), ("Max", 400)],
    }
}
/// Quality for panel `i`, whatever it shows: one place for resolution and sharpness.
pub fn quality(app: &mut App, ui: &mut egui::Ui, i: usize) {
    if app.experiment.views[i].settings.generator.as_ref().is_some_and(|g| crate::program::is_program(g)) {
        use crate::program::Runner;
        let mut runner = app.experiment.views[i].settings.runner;
        egui::ComboBox::from_id_salt(("runner", i)).selected_text(format!("Runner: {}", runner.label())).show_ui(ui, |ui| {
            for r in [Runner::Auto, Runner::Vm, Runner::NativeJit] {
                ui.selectable_value(&mut runner, r, r.label());
            }
        }).response.on_hover_text("Runner for this panel. Auto runs the VM while machine code compiles in the background. VM interprets bytecode. Native JIT waits for compilation before running. Saved with the panel.");
        if runner != app.experiment.views[i].settings.runner {
            app.experiment.views[i].settings.runner = runner;
            app.launch(i);
        }
        if let Some(t) = &app.panels[i].data.run_timing {
            let compile = t.compile_ms.map(|ms| format!("{ms:.3} ms")).unwrap_or_else(|| "background; pending at completion".into());
            ui.label(format!("Last result: {}", t.backend));
            ui.label(format!("Graph compile/cache: {:.3} ms · JIT compile/cache: {compile} · Run: {:.3} ms", t.fir_ms, t.run_ms))
                .on_hover_text("CPU generator timings. Auto compilation overlaps VM execution; Run includes discarded VM work if Auto switches to JIT. Mapping and drawing are excluded. Cached JIT compilation is 0 ms.");
        }
    }
    let v = &app.experiment.views[i];
    if v.detail.enabled && dense_applies(v) {
        detail_ui::preview_quality(app, ui, i);
        return;
    }
    let source = v.settings.source;
    let res = v.settings.resolution;
    let busy = app.panels[i].receiver.is_some();
    let mut pick = None;
    egui::Grid::new(("quality", i)).num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        theme::row(ui, "Samples", "How many points the source computes (per axis). More reveals finer structure; cost grows with the square (cube for volumes). Changing it recomputes.", |ui| {
            for (label, n) in sample_presets(source) {
                if ui.add_enabled(!busy, egui::Button::selectable(res == n, label)).on_hover_text(format!("{n} per axis")).clicked() && res != n {
                    pick = Some(n);
                }
            }
            ui.label(egui::RichText::new(format!("{res}/axis")).small().color(theme::MUTED));
        });
        theme::row(ui, "Raster", "Pixel size of the interactive 3-D image. Native draws at the panel's real screen pixels (sharpest).", |ui| {
            for (n, label) in [(480, "Fast"), (800, "Balanced"), (1400, "Sharp"), (0, "Native")] {
                ui.selectable_value(&mut app.prefs.preview_limit, n, label);
            }
        });
        theme::row(ui, "While moving", "Draw at half resolution while the camera moves, then sharpen.", |ui| ui.checkbox(&mut app.prefs.adaptive_preview, "reduce"));
        let v = &mut app.experiment.views[i];
        theme::row(ui, "Point size", "Size of each sample dot.", |ui| ui.add(egui::Slider::new(&mut v.visual.point_size, 0.3..=8.).logarithmic(true)));
    });
    if let Some(n) = pick {
        let old = app.experiment.views[i].settings.resolution;
        app.experiment.views[i].settings.resolution = n;
        match app.experiment.views[i].settings.validate() {
            Ok(()) => app.launch(i),
            Err(e) => {
                app.experiment.views[i].settings.resolution = old;
                app.toast_error(e);
            }
        }
    }
}
fn workspace(app: &mut App, ui: &mut egui::Ui) {
    ui.add_enabled(
        app.panel_count() > 1,
        egui::Checkbox::new(&mut app.experiment.overlay, "Overlay panel 2 onto panel 1"),
    )
    .on_hover_text("Draws panel 2's projected points (orange) using panel 1's camera.");
    theme::subheading(ui, "Remote control (MCP)");
    ui.horizontal(|ui| {
        theme::chip(ui, if app.mcp_enabled { "⏺ Listening" } else { "○ Off" }, if app.mcp_enabled { theme::OK } else { theme::MUTED });
        ui.checkbox(&mut app.mcp_enabled, "Enable local MCP control").on_hover_text("Lets an MCP client on this computer drive the viewer through a local file queue. No network listener.");
    });
    if !app.mcp_last.is_empty() {
        theme::note(ui, format!("Last command: {}", app.mcp_last));
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button("Copy client configuration").clicked() {
            ui.ctx().copy_text(control::client_config().to_string());
            app.toast("MCP client configuration copied");
        }
        if ui
            .button("Copy launch command")
            .on_hover_text("Saves the setup, then copies a command that reopens it.")
            .clicked()
        {
            app.copy_launch_command(ui.ctx());
        }
    });
    theme::subheading(ui, "Interface");
    egui::Grid::new("interface-prefs")
        .num_columns(2)
        .spacing([8., 6.])
        .show(ui, |ui| {
            theme::row(
                ui,
                "Interface scale",
                "Size of all text and controls.",
                |ui| ui.add(egui::Slider::new(&mut app.prefs.ui_scale, 0.75..=1.75).step_by(0.05)),
            );
            theme::row(
                ui,
                "Reduce motion",
                "Jump instantly to bookmarks instead of animating.",
                |ui| ui.checkbox(&mut app.prefs.reduce_motion, ""),
            );
            theme::row(
                ui,
                "Focus mode",
                "Also switch the window to full screen in focus mode.",
                |ui| ui.checkbox(&mut app.prefs.os_fullscreen_in_focus, "full screen"),
            );
            theme::row(
                ui,
                "Viewport hints",
                "Show navigation hints over the viewport.",
                |ui| ui.checkbox(&mut app.prefs.show_help_overlay, ""),
            );
        });
}
