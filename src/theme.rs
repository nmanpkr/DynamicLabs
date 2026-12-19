//! Visual language shared by every part of the studio: restrained dark palette, one accent,
//! comfortable spacing and a few reusable widgets (sections, hints, chips).
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, RichText, Stroke, TextStyle};

pub const BG: Color32 = Color32::from_rgb(17, 19, 24);
pub fn app_icon() -> std::sync::Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<std::sync::Arc<egui::IconData>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| std::sync::Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../assets/app-icon.png")).expect("bundled app icon"))).clone()
}
pub const PANEL: Color32 = Color32::from_rgb(23, 26, 32);
pub const RAISED: Color32 = Color32::from_rgb(31, 35, 43);
pub const LINE: Color32 = Color32::from_rgb(46, 51, 62);
pub const TEXT: Color32 = Color32::from_rgb(214, 218, 226);
pub const MUTED: Color32 = Color32::from_rgb(140, 147, 160);
pub const ACCENT: Color32 = Color32::from_rgb(92, 166, 255);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(38, 66, 104);
pub const WARN: Color32 = Color32::from_rgb(232, 182, 84);
pub const ERROR: Color32 = Color32::from_rgb(235, 105, 95);
pub const OK: Color32 = Color32::from_rgb(110, 196, 140);
pub const KEY: Color32 = Color32::from_rgb(236, 178, 72);
/// Panel identity colours, used only for small markers (badges, timeline lanes, chips).
const PANEL_TINTS: [Color32; 8] = [
    Color32::from_rgb(110, 190, 230),
    Color32::from_rgb(200, 150, 235),
    Color32::from_rgb(120, 205, 150),
    Color32::from_rgb(235, 170, 105),
    Color32::from_rgb(235, 120, 150),
    Color32::from_rgb(150, 160, 240),
    Color32::from_rgb(210, 205, 110),
    Color32::from_rgb(110, 210, 205),
];
pub fn tint(i: usize) -> Color32 {
    PANEL_TINTS[i % PANEL_TINTS.len()]
}

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(17., FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(13.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        ),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8., 6.);
    style.spacing.button_padding = egui::vec2(8., 4.);
    style.spacing.interact_size.y = 24.;
    style.spacing.slider_width = 150.;
    style.spacing.combo_width = 150.;
    style.spacing.indent = 14.;
    style.spacing.menu_margin = egui::Margin::same(8);
    style.interaction.tooltip_delay = 0.35;
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(12, 13, 17);
    v.faint_bg_color = RAISED;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1., ACCENT);
    v.window_stroke = Stroke::new(1., LINE);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(5);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1., LINE);
    // Interactive text uses the widget foreground colours, not `override_text_color`.
    v.widgets.noninteractive.fg_stroke = Stroke::new(1., TEXT);
    v.widgets.inactive.fg_stroke = Stroke::new(1., Color32::from_rgb(200, 205, 214));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    v.widgets.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    v.widgets.open.fg_stroke = Stroke::new(1., Color32::WHITE);
    v.widgets.inactive.weak_bg_fill = RAISED;
    // Slider rails, checkbox boxes and handles use `bg_fill`; keep them visible on panels.
    v.widgets.inactive.bg_fill = Color32::from_rgb(56, 63, 77);
    v.widgets.hovered.bg_fill = Color32::from_rgb(74, 84, 102);
    v.widgets.active.bg_fill = ACCENT_DIM;
    v.slider_trailing_fill = true;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(42, 47, 58);
    v.widgets.hovered.bg_stroke = Stroke::new(1., Color32::from_rgb(70, 78, 94));
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    // egui keeps separate dark/light styles and follows the OS theme; the studio has one
    // deliberate palette, so install it for both and pin the dark preference.
    let style = std::sync::Arc::new(style);
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
    ctx.set_theme(egui::ThemePreference::Dark);
}

