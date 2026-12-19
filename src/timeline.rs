use super::*;
use crate::theme;
use serde_json::Value;
use std::io::Write;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
#[derive(Clone, Serialize, Deserialize)]
pub struct Key {
    pub frame: usize,
    /// One view per panel, aligned with Experiment::views.
    pub views: Vec<View>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Timeline {
    pub blend_dimensions: bool,
    pub frame: usize,
    pub end: usize,
    pub fps: usize,
    pub interpolate: bool,
    pub keys: Vec<Key>,
    /// Song driving the modulators (WAV, or anything ffmpeg decodes); muxed into MP4s.
    #[serde(default)]
    pub audio: Option<String>,
    /// Signal → parameter modulators applied on top of the keyframes.
    #[serde(default)]
    pub mods: Vec<crate::audio::Modulator>,
}
/// Longest timeline (20 minutes at 30 fps), enough for a whole song.
pub const MAX_FRAMES: usize = 36_000;
impl Default for Timeline {
    fn default() -> Self {
        Self {
            blend_dimensions: true,
            frame: 0,
            end: 120,
            fps: 30,
            interpolate: true,
            keys: vec![],
            audio: None,
            mods: vec![],
        }
    }
}
impl Timeline {
    pub fn validate(&self) -> Result<(), String> {
        if self.end > MAX_FRAMES
            || self.frame > self.end
            || !(1..=120).contains(&self.fps)
            || self.keys.len() > MAX_FRAMES + 1
            || self.mods.len() > 64
        {
            return Err("Invalid timeline bounds".into());
        }
        let mut seen = std::collections::HashSet::new();
        let panels = self.keys.first().map_or(0, |k| k.views.len());
        for key in &self.keys {
            if key.frame > self.end || !seen.insert(key.frame) {
                return Err("Invalid or duplicate keyframe".into());
            }
            if key.views.is_empty() || key.views.len() != panels {
                return Err("Every keyframe needs one view per panel".into());
            }
            for v in &key.views {
                control::validate_view(v)?;
            }
        }
        Ok(())
    }
    /// Views at `frame`: keyframe interpolation, then the modulators (audio, sine, time).
    pub fn sample(&self, frame: usize, fallback: &[View]) -> Result<Vec<View>, String> {
        let mut views = self.sample_keys(frame, fallback)?;
        for v in &mut views {
            if v.detail.enabled && v.detail.auto_iterations {
                v.detail.iterations = v.detail.iterations.max(auto_iterations(v.detail.log10_span()));
            }
        }
        if self.mods.iter().any(|m| m.enabled) {
            let features = self.audio.as_deref().and_then(|p| crate::audio::features(std::path::Path::new(p), self.fps).ok());
            crate::audio::modulate(&self.mods, features.as_deref(), self.fps, frame, &mut views);
        }
        Ok(views)
    }
    fn sample_keys(&self, frame: usize, fallback: &[View]) -> Result<Vec<View>, String> {
        let before = self
            .keys
            .iter()
            .filter(|k| k.frame <= frame)
            .max_by_key(|k| k.frame);
        let after = self
            .keys
            .iter()
            .filter(|k| k.frame >= frame)
            .min_by_key(|k| k.frame);
        let (a, b) = match (before, after) {
            (None, None) => return Ok(fallback.to_vec()),
            (Some(a), None) | (None, Some(a)) => {
                return Ok(preview_preferences(a.views.clone(), fallback));
            }
            (Some(a), Some(b)) => (a, b),
        };
        if a.frame == b.frame || !self.interpolate {
            return Ok(preview_preferences(a.views.clone(), fallback));
        }
        let t = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
        let mut views = a.views.clone();
        for i in 0..views.len().min(b.views.len()) {
            // Source changes are cuts. Field indices and all integer/enumeration switches are held.
            if a.views[i].settings.source != b.views[i].settings.source {
                continue;
            }
            let mut v = serde_json::to_value(&a.views[i]).unwrap();
            blend(&mut v, &serde_json::to_value(&b.views[i]).unwrap(), t);
            views[i] = serde_json::from_value(v).map_err(|e| e.to_string())?;
            views[i].zoom = (a.views[i].zoom.ln() * (1. - t) + b.views[i].zoom.ln() * t).exp();
            let (la, lb) = (a.views[i].detail.log10_span(), b.views[i].detail.log10_span());
            let l = la * (1. - t) + lb * t;
            views[i].detail.set_log10_span(l);
            views[i].detail.iterations = (a.views[i].detail.iterations as f64 * (1. - t)
                + b.views[i].detail.iterations as f64 * t)
                .round() as usize;
            // Dense centres: when the span changes, move the centre in proportion to the span
            // (like the zoom autopilot) so the destination stays in frame throughout the zoom.
            // A plain linear blend would race ahead while the span shrinks geometrically.
            // The remaining weight (span − b)/(a − b) is formed in log space so it survives
            // spans far below f64's range: rem = 10^(l−la)·(1 − 10^(lb−l))/(1 − 10^(lb−la)).
            let (ca, cb) = (&a.views[i].detail.center, &b.views[i].detail.center);
            for axis in 0..2 {
                views[i].detail.center[axis] = if (la - lb).abs() > 0.0043 {
                    // From the deeper key `near` toward the shallower `far`, by the weight
                    // (span − near)/(far − near) = 10^(l−lf)·(1 − 10^(ln−l))/(1 − 10^(ln−lf)).
                    let (near, far, ln, lf) = if la > lb { (cb, ca, lb, la) } else { (ca, cb, la, lb) };
                    let x = l - lf;
                    let decades = (-x).floor();
                    let m = 10f64.powf(x + decades) * (1. - 10f64.powf(ln - l)) / (1. - 10f64.powf(ln - lf));
                    crate::big::decimal_toward(&near[axis], &far[axis], m, decades as i64, l.min(ln))?
                } else {
                    detail::lerp_decimal(&ca[axis], &cb[axis], t, 10f64.powf(l.min(la).min(lb).max(-300.)))?
                };
            }
            for channel in 0..3 {
                views[i].visual.surface_color[channel] =
                    (a.views[i].visual.surface_color[channel] as f64 * (1. - t)
                        + b.views[i].visual.surface_color[channel] as f64 * t)
                        .round() as u8;
                views[i].visual.background[channel] = (a.views[i].visual.background[channel] as f64
                    * (1. - t)
                    + b.views[i].visual.background[channel] as f64 * t)
                    .round() as u8;
            }
            if self.blend_dimensions && a.views[i].visual.dimensions != b.views[i].visual.dimensions
            {
                views[i].visual.spatial_morph = Some(visual::SpatialMorph {
                    from: visual::SpatialProjection::from_visual(&a.views[i].visual),
                    to: visual::SpatialProjection::from_visual(&b.views[i].visual),
                    weight: t,
                });
                views[i].visual.dimensions = a.views[i]
                    .visual
                    .dimensions
                    .max(b.views[i].visual.dimensions);
            }
        }
        Ok(preview_preferences(views, fallback))
    }
}
/// Iteration floor for keyframed views with "Auto" iterations: 1000 at the whole set, plus 800
/// per decade of zoom. A fixed function of depth (not of the last rendered frame, as in the
/// editor) so timeline renders stay deterministic across sessions and farm machines.
pub fn auto_iterations(log10_span: f64) -> usize {
    (1000. + 800. * (0.5 - log10_span).max(0.)).min(detail::MAX_ITERATIONS as f64) as usize
}
fn preview_preferences(mut views: Vec<View>, fallback: &[View]) -> Vec<View> {
    for (v, prefs) in views.iter_mut().zip(fallback) {
        v.detail.preview_width = prefs.detail.preview_width;
        v.detail.preview_height = prefs.detail.preview_height;
        v.detail.supersample = prefs.detail.supersample;
        v.detail.workers = prefs.detail.workers;
        v.detail.gpu = prefs.detail.gpu;
        v.detail.show_unresolved = prefs.detail.show_unresolved;
        v.visual.final_supersample = prefs.visual.final_supersample;
    }
    views
}
fn blend(a: &mut Value, b: &Value, t: f64) {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in a {
                if let Some(w) = b.get(k) {
                    blend(v, w, t)
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (v, w) in a.iter_mut().zip(b) {
                blend(v, w, t)
            }
        }
        (a @ Value::Number(_), Value::Number(b)) if a.is_f64() && b.is_f64() => {
            *a = Value::from(a.as_f64().unwrap() * (1. - t) + b.as_f64().unwrap() * t);
        }
        _ => {}
    }
}
impl Timeline {
    /// Set or replace the key at `frame` with both views. Transient dimension-blend state is
    /// dropped so the key in memory equals the key saved to disk.
    pub fn set_key(&mut self, frame: usize, views: &[View]) {
        let mut views = views.to_vec();
        for v in &mut views {
            v.visual.spatial_morph = None;
        }
        self.keys.retain(|k| k.frame != frame);
        self.keys.push(Key { frame, views });
        self.keys.sort_by_key(|k| k.frame);
    }
    pub fn previous_key(&self, frame: usize) -> Option<usize> {
        self.keys
            .iter()
            .map(|k| k.frame)
            .filter(|f| *f < frame)
            .max()
    }
    pub fn next_key(&self, frame: usize) -> Option<usize> {
        self.keys
            .iter()
            .map(|k| k.frame)
            .filter(|f| *f > frame)
            .min()
    }
}
/// What the current frame is, for the timeline status display.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FrameState {
    NoKeys,
    Keyed,
    Interpolated,
    /// Views differ from what the timeline produces at this frame (edits not yet keyed).
    Modified,
}
pub fn frame_state(app: &App) -> FrameState {
    let t = &app.experiment.timeline;
    if t.keys.is_empty() {
        return FrameState::NoKeys;
    }
    let sampled = t.sample(t.frame, &app.experiment.views);
    let same = sampled.is_ok_and(|s| view_signature(&s) == view_signature(&app.experiment.views));
    if !same {
        FrameState::Modified
    } else if t.keys.iter().any(|k| k.frame == t.frame) {
        FrameState::Keyed
    } else {
        FrameState::Interpolated
    }
}
fn keyframe_track(app: &mut App, ui: &mut egui::Ui, state: FrameState) {
    let n = app.panel_count();
    let lane_h = if n <= 4 {
        22.
    } else {
        (88. / n as f32).max(11.)
    };
    let lanes_top = 24.;
    let height = lanes_top + lane_h * n as f32 + 16.;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), height),
        egui::Sense::click_and_drag(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 6., theme::BG);
    let left = rect.left() + 64.;
    let right = rect.right() - 14.;
    let width = (right - left).max(1.);
    let end = app.experiment.timeline.end.max(1);
    let xpos = |frame: usize| left + width * frame as f32 / end as f32;
    let frame_at = |x: f32| (((x - left) / width).clamp(0., 1.) * end as f32).round() as usize;
    let ruler = rect.top() + 16.;
    let lanes: Vec<f32> = (0..n)
        .map(|k| rect.top() + lanes_top + lane_h * (k as f32 + 0.5))
        .collect();
    let (band_top, band_bottom) = (
        rect.top() + lanes_top - 2.,
        rect.top() + lanes_top + lane_h * n as f32 + 2.,
    );
    let cache_y = rect.bottom() - 9.;
    // Ruler with ticks every `step` frames and a label every second tick.
    let target_px = 60.;
    let step = [1usize, 2, 5, 10, 20, 50, 100, 200, 500]
        .into_iter()
        .find(|s| width * *s as f32 / end as f32 >= target_px / 2.)
        .unwrap_or(500);
    for f in (0..=end).step_by(step) {
        let x = xpos(f);
        let major = (f / step) % 2 == 0;
        p.line_segment(
            [
                Pos2::new(x, ruler - if major { 6. } else { 3. }),
                Pos2::new(x, rect.bottom() - 14.),
            ],
            egui::Stroke::new(
                1.,
                if major {
                    theme::LINE
                } else {
                    Color32::from_gray(34)
                },
            ),
        );
        if major {
            p.text(
                Pos2::new(x, rect.top() + 2.),
                egui::Align2::CENTER_TOP,
                f.to_string(),
                egui::FontId::monospace(10.),
                theme::MUTED,
            );
        }
    }
    for (row, y) in lanes.iter().enumerate() {
        p.text(
            Pos2::new(rect.left() + 10., *y),
            egui::Align2::LEFT_CENTER,
            "⏺",
            egui::FontId::proportional(10.),
            theme::tint(row),
        );
        let mut name = app.panel_name(row);
        if name.chars().count() > 7 {
            name = name.chars().take(6).collect::<String>() + "…";
        }
        p.text(
            Pos2::new(rect.left() + 22., *y),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(if lane_h < 16. { 10. } else { 12. }),
            theme::TEXT,
        );
        p.line_segment(
            [Pos2::new(left, *y), Pos2::new(right, *y)],
            egui::Stroke::new(1., theme::LINE),
        );
    }
    // Keyed span between first and last key.
    let keys: Vec<usize> = app
        .experiment
        .timeline
        .keys
        .iter()
        .map(|k| k.frame)
        .collect();
    if let (Some(a), Some(b)) = (keys.first(), keys.last()) {
        for y in &lanes {
            p.line_segment(
                [Pos2::new(xpos(*a), *y), Pos2::new(xpos(*b), *y)],
                egui::Stroke::new(3., theme::KEY.gamma_multiply(0.25)),
            );
        }
    }
    // Cache lane: which frames have a valid preview image.
    p.text(
        Pos2::new(rect.left() + 10., cache_y),
        egui::Align2::LEFT_CENTER,
        "cache",
        egui::FontId::proportional(10.),
        theme::MUTED,
    );
    let cell = (width / (end + 1) as f32).max(1.);
    for f in app
        .timeline_runtime
        .cache_frames
        .keys()
        .chain(app.timeline_runtime.disk_index.keys())
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
    {
        let x = xpos(f);
        p.rect_filled(
            egui::Rect::from_center_size(Pos2::new(x, cache_y), egui::vec2(cell, 4.)),
            0.,
            theme::ACCENT.gamma_multiply(0.7),
        );
    }
    // MP4 render progress.
    if app.timeline_runtime.rx.is_some() {
        let r = &app.timeline_runtime;
        let done = r.first + r.progress.load(Ordering::Relaxed);
        let band = egui::Rect::from_min_max(
            Pos2::new(xpos(r.first), band_top),
            Pos2::new(xpos(done.min(r.last)), band_bottom),
        );
        p.rect_filled(band, 2., theme::OK.gamma_multiply(0.12));
        p.rect_stroke(
            egui::Rect::from_min_max(
                Pos2::new(xpos(r.first), band_top),
                Pos2::new(xpos(r.last), band_bottom),
            ),
            2.,
            egui::Stroke::new(1., theme::OK.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
    }
    let hover = response.hover_pos();
    let mut hit = None;
    let current = app.experiment.timeline.frame;
    for key in &app.experiment.timeline.keys {
        let x = xpos(key.frame);
        for (row, y) in lanes.iter().enumerate() {
            let hovered =
                hover.is_some_and(|pos| (pos.x - x).abs() < 8. && (pos.y - y).abs() < lane_h / 2.);
            if hovered {
                hit = Some(key.frame);
            }
            let at_playhead = key.frame == current;
            let dragging = app.timeline_runtime.dragging_key == Some(key.frame);
            let r = (if at_playhead || hovered || dragging {
                7.
            } else {
                6.
            } as f32)
                .min(lane_h / 2. - 1.);
            let fill = if dragging {
                Color32::WHITE
            } else if at_playhead {
                theme::KEY
            } else {
                theme::KEY.gamma_multiply(0.8)
            };
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(x, y - r),
                    Pos2::new(x + r, *y),
                    Pos2::new(x, y + r),
                    Pos2::new(x - r, *y),
                ],
                fill,
                if at_playhead {
                    egui::Stroke::new(1.5, Color32::WHITE)
                } else {
                    egui::Stroke::new(1., theme::BG)
                },
            ));
            let dims = key.views.get(row).map_or(0, |v| v.visual.dimensions);
            if width / keys.len().max(1) as f32 > 34. && lane_h >= 16. {
                p.text(
                    Pos2::new(x + 9., y - 7.),
                    egui::Align2::LEFT_CENTER,
                    format!("{dims}D"),
                    egui::FontId::monospace(9.5),
                    theme::MUTED,
                );
            }
        }
    }
    if keys.is_empty() {
        p.text(
            Pos2::new(left + width / 2., (band_top + band_bottom) / 2.),
            egui::Align2::CENTER_CENTER,
            if width > 620. { "No keyframes yet — set up the view, press ◊ Set key (K), move the playhead, change the view, key again" } else { "No keyframes yet — press ◊ Set key (K)" },
            egui::FontId::proportional(12.),
            theme::MUTED,
        );
    }
    // Playhead.
    let play = xpos(current);
    let color = match state {
        FrameState::Modified => theme::WARN,
        _ => theme::ACCENT,
    };
    p.line_segment(
        [Pos2::new(play, ruler), Pos2::new(play, rect.bottom() - 14.)],
        egui::Stroke::new(2., color),
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(play - 5., ruler - 6.),
            Pos2::new(play + 5., ruler - 6.),
            Pos2::new(play, ruler),
        ],
        color,
        egui::Stroke::NONE,
    ));
    if let Some(frame) = hit {
        if let Some(k) = app
            .experiment
            .timeline
            .keys
            .iter()
            .find(|k| k.frame == frame)
        {
            let lines: Vec<String> = k
                .views
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    format!(
                        "{}: {} {}D",
                        app.panel_name(i),
                        presets::source_name(v.settings.source),
                        v.visual.dimensions
                    )
                })
                .collect();
            response.clone().on_hover_text(format!(
                "Keyframe {frame}\n{}\nClick to jump · drag to retime (all panels together)",
                lines.join("\n")
            ));
        }
    } else if let Some(pos) = hover {
        response.clone().on_hover_text(format!(
            "Frame {} — click or drag to scrub",
            frame_at(pos.x)
        ));
    }
    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin());
        app.timeline_runtime.dragging_key = origin.and_then(|pos| {
            app.experiment
                .timeline
                .keys
                .iter()
                .find(|k| {
                    (xpos(k.frame) - pos.x).abs() < 8. && pos.y > band_top && pos.y < band_bottom
                })
                .map(|k| k.frame)
        });
    }
    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            app.timeline_runtime.playing = false;
            apply(app, hit.unwrap_or_else(|| frame_at(pos.x)));
        }
    }
    if response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let target = frame_at(pos.x);
            app.timeline_runtime.playing = false;
            if let Some(old) = app.timeline_runtime.dragging_key {
                if old != target
                    && !app
                        .experiment
                        .timeline
                        .keys
                        .iter()
                        .any(|k| k.frame == target)
                {
                    if let Some(k) = app
                        .experiment
                        .timeline
                        .keys
                        .iter_mut()
                        .find(|k| k.frame == old)
                    {
                        k.frame = target;
                    }
                    app.experiment.timeline.keys.sort_by_key(|k| k.frame);
                    app.timeline_runtime.dragging_key = Some(target);
                }
                apply(app, app.timeline_runtime.dragging_key.unwrap_or(target));
            } else {
                apply(app, target);
            }
        }
    }
    if response.drag_stopped() {
        app.timeline_runtime.dragging_key = None;
    }
}
impl App {
    pub fn timeline_key(&mut self) {
        let frame = self.experiment.timeline.frame;
        let views = self.experiment.views.clone();
        self.experiment.timeline.set_key(frame, &views);
        self.toast(format!(
            "Keyframe set at frame {frame} (all {} panels)",
            views.len()
        ));
    }
    pub fn timeline_delete_key(&mut self) {
        let f = self.experiment.timeline.frame;
        let before = self.experiment.timeline.keys.len();
        self.experiment.timeline.keys.retain(|k| k.frame != f);
        if self.experiment.timeline.keys.len() < before {
            self.toast(format!("Deleted keyframe {f}"));
        }
    }
    pub fn timeline_step(&mut self, by: i64) {
        let t = &self.experiment.timeline;
        let f = (t.frame as i64 + by).clamp(0, t.end as i64) as usize;
        self.timeline_runtime.playing = false;
        apply(self, f);
    }
    pub fn timeline_jump_key(&mut self, forward: bool) {
        let t = &self.experiment.timeline;
        let target = if forward {
            t.next_key(t.frame)
        } else {
            t.previous_key(t.frame)
        };
        if let Some(f) = target {
            self.timeline_runtime.playing = false;
            apply(self, f);
        }
    }
    pub fn timeline_toggle_play(&mut self) {
        if !self.timeline_runtime.playing
            && self.experiment.timeline.frame >= self.experiment.timeline.end
        {
            apply(self, 0);
        }
        self.timeline_runtime.playing = !self.timeline_runtime.playing;
    }
}
pub fn panel(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    poll_cache(app, &ctx);
    for i in 0..app.panel_count() {
        if app.panels[i].timeline_pending {
            if app.panels[i].receiver.is_none() {
                if app.panels[i].computed.as_ref() == Some(&app.experiment.views[i].settings) {
                    app.panels[i].timeline_pending = false;
                } else {
                    app.launch(i);
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
    if let Some(rx) = &app.timeline_runtime.rx {
        match rx.try_recv() {
            Ok(result) => {
                let ok = result.is_ok();
                app.timeline_runtime.status = result.unwrap_or_else(|e| e);
                app.timeline_runtime.rx = None;
                let s = app.timeline_runtime.status.clone();
                if ok { app.toast(s) } else { app.toast_error(s) }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                app.timeline_runtime.status = "Render worker disconnected".into();
                app.timeline_runtime.rx = None;
            }
            _ => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }
    if app.timeline_runtime.playing {
        app.timeline_runtime.elapsed += ctx.input(|i| i.stable_dt).min(0.2);
        if app.timeline_runtime.elapsed >= 1. / app.experiment.timeline.fps as f32
            && app.panels.iter().all(|p| p.receiver.is_none())
            && !(app
                .timeline_runtime
                .disk_index
                .contains_key(&app.experiment.timeline.frame)
                && !app
                    .timeline_runtime
                    .cache_frames
                    .contains_key(&app.experiment.timeline.frame))
        {
            app.timeline_runtime.elapsed = 0.;
            let f = app.experiment.timeline.frame;
            if f >= app.experiment.timeline.end {
                app.timeline_runtime.playing = false;
            } else {
                apply(app, f + 1);
            }
        }
        ctx.request_repaint();
    }
    if app.focus {
        return;
    }
    let state = frame_state(app);
    let mut open = app.prefs.timeline_open;
    egui::Panel::bottom("timeline")
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .inner_margin(egui::Margin::symmetric(10, 6)),
        )
        .show(ui, |ui| {
            transport(app, ui, state, &mut open);
            if open {
                ui.add_space(4.);
                keyframe_track(app, ui, state);
            }
        });
    app.prefs.timeline_open = open;
}
fn transport(app: &mut App, ui: &mut egui::Ui, state: FrameState, open: &mut bool) {
    // Wraps onto a second row when the window is too narrow for every control.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        if ui.add(egui::Button::new(if *open { "⏷" } else { "⏶" }).frame_when_inactive(false)).on_hover_text("Show / hide the keyframe track (Ctrl+T)").clicked() {
            *open = !*open;
        }
        ui.label(egui::RichText::new("Timeline").strong());
        ui.add_space(6.);
        let t = &app.experiment.timeline;
        let has_prev = t.previous_key(t.frame).is_some();
        let has_next = t.next_key(t.frame).is_some();
        if ui.add_enabled(has_prev, egui::Button::new("⏮")).on_hover_text("Previous keyframe ( [ )").clicked() {
            app.timeline_jump_key(false);
        }
        let step = app.timeline_runtime.step.max(1) as i64;
        if ui.button("‹").on_hover_text(format!("Back {step} frame(s) ( , )")).clicked() {
            app.timeline_step(-step);
        }
        let playing = app.timeline_runtime.playing;
        if ui.add(egui::Button::new(if playing { "⏸" } else { "⏵" }).min_size(egui::vec2(32., 24.))).on_hover_text("Play / pause (Space)").clicked() {
            app.timeline_toggle_play();
        }
        if ui.button("›").on_hover_text(format!("Forward {step} frame(s) ( . )")).clicked() {
            app.timeline_step(step);
        }
        if ui.add_enabled(has_next, egui::Button::new("⏭")).on_hover_text("Next keyframe ( ] )").clicked() {
            app.timeline_jump_key(true);
        }
        ui.separator();
        let mut f = app.experiment.timeline.frame;
        let end = app.experiment.timeline.end;
        ui.label(egui::RichText::new("Frame").color(theme::MUTED));
        if ui.add(egui::DragValue::new(&mut f).range(0..=end)).on_hover_text("Current frame").changed() {
            app.timeline_runtime.playing = false;
            apply(app, f);
        }
        ui.label(egui::RichText::new("of").color(theme::MUTED));
        let previous = app.experiment.timeline.end;
        let min_end = app.experiment.timeline.keys.iter().map(|k| k.frame).max().unwrap_or(1).max(1);
        if ui.add(egui::DragValue::new(&mut app.experiment.timeline.end).range(min_end..=MAX_FRAMES)).on_hover_text("Last frame (cannot be before the last keyframe)").changed() {
            if app.experiment.timeline.frame > app.experiment.timeline.end {
                let e = app.experiment.timeline.end;
                apply(app, e);
            }
            if previous != app.experiment.timeline.end {
                app.timeline_runtime.last = app.experiment.timeline.end;
            }
        }
        ui.add(egui::DragValue::new(&mut app.experiment.timeline.fps).range(1..=120).suffix(" fps")).on_hover_text("Playback and video frame rate");
        let n_mods = app.experiment.timeline.mods.iter().filter(|m| m.enabled).count();
        if ui.selectable_label(app.audio_window, if n_mods > 0 { format!("♫ {n_mods}") } else { "♫".into() }).on_hover_text("Audio & modulators: drive zoom, colour, light or Julia c from a song's bass/mid/treble/beat, a sine or time").clicked() {
            app.audio_window = !app.audio_window;
        }
        ui.label(egui::RichText::new("step").color(theme::MUTED));
        ui.add(egui::DragValue::new(&mut app.timeline_runtime.step).range(1..=120)).on_hover_text("Frames moved by ⏴ ⏵ and the , . keys — handy for 'key, step forward, change, key'.");
        ui.separator();
        let keyed = matches!(state, FrameState::Keyed);
        let (label, fill) = match state {
            FrameState::Modified if app.experiment.timeline.keys.iter().any(|k| k.frame == app.experiment.timeline.frame) => ("◊ Update key", theme::ACCENT_DIM),
            FrameState::Modified => ("◊ Set key", theme::ACCENT_DIM),
            FrameState::Keyed => ("◊ Keyed", theme::RAISED),
            _ => ("◊ Set key", theme::RAISED),
        };
        if ui.add(egui::Button::new(label).fill(fill)).on_hover_text("Store both panels' complete views at this frame (K). Edits do not change a key until you set it again.").clicked() {
            app.timeline_key();
        }
        if ui.add_enabled(keyed || app.experiment.timeline.keys.iter().any(|k| k.frame == app.experiment.timeline.frame), egui::Button::new("Delete key")).on_hover_text("Remove the keyframe at this frame (Shift+K)").clicked() {
            app.timeline_delete_key();
        }
        ui.separator();
        if ui.checkbox(&mut app.experiment.timeline.interpolate, "Interpolate").on_hover_text("Blend numeric settings between keys (camera, transforms, lighting; zoom and span logarithmically). Off: hold the previous key.").changed() {
            let f = app.experiment.timeline.frame;
            apply(app, f);
        }
        if ui.checkbox(&mut app.experiment.timeline.blend_dimensions, "Blend dimensions").on_hover_text("When the embedding dimension changes between keys, morph the projected positions. Off: cut at the next key.").changed() {
            let f = app.experiment.timeline.frame;
            apply(app, f);
        }
        ui.separator();
        let building = app.timeline_runtime.cache_rx.is_some();
        ui.label("Cache RAM MiB");if ui.add(egui::DragValue::new(&mut app.timeline_runtime.cache_budget_mib).range(64..=4096)).on_hover_text("RAM working set. Disk frames load and evict as needed without reducing image quality.").changed(){app.prefs.cache.ram_mib=app.timeline_runtime.cache_budget_mib;}
        let n = app.experiment.timeline.end + 1;
        let cached = available_frames(&app.timeline_runtime);
        let label = if building { format!("⏹ Cancel caching ({cached}/{n})") } else { "Cache preview".into() };
        if ui.add_enabled(building || app.experiment.timeline.keys.len() >= 2, egui::Button::new(label))
            .on_hover_text(if building { "Stop caching. Frames already cached are kept and play back at full quality." } else { "Cache frames at the selected panel preview width and antialiasing. No automatic quality reduction. Editing keys or preview quality invalidates the cache. Click again while caching to cancel." })
            .on_disabled_hover_text("Needs two or more keyframes")
            .clicked()
        {
            if building {
                cancel_cache(&mut app.timeline_runtime);
                let kept = available_frames(&app.timeline_runtime);
                app.timeline_runtime.cache_status = format!("Caching cancelled — {kept} of {n} frames kept");
                app.toast(format!("Caching cancelled ({kept}/{n} frames kept)"));
            } else if let Err(e) = start_cache(app) {
                app.toast_error(e);
            }
        }
        if cached > 0 && ui.small_button("Clear").on_hover_text("Release cached preview frames").clicked() {
            cancel_cache(&mut app.timeline_runtime);
            app.timeline_runtime.cache_frames.clear();
            app.timeline_runtime.cache_status="RAM released; disk frames retained (File → Settings for disk cleanup)".into();
        }
        if cached > 0 || building {
            ui.label(egui::RichText::new(format!("{cached}/{n}")).small().color(theme::MUTED));
            ui.label(egui::RichText::new(&app.timeline_runtime.cache_status).small().color(theme::MUTED));
        }
        {
            let (text, color) = match state {
                FrameState::NoKeys => ("no keyframes".to_string(), theme::MUTED),
                FrameState::Keyed => (format!("frame {} · keyframe", app.experiment.timeline.frame), theme::KEY),
                FrameState::Interpolated => (format!("frame {} · interpolated", app.experiment.timeline.frame), theme::MUTED),
                FrameState::Modified => (format!("frame {} · edited, not keyed", app.experiment.timeline.frame), theme::WARN),
            };
            theme::chip(ui, &text, color).on_hover_text(match state {
                FrameState::Modified => "The views differ from what the timeline produces at this frame. Press K to key them, or scrub to discard.",
                FrameState::Interpolated => "Views come from blending the surrounding keyframes.",
                FrameState::Keyed => "This frame is a keyframe.",
                FrameState::NoKeys => "Set a key to start an animation.",
            });
        }
    });
}

/// Shared slot for a small copy of the latest rendered frame (shown in the Jobs window).
pub type Preview = Arc<std::sync::Mutex<Option<egui::ColorImage>>>;
pub struct Runtime {
    pub preview: Preview,
    pub started: Option<std::time::Instant>,
    pub disk_index: std::collections::BTreeMap<usize, crate::disk_cache::Entry>,
    pub disk_lifecycle: Option<crate::disk_cache::Lifecycle>,
    pub retired_lifecycles: Vec<crate::disk_cache::Lifecycle>,
    pub cache_jobs: Vec<std::thread::JoinHandle<()>>,
    pub load_rx: Option<mpsc::Receiver<(usize, Result<Vec<egui::ColorImage>, String>)>>,
    pub load_cancel: Arc<AtomicBool>,
    pub load_frames: Vec<usize>,
    pub auto_signature: String,
    pub auto_changed: f64,
    pub auto_done: String,
    pub cache_budget_mib: usize,
    pub cache_rx: Option<
        mpsc::Receiver<
            Result<
                (
                    usize,
                    String,
                    Vec<egui::ColorImage>,
                    Option<crate::disk_cache::Entry>,
                ),
                String,
            >,
        >,
    >,
    pub cache_status: String,
    pub cache_cancel: Arc<AtomicBool>,
    /// Preview images per frame: (view signature, one image per panel).
    pub cache_frames: std::collections::BTreeMap<usize, (String, Vec<egui::ColorImage>)>,
    pub cache_stamp: String,
    pub dragging_key: Option<usize>,
    pub playing: bool,
    pub elapsed: f32,
    /// Frames moved by the step buttons / , . keys.
    pub step: usize,
    pub video_path: String,
    pub size: [usize; 2],
    pub first: usize,
    pub last: usize,
    pub checkpoint: Option<PathBuf>,
    pub pause: Arc<AtomicBool>,
    pub rx: Option<mpsc::Receiver<Result<String, String>>>,
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<AtomicUsize>,
    pub status: String,
}
impl Default for Runtime {
    fn default() -> Self {
        Self {
            preview: Default::default(),
            started: None,
            disk_index: Default::default(),
            disk_lifecycle: None,
            retired_lifecycles: vec![],
            cache_jobs: vec![],
            load_rx: None,
            load_cancel: Arc::new(AtomicBool::new(false)),
            load_frames: vec![],
            auto_signature: String::new(),
            auto_changed: 0.,
            auto_done: String::new(),
            cache_budget_mib: 1024,
            cache_rx: None,
            cache_status: String::new(),
            cache_cancel: Arc::new(AtomicBool::new(false)),
            cache_frames: Default::default(),
            cache_stamp: String::new(),
            dragging_key: None,
            playing: false,
            elapsed: 0.,
            step: 1,
            video_path: root().join("timeline.mp4").display().to_string(),
            size: [640, 480],
            first: 0,
            last: 120,
            checkpoint: None,
            pause: Arc::new(AtomicBool::new(false)),
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(AtomicUsize::new(0)),
            status: String::new(),
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cache_cancel.store(true, Ordering::Relaxed);
        self.load_cancel.store(true, Ordering::Relaxed);
        self.cache_rx = None;
        self.load_rx = None;
        for job in self.cache_jobs.drain(..) {
            let _ = job.join();
        }
        for old in &self.retired_lifecycles {
            old.close_temporary();
        }
        if let Some(lifecycle) = &self.disk_lifecycle {
            lifecycle.close();
        }
    }
}
pub fn apply(app: &mut App, frame: usize) {
    match app.experiment.timeline.sample(frame, &app.experiment.views) {
        Ok(views) => {
            if let Err(e) = views.iter().try_for_each(control::validate_view) {
                app.message = e;
                return;
            }
            app.experiment.views = views;
            // Sampling the timeline is navigation in time, not an edit: do not record undo steps.
            app.history.rebase = true;
            app.transition = None;
            let cached = app
                .timeline_runtime
                .cache_frames
                .get(&frame)
                .is_some_and(|(key, _)| *key == view_signature(&app.experiment.views))
                || app
                    .timeline_runtime
                    .disk_index
                    .get(&frame)
                    .is_some_and(|e| e.signature == view_signature(&app.experiment.views));
            app.experiment.timeline.frame = frame;
            for i in 0..app.panel_count().min(app.panels.len()) {
                app.panels[i].timeline_pending = !cached;
                if !cached
                    && app.panels[i].computed.as_ref() != Some(&app.experiment.views[i].settings)
                    && app.panels[i].receiver.is_none()
                {
                    app.launch(i);
                }
            }
        }
        Err(e) => app.message = e,
    }
}
impl App {
    pub fn start_timeline_video(
        &mut self,
        target: render_png::Target,
        first: usize,
        last: usize,
        size: [usize; 2],
        mut path: PathBuf,
    ) -> Result<(), String> {
        if self.project.closing { return Err("Pausing and saving before closing; no new renders can start".into()); }
        if self.timeline_runtime.rx.is_some() {
            return Err("A timeline render is already running".into());
        }
        if self.experiment.timeline.keys.len() < 2 {
            return Err("Set at least two keyframes (or render the current frame as PNG)".into());
        }
        if first >= last || last > self.experiment.timeline.end {
            return Err("Choose an increasing frame range within the timeline".into());
        }
        target.validate(self.panel_count())?;
        render_png::check_video_size(target.output_size(size))?;
        self.experiment.timeline.validate()?;
        path.set_extension("mp4");
        let recipe = render_jobs::Recipe::Timeline { timeline:self.experiment.timeline.clone(), views:self.experiment.views.clone(), target, size, first, last };
        let checkpoint = render_jobs::create(&self.scratch_path(), recipe, path)?;
        self.attach_render_checkpoint(checkpoint.clone())?;
        let worker = render_jobs::spawn(checkpoint)?;
        let runtime = &mut self.timeline_runtime;
        runtime.checkpoint = Some(worker.checkpoint);
        runtime.pause = worker.pause;
        runtime.cancel = worker.cancel;
        runtime.progress = worker.progress;
        runtime.preview = worker.preview;
        runtime.rx = Some(worker.rx);
        runtime.started = Some(std::time::Instant::now());
        runtime.first = first; runtime.last = last;
        runtime.status = "Rendering timeline; frames saved to scratch".into();
        self.render_ui.jobs_open = true;
        Ok(())
    }
}
/// Render one panel's view at `size` (dense image or projected geometry), reusing cached data.
pub fn panel_image(
    v: &View,
    size: [usize; 2],
    cache: &mut Option<(Settings, Dataset)>,
    cancel: &AtomicBool,
) -> Result<egui::ColorImage, String> {
    panel_image_logged(v, size, cache, cancel, None)
}
pub(crate) fn panel_image_logged(
    v: &View,
    size: [usize; 2],
    cache: &mut Option<(Settings, Dataset)>,
    cancel: &AtomicBool,
    diagnostics: Option<(&mut detail::DiagnosticsLog, usize, usize)>,
) -> Result<egui::ColorImage, String> {
    let (mut image, key) = panel_image_raw(v, size, cache, cancel, diagnostics)?;
    v.fx.apply_keyed(&mut image, key.as_deref().map(|k| k.as_slice()));
    Ok(image)
}
/// A panel image without post effects, plus its structure key (if the source provides one).
pub fn panel_image_keyed(v: &View, size: [usize; 2], cancel: &AtomicBool) -> Result<(egui::ColorImage, Option<std::sync::Arc<Vec<f32>>>), String> {
    panel_image_raw(v, size, &mut None, cancel, None)
}
fn panel_image_raw(
    v: &View,
    size: [usize; 2],
    cache: &mut Option<(Settings, Dataset)>,
    cancel: &AtomicBool,
    diagnostics: Option<(&mut detail::DiagnosticsLog, usize, usize)>,
) -> Result<(egui::ColorImage, Option<std::sync::Arc<Vec<f32>>>), String> {
    if v.visual.sphere.enabled && !(v.detail.enabled && crate::inspector::dense_applies(v)) {
        let mut flat = v.clone(); flat.visual.sphere.enabled = false;
        if !flat.detail.enabled { flat.three_d = false; flat.visual.dimensions = 2; }
        let image = panel_image_logged(&flat,[size[0],(size[0]/2).max(1)],cache,cancel,diagnostics)?;
        return Ok((crate::sphere::project(&image,&v.visual.sphere,size), None));
    }
    if v.detail.enabled && crate::inspector::dense_applies(v) {
        let mut request = crate::sphere::request(
            &v.detail,
            size,
            v.settings.source,
            v.settings.c,
            v.detail.supersample,
            &v.visual.sphere,
        );
        // Recorded size only (metadata): keep it within the config's limits, aspect preserved.
        let mut os = [size[0].clamp(32, 4096), size[1].clamp(32, 4096)];
        if os[0] * os[1] > 9_000_000 {
            let k = (9_000_000. / (os[0] * os[1]) as f64).sqrt();
            os = [((os[0] as f64 * k) as usize).max(32), ((os[1] as f64 * k) as usize).max(32)];
        }
        request.config.output_size = os;
        // Frames larger than one render request (final PNGs past 4096 px / 9 MP) render by tiles.
        let s = request.samples.max(1);
        if size[0] > 4096 || size[1] > 4096 || size[0] * size[1] > 9_000_000 || (request.config.raymarch.is_some() || request.config.ifs.is_some() || request.config.lyapunov.is_some() || request.config.buddhabrot.is_some()) && (size[0] * s > 4096 || size[1] * s > 4096) {
            return detail::render_tiled(request, 2048, cancel, &AtomicUsize::new(0)).map(|i| (i, None));
        }
        let frame = match diagnostics {
            Some((log, frame, panel)) => log.render(request, frame, panel, cancel)?,
            None => detail::render(request, cancel, &AtomicUsize::new(0))?,
        };
        return Ok((frame.image, frame.key));
    }
    if let Some(image) = crate::pixel_dense::render(v, size, cancel)? {
        return Ok((image, None));
    }
    if cache.as_ref().is_none_or(|(cfg, _)| cfg != &v.settings) {
        *cache = Some((v.settings.clone(), generate(&v.settings)?));
    }
    let data = &cache.as_ref().unwrap().1;
    Ok((render3d::render_scene(
        data,
        &v.settings,
        v,
        size,
        v.visual.final_supersample,
    ), None))
}
pub fn view_signature(views: &[View]) -> String {
    let morphs: Vec<_> = views
        .iter()
        .map(|v| format!("{:?}", v.visual.spatial_morph))
        .collect();
    format!(
        "sphere-rays-v2-ifs-gpu-v1|{}|{}",
        serde_json::to_string(views).unwrap(),
        morphs.join("|")
    )
}
fn cache_stamp(t: &Timeline) -> String {
    let mut copy = t.clone();
    copy.frame = 0;
    serde_json::to_string(&copy).unwrap()
}
pub fn available_frames(r: &Runtime) -> usize {
    r.disk_index.len()
        + r.cache_frames
            .keys()
            .filter(|f| !r.disk_index.contains_key(f))
            .count()
}
pub fn cancel_cache(r: &mut Runtime) {
    r.cache_cancel.store(true, Ordering::Relaxed);
    r.cache_rx = None;
    r.load_cancel.store(true, Ordering::Relaxed);
    r.load_rx = None;
    r.load_frames.clear();
}
pub fn clear_resident(r: &mut Runtime) {
    cancel_cache(r);
    r.cache_frames.clear();
    r.disk_index.clear();
    r.cache_stamp.clear();
}
fn bind_storage(app: &mut App) -> Result<(), String> {
    let settings = app.prefs.cache.clone();
    let path = settings.path()?;
    if app.timeline_runtime.cache_budget_mib != settings.ram_mib {
        app.timeline_runtime.cache_stamp.clear();
    }
    if app
        .timeline_runtime
        .disk_lifecycle
        .as_ref()
        .is_some_and(|l| l.settings.automatic_temporary != settings.automatic_temporary)
    {
        app.timeline_runtime.auto_done.clear();
    }
    let changed = app
        .timeline_runtime
        .disk_lifecycle
        .as_ref()
        .is_none_or(|l| {
            l.settings.location != settings.location || l.settings.enabled != settings.enabled
        });
    if changed {
        clear_resident(&mut app.timeline_runtime);
        if let Some(old) = app.timeline_runtime.disk_lifecycle.take() {
            app.timeline_runtime.retired_lifecycles.push(old);
        }
        app.timeline_runtime.disk_lifecycle =
            Some(crate::disk_cache::Lifecycle::new(settings.clone())?);
    }
    let _ = path;
    if let Some(l) = &mut app.timeline_runtime.disk_lifecycle {
        l.settings = settings.clone();
    }
    app.timeline_runtime.cache_budget_mib = settings.ram_mib;
    Ok(())
}
fn retain_ram(r: &mut Runtime, current: usize) {
    let budget = r.cache_budget_mib * 1024 * 1024;
    let mut bytes: usize = r
        .cache_frames
        .values()
        .flat_map(|(_, images)| images)
        .map(|i| i.pixels.len() * 4)
        .sum();
    while bytes > budget && !r.cache_frames.is_empty() {
        let victim = r
            .cache_frames
            .keys()
            .copied()
            .filter(|f| *f != current || r.cache_frames.len() == 1)
            .max_by_key(|f| {
                if *f < current {
                    current.abs_diff(*f) * 4
                } else {
                    current.abs_diff(*f)
                }
            });
        let Some(frame) = victim else { break };
        if let Some((_, images)) = r.cache_frames.remove(&frame) {
            bytes = bytes.saturating_sub(images.iter().map(|i| i.pixels.len() * 4).sum::<usize>());
        }
    }
}
pub fn start_cache(app: &mut App) -> Result<(), String> {
    start_cache_work(app, true, None)
}
fn start_cache_work(app: &mut App, build: bool, temporary: Option<usize>) -> Result<(), String> {
    if build && app.project.closing { return Err("Pausing and saving before closing".into()); }
    bind_storage(app)?;
    app.experiment.timeline.validate()?;
    if app.experiment.timeline.keys.len() < 2 {
        return Err("Set at least two keyframes before caching".into());
    }
    let t = app.experiment.timeline.clone();
    let views = app.experiment.views.clone();
    let canvas: Vec<_> = app.panels.iter().map(|p| p.canvas).collect();
    let (sizes, bytes) = cache_plan(&t, &views, &canvas)?;
    let budget = app.timeline_runtime.cache_budget_mib.clamp(64, 4096) * 1024 * 1024;
    let largest = sizes
        .iter()
        .map(|s| s.iter().map(|[w, h]| w * h * 4).sum::<usize>())
        .max()
        .unwrap_or(0);
    if largest > budget {
        return Err(format!(
            "One full-quality frame needs {} MiB of RAM; increase the RAM working set",
            largest.div_ceil(1048576)
        ));
    }
    let enabled = app.prefs.cache.enabled;
    if !enabled && bytes > budget {
        return Err(format!(
            "Selected-quality cache needs {:.0} MiB; RAM budget is {} MiB. Enable disk caching or increase Cache RAM. Quality was not reduced.",
            bytes as f64 / 1048576.,
            budget / 1048576
        ));
    }
    let r = &mut app.timeline_runtime;
    cancel_cache(r);
    if temporary.is_none() {
        r.cache_frames.clear();
        r.disk_index.clear();
        r.cache_stamp = cache_fingerprint(&t, &views, &canvas);
    }
    r.cache_status = if build {
        if enabled {
            "Caching full quality to disk; nearby frames stay in RAM"
        } else {
            "Caching selected quality in RAM"
        }
    } else {
        "Checking saved disk frames"
    }
    .into();
    let mut primary = r.disk_lifecycle.as_ref().map(|l| {
        if temporary.is_some() {
            l.session()
        } else {
            l.persistent()
        }
    });
    let alternate = r.disk_lifecycle.as_ref().map(|l| l.session());
    let cancel = Arc::new(AtomicBool::new(false));
    r.cache_cancel = cancel.clone();
    let (tx, rx) = mpsc::sync_channel(2);
    r.cache_rx = Some(rx);
    let job = std::thread::spawn(move || {
        if build && temporary.is_none() {
            if let Some(store) = &mut primary {
                for f in 0..=t.end {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(v) = t.sample(f, &views) {
                        store.protect(&view_signature(&v), &sizes[f]);
                    }
                }
            }
        }
        let mut data: Vec<Option<(Settings, Dataset)>> = vec![None; views.len()];
        let frames: Vec<usize> = temporary
            .map(|f| vec![f])
            .unwrap_or_else(|| (0..=t.end).collect());
        'frames: for f in frames {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let v = match t.sample(f, &views) {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            };
            let key = view_signature(&v);
            if enabled {
                if let Some(entry) = primary
                    .as_ref()
                    .and_then(|store| store.probe(&key, &sizes[f]))
                {
                    if tx.send(Ok((f, key, vec![], Some(entry)))).is_err() {
                        break;
                    }
                    continue;
                }
                if !build {
                    if let Some(entry) = alternate
                        .as_ref()
                        .and_then(|store| store.probe(&key, &sizes[f]))
                    {
                        if tx.send(Ok((f, key, vec![], Some(entry)))).is_err() {
                            break;
                        }
                    }
                    continue;
                }
            }
            if !build {
                continue;
            }
            let mut images = if enabled && temporary.is_none() {
                alternate
                    .as_ref()
                    .and_then(|store| store.probe(&key, &sizes[f]))
                    .and_then(|e| crate::disk_cache::Store::load(&e).ok())
                    .unwrap_or_default()
            } else {
                vec![]
            };
            if images.is_empty() {
                for (i, view) in v.iter().enumerate() {
                    match panel_image(view, sizes[f][i], &mut data[i], &cancel) {
                        Ok(image) => images.push(image),
                        Err(e) => {
                            if !cancel.load(Ordering::Relaxed) {
                                let _ =
                                    tx.send(Err(format!("Cache frame {f}, panel {}: {e}", i + 1)));
                            }
                            break 'frames;
                        }
                    }
                }
            }
            let entry = if enabled {
                match primary.as_ref().unwrap().put(&key, &images, &cancel) {
                    Ok(e) => Some(e),
                    Err(e) => {
                        if !cancel.load(Ordering::Relaxed) {
                            let _ = tx.send(Err(e));
                        }
                        break;
                    }
                }
            } else {
                None
            };
            if tx.send(Ok((f, key, images, entry))).is_err() {
                break;
            }
        }
    });
    r.cache_jobs.push(job);
    Ok(())
}
fn cache_fingerprint(t: &Timeline, views: &[View], canvas: &[[usize; 2]]) -> String {
    let quality: Vec<_> = views
        .iter()
        .map(|v| {
            (
                v.detail.preview_width,
                v.detail.preview_height,
                v.detail.supersample,
                v.detail.show_unresolved,
                v.detail.workers,
                v.detail.gpu,
                v.visual.final_supersample,
            )
        })
        .collect();
    format!("{}|{:?}|{:?}", cache_stamp(t), quality, canvas)
}
fn cache_plan(
    t: &Timeline,
    views: &[View],
    canvas: &[[usize; 2]],
) -> Result<(Vec<Vec<[usize; 2]>>, usize), String> {
    let mut frames = Vec::with_capacity(t.end + 1);
    let mut bytes = 0usize;
    for f in 0..=t.end {
        let sampled = t.sample(f, views)?;
        let mut sizes = Vec::new();
        for (i, v) in sampled.iter().enumerate() {
            let size = canvas.get(i).copied().unwrap_or([1000, 1000]);
            let dimensions = if v.detail.enabled && crate::inspector::dense_applies(v)
            {
                // Width 0 = native: the panel's own pixel width.
                let pw = if v.detail.preview_width == 0 { size[0].clamp(160, 4096) } else { v.detail.preview_width };
                [pw, crate::detail_ui::preview_height(&v.detail, pw, [size[0] as f64, size[1] as f64])]
            } else {
                [size[0].max(1), size[1].max(1)]
            };
            if dimensions[0] > 4096
                || dimensions[1] > 4096
                || dimensions[0] * dimensions[1] > 9_000_000
            {
                return Err("Cache image exceeds 4096 pixels/axis or 9 megapixels; choose a smaller viewport/preview width".into());
            }
            bytes = bytes
                .checked_add(dimensions[0] * dimensions[1] * 4)
                .ok_or("Cache size overflow")?;
            sizes.push(dimensions);
        }
        frames.push(sizes);
    }
    Ok((frames, bytes))
}
fn poll_cache(app: &mut App, ctx: &egui::Context) {
    if let Err(e) = bind_storage(app) {
        app.timeline_runtime.cache_status = e;
        return;
    }
    let canvas: Vec<_> = app.panels.iter().map(|p| p.canvas).collect();
    let stamp = cache_fingerprint(&app.experiment.timeline, &app.experiment.views, &canvas);
    if app.timeline_runtime.cache_stamp != stamp {
        clear_resident(&mut app.timeline_runtime);
        app.timeline_runtime.cache_stamp = stamp;
        if app.prefs.cache.enabled
            && app.experiment.timeline.keys.len() >= 2
            && app.cache_settings_ui.rx.is_none()
        {
            if let Err(e) = start_cache_work(app, false, None) {
                app.timeline_runtime.cache_status = e;
            }
        }
    }
    let current = app.experiment.timeline.frame;
    let r = &mut app.timeline_runtime;
    if let Some(rx) = &r.cache_rx {
        let mut done = false;
        let mut failed = false;
        for _ in 0..8 {
            match rx.try_recv() {
                Ok(Ok((frame, key, images, entry))) => {
                    if let Some(entry) = entry {
                        r.disk_index.insert(frame, entry);
                    }
                    if !images.is_empty() {
                        r.cache_frames.insert(frame, (key, images));
                    }
                }
                Ok(Err(e)) => {
                    failed = true;
                    r.cache_status = e;
                    done = true;
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if done {
            r.cache_rx = None;
            let n = available_frames(r);
            if !failed {
                r.cache_status = format!(
                    "{n} frames available · {} resident in RAM",
                    r.cache_frames.len()
                );
            }
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(20));
        }
    }
    if let Some(rx) = &r.load_rx {
        let mut done = false;
        for _ in 0..8 {
            match rx.try_recv() {
                Ok((frame, Ok(images))) => {
                    if let Some(entry) = r.disk_index.get(&frame) {
                        r.cache_frames
                            .insert(frame, (entry.signature.clone(), images));
                    }
                }
                Ok((frame, Err(e))) => {
                    r.disk_index.remove(&frame);
                    r.cache_status =
                        format!("Disk frame unavailable; normal rendering will be used: {e}");
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if done {
            r.load_rx = None;
            r.load_frames.clear();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
    }
    retain_ram(r, current);
    r.cache_jobs.retain(|j| !j.is_finished());
    let needs_current =
        r.disk_index.contains_key(&current) && !r.cache_frames.contains_key(&current);
    if needs_current && r.load_rx.is_some() && !r.load_frames.contains(&current) {
        r.load_cancel.store(true, Ordering::Relaxed);
        r.load_rx = None;
        r.load_frames.clear();
    }
    if r.load_rx.is_none() {
        let mut order: Vec<_> = r.disk_index.keys().copied().collect();
        order.sort_by_key(|f| {
            if *f < current {
                current.abs_diff(*f) * 4
            } else {
                current.abs_diff(*f)
            }
        });
        let budget = r.cache_budget_mib * 1024 * 1024;
        let mut wanted = 0usize;
        let mut tasks = Vec::new();
        for f in order {
            let e = &r.disk_index[&f];
            let bytes = e.sizes.iter().map(|[w, h]| w * h * 4).sum::<usize>();
            if wanted.saturating_add(bytes) > budget {
                continue;
            }
            wanted += bytes;
            if !r.cache_frames.contains_key(&f) && tasks.len() < 32 {
                tasks.push((f, e.clone()));
            }
        }
        if !tasks.is_empty() {
            let cancel = Arc::new(AtomicBool::new(false));
            r.load_cancel = cancel.clone();
            r.load_frames = tasks.iter().map(|(f, _)| *f).collect();
            let (tx, rx) = mpsc::sync_channel(2);
            r.load_rx = Some(rx);
            r.cache_jobs.push(std::thread::spawn(move || {
                for (frame, entry) in tasks {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = crate::disk_cache::Store::load(&entry);
                    if result.is_err() && entry.directory.exists() {
                        let _ = fs::write(entry.directory.join("corrupt"), b"invalid frame");
                    }
                    if cancel.load(Ordering::Relaxed) || tx.send((frame, result)).is_err() {
                        break;
                    }
                }
            }));
            ctx.request_repaint();
        }
    }
    let signature = view_signature(&app.experiment.views);
    if r.auto_signature != signature {
        r.auto_signature = signature.clone();
        r.auto_changed = app.now;
    }
    let auto = app.prefs.cache.enabled
        && app.prefs.cache.automatic_temporary
        && !app.project.closing
        && !r.playing
        && r.cache_rx.is_none()
        && r.auto_done != signature
        && app.now - r.auto_changed > 0.75
        && app.experiment.timeline.keys.len() >= 2
        && !r
            .disk_index
            .get(&current)
            .is_some_and(|e| e.signature == signature);
    if auto && app.cache_settings_ui.rx.is_none() && frame_state(app) != FrameState::Modified {
        app.timeline_runtime.auto_done = signature;
        if let Err(e) = start_cache_work(app, true, Some(current)) {
            app.timeline_runtime.cache_status = e;
        }
    }
}
pub fn draw_cached(
    app: &mut App,
    i: usize,
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: egui::Rect,
    response: &egui::Response,
) -> bool {
    let dense = app.experiment.views[i].detail.enabled
        && matches!(
            app.experiment.views[i].settings.source,
            Source::Mandelbrot | Source::Julia
        );
    if (response.clicked() && !dense)
        || response.double_clicked()
        || (response.clicked() && ctx.input(|s| s.modifiers.alt))
        || response.dragged()
        || response.hovered() && ctx.input(|s| s.smooth_scroll_delta.y != 0.)
    {
        return false;
    }
    let frame = app.experiment.timeline.frame;
    let signature = view_signature(&app.experiment.views);
    let r = &mut app.timeline_runtime;
    let Some((key, images)) = r.cache_frames.get(&frame) else {
        if r.disk_index
            .get(&frame)
            .is_some_and(|e| e.signature == signature)
        {
            let needed = r.disk_index[&frame]
                .sizes
                .iter()
                .map(|[w, h]| w * h * 4)
                .sum::<usize>();
            if needed > r.cache_budget_mib * 1048576 {
                painter.text(rect.center(),egui::Align2::CENTER_CENTER,format!("This cached frame needs {} MiB RAM. Increase the working set in File → Settings.",needed.div_ceil(1048576)),egui::FontId::proportional(14.),crate::theme::WARN);
                return true;
            }
            painter.rect_filled(rect, 0., Color32::from_rgb(12, 16, 23));
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Loading full-quality disk frame…",
                egui::FontId::proportional(15.),
                crate::theme::MUTED,
            );
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
            return true;
        }
        return false;
    };
    if *key != signature {
        return false;
    }
    let Some(image) = images.get(i) else {
        return false;
    };
    if dense && response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let v = &app.experiment.views[i];
            let req = detail::request(
                &v.detail,
                image.size,
                v.settings.source,
                v.settings.c,
                v.detail.supersample,
            );
            let x = (((pos.x - rect.left()) / rect.width()) as f64 * image.size[0] as f64).floor()
                + 0.5;
            let y = (((pos.y - rect.top()) / rect.height()) as f64 * image.size[1] as f64).floor()
                + 0.5;
            app.panels[i].detail.inspection = detail::inspect_point(&req, x, y).ok();
        }
    }
    let texture_key = format!("{frame}:{key}");
    let p = &mut app.panels[i];
    if p.cache_texture_key != texture_key {
        if let Some(texture) = &mut p.cache_texture {
            texture.set(image.clone(), egui::TextureOptions::LINEAR);
        } else {
            p.cache_texture = Some(ctx.load_texture(
                format!("timeline-preview-{i}"),
                image.clone(),
                egui::TextureOptions::LINEAR,
            ));
        }
        p.cache_texture_key = texture_key;
    }
    painter.image(
        p.cache_texture.as_ref().unwrap().id(),
        crate::detail_ui::fit_width(rect, p.cache_texture.as_ref().unwrap().size()),
        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
        Color32::WHITE,
    );
    painter.text(
        rect.left_top() + egui::vec2(6., 6.),
        egui::Align2::LEFT_TOP,
        format!(
            "Cached {}×{} · {}×{} AA",
            image.size[0],
            image.size[1],
            if dense {
                app.experiment.views[i].detail.supersample
            } else {
                app.experiment.views[i].visual.final_supersample
            },
            if dense {
                app.experiment.views[i].detail.supersample
            } else {
                app.experiment.views[i].visual.final_supersample
            }
        ),
        egui::FontId::monospace(11.),
        crate::theme::ACCENT,
    );
    true
}
#[allow(clippy::too_many_arguments)]
fn encode(
    timeline: Timeline,
    views: Vec<View>,
    target: render_png::Target,
    size: [usize; 2],
    first: usize,
    last: usize,
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    preview: Option<Preview>,
) -> Result<String, String> {
    let out = target.output_size(size);
    if first >= last || last > timeline.end {
        return Err("Choose an increasing frame range within the timeline".into());
    }
    target.validate(views.len())?;
    render_png::check_video_size(out)?;
    timeline.validate()?;
    let mut cache = Vec::new();
    let fps = timeline.fps;
    let mut diagnostics = detail::DiagnosticsLog::create(&path)?;
    let result = encode_video(&path, out, fps, last - first + 1, &cancel, &progress, preview.as_ref(), |k| {
        diagnostics.write(serde_json::json!({"event":"frame_sample","frame":first+k}))?;
        let sampled = timeline.sample(first + k, &views)?;
        sampled.iter().try_for_each(control::validate_view)?;
        cache.resize_with(sampled.len(), || None);
        let image = render_png::compose(&target, size, |i, s| {
            panel_image_logged(&sampled[i], s, &mut cache[i], &cancel,
                Some((&mut diagnostics, first + k, i)))
        })?;
        diagnostics.write(serde_json::json!({"event":"frame_rendered","frame":first+k}))?;
        Ok(image)
    });
    let result = match (result, &timeline.audio) {
        (Ok(msg), Some(song)) => crate::audio::mux(&path.with_extension("mp4"), std::path::Path::new(song), first as f64 / fps as f64).map(|()| format!("{msg} (with audio)")),
        (r, _) => r,
    };
    diagnostics.finish(result)
}
/// Encode `count` frames produced by `frame` into an H.264 MP4 through FFmpeg. The destination
/// is replaced only after encoding succeeds; cancellation is checked between frames.
pub fn encode_video(
    path: &std::path::Path,
    out: [usize; 2],
    fps: usize,
    count: usize,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
    preview: Option<&Preview>,
    mut frame: impl FnMut(usize) -> Result<egui::ColorImage, String>,
) -> Result<String, String> {
    let mut path = path.to_path_buf();
    path.set_extension("mp4");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let temp = path.with_file_name(format!(
        "render-{}-{}.partial.mp4",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let log = temp.with_extension("log");
    let stderr = fs::File::create(&log).map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new("ffmpeg");
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{}x{}", out[0], out[1]),
            "-r",
            &fps.to_string(),
            "-i",
            "pipe:0",
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&temp)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(stderr);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot start ffmpeg: {e}. Install FFmpeg with libx264 on PATH."))?;
    let mut input = child.stdin.take().unwrap();
    let result = (|| -> Result<(), String> {
        for k in 0..count {
            if cancel.load(Ordering::Relaxed) {
                return Err("MP4 render cancelled".into());
            }
            let image = frame(k)?;
            if image.size != out {
                return Err(format!(
                    "Frame {k} has size {:?}, expected {:?}",
                    image.size, out
                ));
            }
            let bytes: Vec<_> = image
                .pixels
                .iter()
                .flat_map(|c| c.to_srgba_unmultiplied())
                .collect();
            input
                .write_all(&bytes)
                .map_err(|e| format!("FFmpeg stopped accepting frames: {e}"))?;
            if let Some(p) = preview {
                let w = 320.min(out[0]);
                let small = render_png::resize(&image, [w, (out[1] * w / out[0]).max(1)]);
                if let Ok(mut slot) = p.lock() {
                    *slot = Some(small);
                }
            }
            progress.store(k + 1, Ordering::Relaxed);
        }
        Ok(())
    })();
    drop(input);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if let Err(e) = result {
        let _ = fs::remove_file(&temp);
        let _ = fs::remove_file(&log);
        return Err(e);
    }
    if !status.success() {
        let reason = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&temp);
        return Err(format!("FFmpeg failed: {reason}"));
    }
    let _ = fs::remove_file(log);
    fs::rename(&temp, &path)
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Rendered {count} frames ({}×{}, {fps} fps) to {}",
        out[0],
        out[1],
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn auto_iterations_rise_with_depth_in_timelines() {
        let mut t = Timeline::default();
        let mut v = View::default();
        v.detail.enabled = true;
        v.detail.iterations = 500;
        v.detail.auto_iterations = true;
        v.detail.set_log10_span(-14.);
        t.keys.push(Key { frame: 0, views: vec![v.clone()] });
        let s = t.sample(0, &[v.clone()]).unwrap();
        assert_eq!(s[0].detail.iterations, auto_iterations(-14.));
        assert!(s[0].detail.iterations > 10_000);
        v.detail.auto_iterations = false;
        t.keys[0].views[0] = v.clone();
        assert_eq!(t.sample(0, &[v]).unwrap()[0].detail.iterations, 500);
    }
    use super::*;
    #[test]
    fn gpu_device_preference_applies_over_timeline_keys() {
        for gpu in [false, true] {
            let mut current = View::default(); current.detail.gpu = gpu;
            let mut keyed = current.clone(); keyed.detail.gpu = !gpu;
            let timeline = Timeline { end: 1, keys: vec![Key { frame: 0, views: vec![keyed.clone()] }, Key { frame: 1, views: vec![keyed] }], ..Default::default() };
            for k in [0, 1] {
                assert_eq!(timeline.sample(k, &[current.clone()]).unwrap()[0].detail.gpu, gpu);
            }
        }
    }
    #[test]
    fn disk_cache_reopens_and_restores_full_quality_through_ram() {
        let location = crate::root()
            .join("test-smoke/disk-reopen")
            .join(crate::disk_cache::now().to_string());
        let mut first = App::default();
        let mut v = View::default();
        v.detail.enabled = true;
        v.detail.preview_width = 160;
        v.detail.supersample = 2;
        v.detail.iterations = 64;
        v.detail.workers = 1;
        first.experiment.views = vec![v.clone()];
        first.panels.truncate(1);
        first.panels[0].canvas = [80, 60];
        let mut last = v.clone();
        last.detail.center[0] = "-0.45".into();
        first.experiment.timeline = Timeline {
            end: 1,
            keys: vec![
                Key {
                    frame: 0,
                    views: vec![v],
                },
                Key {
                    frame: 1,
                    views: vec![last],
                },
            ],
            ..Timeline::default()
        };
        first.prefs.cache.location = location.display().to_string();
        first.prefs.cache.ram_mib = 64;
        let experiment = first.experiment.clone();
        let prefs = first.prefs.clone();
        start_cache(&mut first).unwrap();
        let rx = first.timeline_runtime.cache_rx.take().unwrap();
        let (_, _, images, entry) = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
            .unwrap();
        let expected = images[0].pixels.clone();
        let stored = entry.unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
            .unwrap();
        drop(rx);
        drop(first);
        assert!(stored.directory.exists());
        let mut second = App::default();
        second.experiment = experiment;
        second.prefs = prefs;
        second.panels.truncate(1);
        second.panels[0].canvas = [80, 60];
        let ctx = egui::Context::default();
        for _ in 0..300 {
            poll_cache(&mut second, &ctx);
            if second.timeline_runtime.cache_frames.contains_key(&0)
                && available_frames(&second.timeline_runtime) == 2
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(available_frames(&second.timeline_runtime), 2);
        assert_eq!(
            second.timeline_runtime.cache_frames[&0].1[0].pixels,
            expected
        );
        assert_eq!(
            second.timeline_runtime.cache_frames[&0].1[0].size,
            [160, 120]
        );
        // Resident pixels remain usable without reading the disk copy again.
        fs::remove_file(stored.directory.join("panel-00.rgba")).unwrap();
        poll_cache(&mut second, &ctx);
        assert_eq!(
            second.timeline_runtime.cache_frames[&0].1[0].pixels,
            expected
        );
        second.prefs.cache.location = location.join("other-location").display().to_string();
        poll_cache(&mut second, &ctx);
        assert_eq!(available_frames(&second.timeline_runtime), 0);
        drop(second);
        crate::disk_cache::Store::new(location, u64::MAX)
            .cleanup(None)
            .unwrap();
    }
    #[test]
    fn ram_eviction_keeps_playhead_and_favors_nearby_frames() {
        let mut r = Runtime::default();
        r.cache_budget_mib = 1;
        for f in 0..8 {
            r.cache_frames.insert(
                f,
                (
                    f.to_string(),
                    vec![egui::ColorImage::filled([256, 256], Color32::BLUE)],
                ),
            );
        }
        retain_ram(&mut r, 3);
        let bytes: usize = r
            .cache_frames
            .values()
            .flat_map(|(_, i)| i)
            .map(|i| i.pixels.len() * 4)
            .sum();
        assert!(bytes <= 1048576);
        assert!(r.cache_frames.contains_key(&3));
        assert!(r.cache_frames.contains_key(&4));
        assert!(!r.cache_frames.contains_key(&0));
    }
    #[test]
    fn dense_cache_keeps_selected_quality_and_matches_live_render() {
        let mut app = App::default();
        app.prefs.cache.enabled = false;
        let mut v = View::default();
        v.detail.enabled = true;
        v.detail.preview_width = 160;
        v.detail.supersample = 2;
        v.detail.iterations = 64;
        v.detail.workers = 1;
        app.experiment.views = vec![v.clone()];
        app.panels.truncate(1);
        app.panels[0].canvas = [80, 60];
        let mut key = v.clone();
        key.detail.preview_width = 280;
        key.detail.supersample = 1;
        app.experiment.timeline = Timeline {
            end: 1,
            keys: vec![
                Key {
                    frame: 0,
                    views: vec![key.clone()],
                },
                Key {
                    frame: 1,
                    views: vec![key],
                },
            ],
            ..Timeline::default()
        };
        let sampled = app
            .experiment
            .timeline
            .sample(0, &app.experiment.views)
            .unwrap();
        assert_eq!(sampled[0].detail.preview_width, 160);
        assert_eq!(sampled[0].detail.supersample, 2);
        let (plan, bytes) =
            cache_plan(&app.experiment.timeline, &app.experiment.views, &[[80, 60]]).unwrap();
        assert_eq!(plan[0][0], [160, 120]);
        assert_eq!(bytes, 2 * 160 * 120 * 4);
        start_cache(&mut app).unwrap();
        let rx = app.timeline_runtime.cache_rx.take().unwrap();
        let (_, _, images, _) = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
            .unwrap();
        let req = detail::request(&v.detail, [160, 120], v.settings.source, v.settings.c, 2);
        let direct = detail::render(req, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        assert_eq!(images[0].pixels, direct.image.pixels);
        app.experiment.views[0].detail.preview_width = 1120;
        app.experiment.timeline.end = 1200;
        app.timeline_runtime.cache_budget_mib = 64;
        assert!(
            start_cache(&mut app)
                .unwrap_err()
                .contains("Quality was not reduced")
        );
    }
    #[test]
    fn dimension_morph_and_cache_match_keyed_projections() {
        let mut app = App::default();
        app.prefs.cache.enabled = false;
        for v in &mut app.experiment.views {
            v.settings.resolution = 16;
            v.settings.steps = 20;
        }
        let a = app.experiment.views.clone();
        let mut b = a.clone();
        let transform = b[0].transform.clone();
        b[0].visual.set_dimensions(4, &transform);
        b[0].visual.nd_angle = 0.8;
        app.experiment.timeline = Timeline {
            end: 2,
            keys: vec![
                Key {
                    frame: 0,
                    views: a.clone(),
                },
                Key {
                    frame: 2,
                    views: b.clone(),
                },
            ],
            ..Timeline::default()
        };
        let mid = app.experiment.timeline.sample(1, &a).unwrap();
        assert!(mid[0].visual.spatial_morph.is_some());
        app.experiment.timeline.frame = 1;
        app.path = root()
            .join("test-smoke/timeline-resume.json")
            .display()
            .to_string();
        app.save().unwrap();
        let mut restored = App::default();
        restored.path = app.path.clone();
        restored.load().unwrap();
        assert!(restored.experiment.views[0].visual.spatial_morph.is_some());
        let data = generate(&a[0].settings).unwrap();
        let p = a[0].visual.project(&data, &a[0].transform);
        let q = b[0].visual.project(&data, &b[0].transform);
        let m = mid[0].visual.project(&data, &mid[0].transform);
        for axis in 0..3 {
            assert!((m[25][axis] - (p[25][axis] + q[25][axis]) * 0.5).abs() < 1e-10);
        }
        app.panels[0].canvas = [64, 48];
        start_cache(&mut app).unwrap();
        let rx = app.timeline_runtime.cache_rx.take().unwrap();
        for frame in 0..=2 {
            let (f, key, images, _) = rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap()
                .unwrap();
            assert_eq!(f, frame);
            assert_eq!(images[0].size, [64, 48]);
            app.timeline_runtime.cache_frames.insert(f, (key, images));
        }
        let stamp = app.timeline_runtime.cache_stamp.clone();
        app.experiment.timeline.frame = 1;
        assert_eq!(
            cache_fingerprint(
                &app.experiment.timeline,
                &app.experiment.views,
                &app.panels.iter().map(|p| p.canvas).collect::<Vec<_>>()
            ),
            stamp
        );
        app.experiment.timeline.keys[1].views[0].yaw += 0.1;
        poll_cache(&mut app, &egui::Context::default());
        assert!(app.timeline_runtime.cache_frames.is_empty());
    }
    #[test]
    fn keyframe_sampling_holds_switches_and_preserves_endpoints() {
        let a = Experiment::default().views;
        let mut b = a.clone();
        b[0].yaw = a[0].yaw + 2.;
        b[0].zoom = a[0].zoom * 4.;
        b[0].transform.axes = [2, 3, 9];
        b[0].visual.fill = true;
        let mut t = Timeline {
            end: 10,
            keys: vec![
                Key {
                    frame: 0,
                    views: a.clone(),
                },
                Key {
                    frame: 10,
                    views: b.clone(),
                },
            ],
            ..Timeline::default()
        };
        let mid = t.sample(5, &a).unwrap();
        assert!((mid[0].yaw - a[0].yaw - 1.).abs() < 1e-12);
        assert!((mid[0].zoom - a[0].zoom * 2.).abs() < 1e-12);
        assert_eq!(mid[0].transform.axes, a[0].transform.axes);
        assert_eq!(mid[0].visual.fill, a[0].visual.fill);
        assert_eq!(
            t.sample(10, &a).unwrap()[0].transform.axes,
            b[0].transform.axes
        );
        t.interpolate = false;
        assert_eq!(t.sample(5, &a).unwrap()[0].yaw, a[0].yaw);
        t.validate().unwrap();
        t.keys.push(t.keys[0].clone());
        assert!(t.validate().is_err());
    }
    #[test]
    fn dense_timeline_exports_across_former_black_band_with_diagnostics() {
        let mut views = Experiment::default().views;
        views[0].settings.source = Source::Mandelbrot;
        views[0].detail = detail::Config {
            enabled: true, center: ["0".into(), "1".into()], iterations: 12000,
            ..detail::Config::default()
        };
        views[0].detail.set_log10_span(-320.);
        let mut end = views.clone();
        end[0].detail.set_log10_span(-380.);
        let timeline = Timeline {
            end: 30, fps: 15,
            keys: vec![Key { frame: 0, views: views.clone() }, Key { frame: 30, views: end }],
            ..Timeline::default()
        };
        let file = root().join("flicker-audit/fixed-320-to-380.mp4");
        let message = encode(timeline, views, render_png::Target::Panels(vec![0]), [192, 128],
            0, 30, file.clone(), Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)), None).unwrap();
        let rows: Vec<Value> = fs::read_to_string(message.split("; diagnostics: ").nth(1).unwrap())
            .unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
        let panels: Vec<_> = rows.iter().filter(|r| r["event"] == "panel_rendered").collect();
        assert_eq!(panels.len(), 31);
        for (index, row) in panels.iter().enumerate() {
            assert_eq!(row["frame"], index);
            assert_eq!(row["diagnostics"]["unresolved_samples"], 0);
            assert_eq!(row["diagnostics"]["uniform_image"], false);
        }
        assert_eq!(rows.last().unwrap()["event"], "finish");
        assert!(file.exists());
    }
    #[test]
    fn timeline_video_is_encoded_and_cancellation_preserves_destination() {
        let dir = root().join("test-smoke/timeline");
        fs::create_dir_all(&dir).unwrap();
        let a = Experiment::default().views;
        let mut b = a.clone();
        b[0].yaw += 0.2;
        let t = Timeline {
            end: 2,
            keys: vec![
                Key {
                    frame: 0,
                    views: a.clone(),
                },
                Key { frame: 2, views: b },
            ],
            ..Timeline::default()
        };
        let file = dir.join("short.mp4");
        encode(
            t.clone(),
            a.clone(),
            render_png::Target::Layout(layout::Grid::new(2, 1, &[0])),
            [64, 32],
            0,
            2,
            file.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            None,
        )
        .unwrap();
        let bytes = fs::read(&file).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(
            encode(
                t,
                a,
                render_png::Target::Panels(vec![0]),
                [32, 32],
                0,
                2,
                file.clone(),
                Arc::new(AtomicBool::new(true)),
                Arc::new(AtomicUsize::new(0)),
            None,
            )
            .is_err()
        );
        assert_eq!(fs::read(file).unwrap(), bytes);
    }
    #[test]
    fn dense_zoom_keys_keep_the_destination_in_frame() {
        let mut a = Experiment::default().views;
        a[0].detail.enabled = true;
        a[0].detail.center = ["-0.5".into(), "0".into()];
        a[0].detail.span = 3.;
        let mut b = a.clone();
        b[0].detail.center = ["-0.743643887037151".into(), "0.131825904205330".into()];
        b[0].detail.span = 3e-9;
        let t = Timeline {
            end: 100,
            keys: vec![
                Key {
                    frame: 0,
                    views: a.clone(),
                },
                Key {
                    frame: 100,
                    views: b.clone(),
                },
            ],
            ..Timeline::default()
        };
        let target = [-0.743643887037151f64, 0.131825904205330];
        for f in 0..=100 {
            let v = &t.sample(f, &a).unwrap()[0].detail;
            for k in 0..2 {
                let c: f64 = dd::Dd::parse(&v.center[k]).unwrap().value();
                assert!(
                    ((c - target[k]) / v.span).abs() <= 0.5 + 1e-9,
                    "frame {f}: destination left the frame"
                );
            }
        }
        assert_eq!(
            t.sample(100, &a).unwrap()[0].detail.center,
            b[0].detail.center
        );
    }
    #[test]
    fn legacy_two_panel_configuration_loads_side_by_side_with_keys() {
        let mut app = App::default();
        app.duplicate_panel(0).unwrap();
        let views = app.experiment.views.clone();
        app.experiment.timeline.set_key(0, &views);
        let mut value = serde_json::to_value(&app.experiment).unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.remove("layout");
        obj.remove("names");
        let path = root().join("test-smoke/legacy-two-panel.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let mut loaded = App::default();
        loaded.path = path.display().to_string();
        loaded.load().unwrap();
        assert_eq!(loaded.panel_count(), 2);
        assert_eq!(loaded.panels.len(), 2);
        assert_eq!(loaded.experiment.layout.visible(), vec![0, 1]);
        assert_eq!(loaded.experiment.names.len(), 2);
        // Keys that do not match the panel count are rejected on load.
        let mut bad = value.clone();
        bad["timeline"]["keys"][0]["views"]
            .as_array_mut()
            .unwrap()
            .pop();
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(loaded.load().is_err());
    }
}

/// Audio & modulators window: choose a song, see its features, and edit signal → parameter
/// modulators applied on top of the timeline's keyframes.
/// Live preview: one rendered frame recoloured in real time by the colour-only chains while
/// the song plays.
pub struct AudioPreview {
    base: Option<(egui::ColorImage, Option<std::sync::Arc<Vec<f32>>>)>,
    rx: Option<mpsc::Receiver<Result<(egui::ColorImage, Option<std::sync::Arc<Vec<f32>>>), String>>>,
    player: Option<crate::audio::Player>,
    started: std::time::Instant,
    start_frame: usize,
    texture: Option<egui::TextureHandle>,
    status: String,
    /// System-audio capture and its live analysis (instead of a song file).
    live: Option<(crate::audio::LiveInput, crate::audio::LiveAnalyzer)>,
    history: Vec<[f32; 12]>,
    /// Draw on this panel (at its own size and settings) instead of in the window.
    pub on_panel: Option<usize>,
}
impl AudioPreview {
    pub fn texture_id(&self) -> Option<egui::TextureId> {
        self.texture.as_ref().map(|t| t.id())
    }
    pub fn texture_size(&self) -> Option<[usize; 2]> {
        self.texture.as_ref().map(|t| t.size())
    }
}
pub fn audio_window(app: &mut App, ctx: &egui::Context) {
    if !app.audio_window {
        if !app.panels.iter().any(|p| p.audio_view) {
            app.audio_preview = None;
        }
        return;
    }
    let mut open = true;
    let detached = app.prefs.audio_detached;
    let max_h = if detached { f32::INFINITY } else { ctx.content_rect().height() * 0.8 };
    let mut acts = AudioActions::default();
    if detached {
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("audio-nodes-native"),
            egui::ViewportBuilder::default().with_title("Audio nodes - Dynamics Laboratory").with_icon(theme::app_icon()).with_inner_size([960., 700.]).with_min_inner_size([520., 320.]),
            |ui, _class| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    open = false;
                    return;
                }
                acts = audio_body(app, ui, ctx, max_h, Some(detached));
            },
        );
    } else {
        egui::Window::new("Audio nodes").open(&mut open).default_width(900.).max_height(max_h).show(ctx, |ui| acts = audio_body(app, ui, ctx, max_h, Some(detached)));
    }
    if acts.detach {
        app.prefs.audio_detached = !detached;
        let _ = app.prefs.save();
    }
    acts.apply(app);
    if !open {
        app.audio_window = false;
        app.audio_preview = None;
    }
}
/// What the audio controls asked for this frame (applied after drawing).
#[derive(Default)]
pub struct AudioActions {
    pub start: bool,
    pub stop: bool,
    pub detach: bool,
}
impl AudioActions {
    pub fn apply(&self, app: &mut App) {
        if self.stop {
            app.audio_preview = None;
        }
        if self.start {
            start_audio_preview(app);
        }
    }
}
/// The audio controls (source, live preview, song, modulator chains), shared by the floating
/// window, its own OS window and the Audio panel view. `detached` shows the dock/pop-out button.
pub fn audio_body(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, max_h: f32, detached: Option<bool>) -> AudioActions {
    use crate::audio::{self, Signal, Target};
    let (mut start_preview, mut stop_preview, mut toggle_detach) = (false, false, false);
        egui::ScrollArea::vertical().max_height(max_h - 40.).auto_shrink([false, true]).show(ui, |ui| {
        if let Some(detached) = detached {
            if ui.small_button(if detached { "⧉ Dock" } else { "⧉ Pop out" }).on_hover_text(if detached { "Return Audio nodes inside the editor" } else { "Open Audio nodes in its own window (another monitor)" }).clicked() {
                toggle_detach = true;
            }
        }
        // Live preview (colour-only chains on one rendered frame, with sound).
        ui.horizontal(|ui| {
            let running = app.audio_preview.is_some();
            ui.add_enabled_ui(!running, |ui| {
                let current = if !app.audio_live { "♫ Song file".to_string() } else { app.audio_source.as_ref().map_or("🔊 Default system output".into(), |s| s.label()) };
                let combo = egui::ComboBox::from_id_salt("audio-source").width(260.).selected_text(current).show_ui(ui, |ui| {
                    if ui.selectable_label(!app.audio_live, "♫ Song file").on_hover_text("The song set below").clicked() {
                        app.audio_live = false;
                    }
                    if ui.selectable_label(app.audio_live && app.audio_source.is_none(), "🔊 Default system output").on_hover_text("Whatever the computer plays through its main speakers").clicked() {
                        app.audio_live = true;
                        app.audio_source = None;
                    }
                    for s in app.audio_sources.clone() {
                        if ui.selectable_label(app.audio_live && app.audio_source.as_ref() == Some(&s), s.label()).clicked() {
                            app.audio_live = true;
                            app.audio_source = Some(s);
                        }
                    }
                });
                if combo.response.clicked() || app.audio_sources.is_empty() {
                    app.audio_sources = audio::sources();
                }
                ui.separator();
                ui.selectable_value(&mut app.audio_on_panel, false, "In window").on_hover_text("Small preview in this window");
                ui.selectable_value(&mut app.audio_on_panel, true, "On panel").on_hover_text("Play on the active editor panel, at its own resolution and antialiasing");
            });
            let can = app.audio_live || app.experiment.timeline.audio.is_some();
            if ui.add_enabled(can || running, egui::Button::new(if running { "⏹ Stop" } else { "⏵ Live preview" })).on_hover_text("Render the active panel once, then apply the colour chains in real time to the music. Chains that move or re-render the image are skipped (marked ⚠).").clicked() {
                if running { stop_preview = true } else { start_preview = true }
            }
            if let Some(p) = &app.audio_preview {
                ui.label(&p.status);
            }
        });
        if let Some(p) = &mut app.audio_preview {
            if let Some(rx) = &p.rx {
                if let Ok(r) = rx.try_recv() {
                    p.rx = None;
                    match r {
                        Ok(img) => {
                            p.base = Some(img);
                            if p.live.is_none() {
                                p.player = app.experiment.timeline.audio.as_deref().and_then(|s| audio::play(std::path::Path::new(s), p.start_frame as f64 / app.experiment.timeline.fps as f64).map_err(|e| p.status = e).ok());
                            }
                            p.started = std::time::Instant::now();
                        }
                        Err(e) => p.status = e,
                    }
                }
            }
            if let Some(base) = &p.base {
                let tl = &app.experiment.timeline;
                let elapsed_frames = (p.started.elapsed().as_secs_f64() * tl.fps as f64) as usize;
                let (feats, k) = if let Some((input, an)) = &mut p.live {
                    // Analyse the captured audio up to now (last 20 s kept).
                    while p.history.len() < elapsed_frames.min(p.history.len() + 8) + 1 {
                        p.history.push(an.step(input, tl.fps));
                    }
                    let cap = tl.fps * 20;
                    if p.history.len() > cap {
                        p.history.drain(..p.history.len() - cap);
                    }
                    let f = std::sync::Arc::new(audio::Features { fps: tl.fps, frames: p.history.clone(), seconds: 0. });
                    let k = p.history.len() - 1;
                    (Some(f), k)
                } else {
                    (tl.audio.as_deref().and_then(|s| audio::features(std::path::Path::new(s), tl.fps).ok()), p.start_frame + elapsed_frames)
                };
                let fx = audio::colour_fx(&tl.mods, feats.as_deref(), tl.fps, k);
                let mut img = base.0.clone();
                fx.apply_keyed(&mut img, base.1.as_deref().map(|k| k.as_slice()));
                let skipped = tl.mods.iter().filter(|m| m.enabled && !m.target.colour_only()).count();
                let src = p.live.as_ref().map_or_else(|| format!("{:.1} s", k as f64 / tl.fps as f64), |(i, _)| format!("live: {}", i.source));
                p.status = format!("{src}{}", if skipped > 0 { format!(" · {skipped} chain(s) need a full render and are not shown (⚠)") } else { String::new() });
                match &mut p.texture {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => p.texture = Some(ctx.load_texture("audio-preview", img, egui::TextureOptions::LINEAR)),
                }
                if let (Some(t), None) = (&p.texture, p.on_panel) {
                    let w = ui.available_width().min(360.);
                    let size = t.size_vec2();
                    ui.image((t.id(), egui::vec2(w, w * size.y / size.x.max(1.))));
                }
                if p.live.is_none() && feats.as_ref().is_some_and(|f| k >= f.frames.len()) {
                    stop_preview = true;
                }
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        let tl = &mut app.experiment.timeline;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Modulator chains").strong());
            crate::json_io::menu(ui, "audio-mods", "audio-nodes", &mut tl.mods, &|m: &Vec<crate::audio::Modulator>| if m.len() > 64 { Err("at most 64 chains".into()) } else { Ok(()) });
        });
        theme::note(ui, "Each modulator turns a signal into a parameter change on top of the keyframes. Audio is analysed once per song at the timeline's frame rate, so renders are exact and in sync however long they take; the song is added to timeline MP4s. Playback in the app is silent.");
        ui.horizontal(|ui| {
            ui.label("Song");
            let mut s = tl.audio.clone().unwrap_or_default();
            if ui.add(egui::TextEdit::singleline(&mut s).hint_text("path to .wav / .mp3 / .flac…").desired_width(300.)).changed() {
                tl.audio = (!s.trim().is_empty()).then(|| s.trim().trim_matches('"').to_string());
            }
            if ui.button("Make test song").on_hover_text("Generate a 120 BPM test track (kick, bass, hats, chords, with a breakdown) in desktop/exports").clicked() {
                let path = crate::root().join("test-song-120bpm.wav");
                let seconds = (tl.end as f64 / tl.fps as f64).max(10.);
                match audio::synth_test_song(&path, seconds) {
                    Ok(()) => tl.audio = Some(path.display().to_string()),
                    Err(e) => theme::note(ui, e),
                }
            }
        });
        let features = tl.audio.as_deref().map(|p| audio::features(std::path::Path::new(p), tl.fps));
        match &features {
            Some(Ok(f)) => {
                let frames = (f.seconds * tl.fps as f64).round() as usize;
                ui.horizontal(|ui| {
                    theme::note(ui, format!("{:.1} s = {frames} frames at {} fps", f.seconds, tl.fps));
                    if frames > 0 && tl.end != frames.min(MAX_FRAMES) && ui.small_button("Fit timeline to song").clicked() {
                        tl.end = frames.min(MAX_FRAMES);
                    }
                });
                // Feature strip: one row per channel, playhead marked.
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 70.), egui::Sense::hover());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 3., Color32::from_black_alpha(120));
                let colors = [Color32::GRAY, Color32::from_rgb(255, 120, 80), Color32::from_rgb(120, 220, 120), Color32::from_rgb(120, 170, 255), Color32::from_rgb(255, 220, 90)];
                let n = f.frames.len().max(1);
                let row = rect.height() / 5.;
                for (c, col) in colors.iter().enumerate() {
                    let y0 = rect.top() + row * (c as f32 + 1.);
                    let pts: Vec<egui::Pos2> = (0..rect.width() as usize).map(|x| {
                        let k = x * n / rect.width().max(1.) as usize;
                        egui::pos2(rect.left() + x as f32, y0 - f.frames[k.min(n - 1)][c] * row * 0.9)
                    }).collect();
                    p.add(egui::Shape::line(pts, egui::Stroke::new(1., *col)));
                    p.text(egui::pos2(rect.left() + 3., y0 - row + 1.), egui::Align2::LEFT_TOP, audio::CHANNELS[c], egui::FontId::proportional(9.), *col);
                }
                let x = rect.left() + rect.width() * (tl.frame as f32 / n as f32).min(1.);
                p.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], egui::Stroke::new(1., Color32::WHITE));
            }
            Some(Err(e)) => { ui.colored_label(theme::ERROR, e); }
            None => {}
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label("Presets");
            for (name, mods) in audio::presets() {
                if ui.small_button(name).on_hover_text("Add these modulators").clicked() {
                    tl.mods.extend(mods);
                }
            }
            if ui.small_button("+ Modulator").clicked() {
                tl.mods.push(Default::default());
            }
        });
        let mut remove = None;
        let signals = [(Signal::Level, "level"), (Signal::Bass, "bass"), (Signal::Mid, "mid"), (Signal::Treble, "treble"), (Signal::Beat, "beat"), (Signal::Sine, "sine"), (Signal::Time, "time (s)")];
        let targets = [(Target::ZoomSpeed, "zoom speed (decades/s)"), (Target::PaletteOffset, "palette offset"), (Target::PaletteScale, "palette scale (×2^v)"), (Target::Relief, "relief"), (Target::LightAngle, "light angle (rad)"), (Target::JuliaRe, "Julia c re"), (Target::JuliaIm, "Julia c im"), (Target::Iterations, "iterations (×2^v)"), (Target::ZoomKick, "zoom kick (decades, springs back)"), (Target::Exposure, "VFX exposure (stops)"), (Target::Saturation, "VFX saturation (×2^v)"), (Target::Flash, "VFX flash (0…1)"), (Target::Hue, "VFX hue shift (turns)"), (Target::GlowLow, "glow: dark parts (violet)"), (Target::GlowMid, "glow: mid-tones (cyan)"), (Target::GlowHigh, "glow: bright parts (warm)"), (Target::RippleLow, "ripples: violet waves"), (Target::RippleMid, "ripples: cyan waves"), (Target::Spectrum, "spectrum: 7 bands across structure")];
        let panels = app.experiment.views.len();
        // Node chains: Source → Filter → Smooth → Scale → Target, one row per modulator, with a
        // live meter of the value at the current frame.
        let frame = tl.frame;
        let fps = tl.fps;
        let feats = features.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        for (k, m) in tl.mods.iter_mut().enumerate() {
            let node = |ui: &mut egui::Ui, title: &str, col: Color32, body: &mut dyn FnMut(&mut egui::Ui)| -> egui::Rect {
                egui::Frame::new().fill(Color32::from_black_alpha(90)).stroke(egui::Stroke::new(1., col)).corner_radius(5.).inner_margin(6.).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(title).small().color(col));
                        body(ui);
                    });
                }).response.rect
            };
            let mut rects = vec![];
            let dim = if m.enabled { 1.0 } else { 0.4 };
            let c = |r: u8, g: u8, b: u8| Color32::from_rgb((r as f32 * dim) as u8, (g as f32 * dim) as u8, (b as f32 * dim) as u8);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.;
                rects.push(node(ui, "SOURCE", c(255, 170, 90), &mut |ui| {
                    egui::ComboBox::from_id_salt(("mod-src", k)).width(80.).selected_text(signals.iter().find(|s| s.0 == m.source).map_or("", |s| s.1)).show_ui(ui, |ui| {
                        for (s, l) in signals { ui.selectable_value(&mut m.source, s, l); }
                    });
                    if m.source == Signal::Sine {
                        ui.add(egui::DragValue::new(&mut m.rate).speed(0.01).range(0.001..=50.).suffix(" Hz"));
                    }
                }));
                rects.push(node(ui, "FILTER", c(150, 220, 120), &mut |ui| {
                    ui.add(egui::DragValue::new(&mut m.gate).speed(0.005).range(0.0..=0.95).prefix("gate ")).on_hover_text("Ignore the signal below this level (quiet parts do nothing)");
                    ui.add(egui::DragValue::new(&mut m.curve).speed(0.01).range(0.1..=10.).prefix("curve ")).on_hover_text("signal^curve: >1 reacts only to strong parts, <1 boosts quiet parts");
                    ui.checkbox(&mut m.invert, "invert");
                }));
                rects.push(node(ui, "SMOOTH", c(120, 180, 255), &mut |ui| {
                    ui.add(egui::DragValue::new(&mut m.attack).speed(0.005).range(0.0..=5.).prefix("rise ").suffix(" s")).on_hover_text("Time to follow increases (larger = smoother)");
                    ui.add(egui::DragValue::new(&mut m.release).speed(0.005).range(0.0..=5.).prefix("fall ").suffix(" s")).on_hover_text("Time to settle back (larger = smoother)");
                }));
                rects.push(node(ui, "SCALE", c(200, 140, 255), &mut |ui| {
                    ui.add(egui::DragValue::new(&mut m.amount).speed(0.005).prefix("× ")).on_hover_text("value = offset + amount × signal");
                    ui.add(egui::DragValue::new(&mut m.offset).speed(0.005).prefix("+ "));
                    ui.add(egui::DragValue::new(&mut m.from).speed(0.1).range(0.0..=3600.).prefix("from ").suffix(" s")).on_hover_text("No effect before this time");
                    ui.add(egui::DragValue::new(&mut m.ease).speed(0.05).range(0.0..=120.).prefix("ease ").suffix(" s")).on_hover_text("Fade the chain in over this long after its start (smooth, no jump)");
                }));
                rects.push(node(ui, "TARGET", c(255, 220, 90), &mut |ui| {
                    egui::ComboBox::from_id_salt(("mod-dst", k)).width(150.).selected_text(targets.iter().find(|s| s.0 == m.target).map_or("", |s| s.1)).show_ui(ui, |ui| {
                        for (s, l) in targets { ui.selectable_value(&mut m.target, s, l); }
                    });
                    if m.target.colour_only() {
                        ui.label(egui::RichText::new("colour · live").small().color(Color32::from_rgb(120, 220, 140))).on_hover_text("Only changes colours: previewed live and cheap to render.");
                    } else {
                        ui.label(egui::RichText::new("⚠ needs full render").small().color(Color32::from_rgb(255, 170, 80))).on_hover_text("Changes the image itself (zoom, shape, lighting or palette): not shown in the live preview; every frame must be rendered.");
                    }
                    if matches!(m.target, Target::RippleLow | Target::RippleMid) {
                        ui.add(egui::DragValue::new(&mut m.speed).speed(0.005).range(0.01..=5.).prefix("speed ").suffix(" w/s")).on_hover_text("How fast rings travel outward (view widths per second)");
                        ui.add(egui::DragValue::new(&mut m.fade).speed(0.01).range(0.05..=10.).prefix("fade ").suffix(" s")).on_hover_text("How long a ring lasts before fading");
                    }
                    let label = m.panel.map_or("all panels".to_string(), |p| format!("panel {}", p + 1));
                    egui::ComboBox::from_id_salt(("mod-panel", k)).width(150.).selected_text(label).show_ui(ui, |ui| {
                        ui.selectable_value(&mut m.panel, None, "all panels");
                        for p in 0..panels { ui.selectable_value(&mut m.panel, Some(p), format!("panel {}", p + 1)); }
                    });
                }));
                ui.vertical(|ui| {
                    ui.checkbox(&mut m.enabled, "on");
                    if ui.small_button("✕").on_hover_text("Remove this chain").clicked() { remove = Some(k); }
                    // Live value at the current frame.
                    let v = feats.as_ref().filter(|f| f.fps == fps).map(|f| m.offset + m.amount * audio::smoothed(m, f, frame.min(f.frames.len().saturating_sub(1)))[frame.min(f.frames.len().saturating_sub(1))]);
                    if let Some(v) = v {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(60., 8.), egui::Sense::hover());
                        ui.painter().rect_filled(r, 2., Color32::from_black_alpha(120));
                        let fill = ((v - m.offset) / m.amount.abs().max(1e-9)).abs().clamp(0., 1.) as f32;
                        ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(r.width() * fill, r.height())), 2., Color32::from_rgb(255, 220, 90));
                        ui.small(format!("{v:+.3}"));
                    }
                });
            });
            // Wires between the nodes.
            let p = ui.painter();
            for w in rects.windows(2) {
                let (a, b) = (w[0].right_center(), w[1].left_center());
                let ctrl = (b.x - a.x) * 0.5;
                p.add(egui::epaint::CubicBezierShape::from_points_stroke([a, a + egui::vec2(ctrl, 0.), b - egui::vec2(ctrl, 0.), b], false, Color32::TRANSPARENT, egui::Stroke::new(2., Color32::from_rgba_unmultiplied(200, 210, 230, (180. * dim) as u8))));
                p.circle_filled(a, 3., Color32::from_gray(220));
                p.circle_filled(b, 3., Color32::from_gray(220));
            }
            ui.add_space(6.);
        }
        if let Some(k) = remove { tl.mods.remove(k); }
        if !tl.mods.is_empty() {
            theme::note(ui, "Scrub or play the timeline to preview (cached preview frames are rebuilt when modulators change). Zoom speed accumulates from frame 0, so it works with or without keyframes.");
        }
        });
    AudioActions { start: start_preview, stop: stop_preview, detach: toggle_detach }
}
/// Audio nodes drawn inside an editor panel (like the Network view).
pub fn audio_view(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, i: usize, rect: egui::Rect) {
    ui.painter_at(rect).rect_filled(rect, 0., theme::BG);
    let mut close = false;
    let mut window = false;
    let mut acts = AudioActions::default();
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(10.)).id_salt(("audio-view", i)), |ui| {
        ui.horizontal(|ui| {
            ui.heading("♫ Audio");
            if ui.button("✕ Close view").clicked() {
                close = true;
            }
            if ui.button("⧉ As window").on_hover_text("Show the audio controls as a floating window instead, and give this panel back to the image").clicked() {
                window = true;
            }
        });
        ui.separator();
        acts = audio_body(app, ui, ctx, rect.height() - 40., None);
    });
    acts.apply(app);
    if close || window {
        app.panels[i].audio_view = false;
        if !window && !app.audio_window {
            app.audio_preview = None;
        }
    }
    if window {
        app.audio_window = true;
    }
}
/// Start the live colour preview: render the active panel once (without its post effects) at
/// preview size, then play the song from the current frame.
pub fn start_audio_preview(app: &mut App) {
    {
        let i = app.active;
        let mut v = app.experiment.views[i].clone();
        v.fx = Default::default();
        let canvas = app.panels[i].canvas;
        let on_panel = app.audio_on_panel;
        let w = if on_panel { canvas[0].clamp(160, 2560) } else { canvas[0].clamp(160, 960) };
        let h = (w * canvas[1] / canvas[0].max(1)).max(90);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(panel_image_keyed(&v, [w, h], &AtomicBool::new(false)));
        });
        let (live, status) = if app.audio_live {
            match crate::audio::capture_from(app.audio_source.as_ref()) {
                Ok(input) => (Some((input, crate::audio::LiveAnalyzer::default())), "Rendering the base frame…".to_string()),
                Err(e) => (None, format!("Audio capture failed: {e}")),
            }
        } else {
            (None, "Rendering the base frame…".to_string())
        };
        if app.audio_live && live.is_none() {
            app.audio_preview = Some(AudioPreview { base: None, rx: None, player: None, started: std::time::Instant::now(), start_frame: 0, texture: None, status, live: None, history: vec![], on_panel: None });
            return;
        }
        app.audio_preview = Some(AudioPreview { base: None, rx: Some(rx), player: None, started: std::time::Instant::now(), start_frame: app.experiment.timeline.frame, texture: None, status, live, history: vec![], on_panel: on_panel.then_some(i) });
    }
}