/// Collapsible inspector section whose open state is remembered in preferences.
/// Returns true when the body was shown.
pub fn section(
    ui: &mut egui::Ui,
    open: &mut bool,
    title: &str,
    badge: Option<(String, Color32)>,
    hint: &str,
    body: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 30.), egui::Sense::click());
    let response = response.on_hover_text(hint);
    if response.clicked() {
        *open = !*open;
    }
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 4., RAISED);
    }
    let chevron = if *open { "⏷" } else { "⏵" };
    painter.text(
        rect.left_center() + egui::vec2(6., 0.),
        egui::Align2::LEFT_CENTER,
        chevron,
        FontId::proportional(9.),
        MUTED,
    );
    painter.text(
        rect.left_center() + egui::vec2(22., 0.),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(14.),
        TEXT,
    );
    if let Some((text, color)) = badge {
        painter.text(
            rect.right_center() - egui::vec2(6., 0.),
            egui::Align2::RIGHT_CENTER,
            text,
            FontId::proportional(11.5),
            color,
        );
    }
    if *open {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 10,
                right: 4,
                top: 2,
                bottom: 8,
            })
            .show(ui, body);
    }
    ui.add(egui::Separator::default().spacing(2.));
    response
}

/// A labelled sub-group heading inside a section.
pub fn subheading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.);
    ui.label(
        RichText::new(text.to_uppercase())
            .size(10.5)
            .color(MUTED)
            .strong(),
    );
}

/// Muted explanatory text that wraps.
pub fn note(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).small().color(MUTED));
}

pub fn warn(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).small().color(WARN));
}

/// Small rounded status chip painted inline.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), FontId::proportional(11.), color);
    let size = galley.size() + egui::vec2(12., 6.);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(9),
        color.gamma_multiply(0.14),
        Stroke::new(1., color.gamma_multiply(0.55)),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.min + egui::vec2(6., 3.), galley, color);
    response
}

/// Button styles, so what a button *does* is visible before clicking (as in Blender/Resolve):
/// - `action`: starts work (render, generate, export, open a tool): filled accent.
/// - `reset`: puts something back to a default or replaces it: ⟲ prefix, warning outline.
/// Plain buttons only ever change the setting next to them; ready-made values live in
/// `presets_menu`s rather than rows of buttons.
pub fn action(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(Color32::WHITE)).fill(ACCENT_DIM).stroke(Stroke::new(1., ACCENT.gamma_multiply(0.6)))
}
pub fn reset(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(format!("⟲ {}", text.into())).stroke(Stroke::new(1., WARN.gamma_multiply(0.5)))
}
/// A "Presets ⏷" menu (instead of a row of look-alike buttons).
pub fn presets_menu<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::Response {
    ui.menu_button("🗐 Presets ⏷", |ui| {
        ui.set_min_width(180.);
        add(ui)
    })
    .response
    .on_hover_text("Ready-made values for this setting")
}
/// Segmented control: returns true when the selection changed.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str, &str)],
) -> bool {
    let mut changed = false;
    let mut buttons = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = 2.;
        for (option, label, hint) in options {
            let selected = *value == *option;
            let text = if selected {
                RichText::new(*label).color(Color32::WHITE)
            } else {
                RichText::new(*label)
            };
            let button = egui::Button::new(text)
                .selected(selected)
                .corner_radius(CornerRadius::same(4));
            if ui.add(button).on_hover_text(*hint).clicked() && !selected {
                *value = *option;
                changed = true;
            }
        }
    };
    // Inside a wrapping row the options wrap with it; a nested row would be cut off instead.
    if ui.layout().main_wrap() {
        buttons(ui);
    } else {
        ui.horizontal(buttons);
    }
    changed
}

/// Grid row helper: label column + widget column with a tooltip on both.
pub fn row<R>(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.label(RichText::new(label).color(MUTED))
        .on_hover_text(hint);
    // The outer column gives the grid the full height of a row that wraps.
    let r = ui.vertical(|ui| ui.horizontal_wrapped(add).inner).inner;
    ui.end_row();
    r
}

/// Characters the interface uses as icons; verified against the bundled fonts by a test.
#[cfg(test)]
pub const ICONS: &str = "±²·¼×Σζπ–—“”…‹›↺−≤⏭⏮⏴⏵⏶⏷⏸⏹⏺◊○★⛶⟲⮨⮩🎞🖊🖼🗁🗑⮋⟳🗐◎🗺♫⊞⏱▣";

#[cfg(test)]
mod tests {
    #[test]
    fn every_icon_glyph_exists_in_bundled_fonts() {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        let missing: String = super::ICONS
            .chars()
            .filter(|c| !ctx.fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(13.), *c)))
            .collect();
        assert!(missing.is_empty(), "icons without glyphs: {missing}");
    }
    use eframe::egui;
}
