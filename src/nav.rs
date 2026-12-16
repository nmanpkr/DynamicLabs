//! Camera navigation: Orbit, Pan and Free Flight.
//!
//! The persisted camera is unchanged (yaw, pitch, zoom, pan, and for perspective a focus point
//! `fly_target` with the eye `eye_distance` in front of it). Free Flight keeps the *eye* fixed
//! while looking around, and moves the eye relative to the view direction, so it behaves like
//! flying through the scene rather than orbiting a locked target. Moving the camera never
//! resamples the source; it only changes how the existing samples are viewed.
use crate::{View, bulb, visual};
use eframe::egui::{self, Key, Pos2, Vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Mode {
    #[default]
    Orbit,
    Pan,
    Fly,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Orbit => "Orbit",
            Mode::Pan => "Pan",
            Mode::Fly => "Free flight",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "orbit" => Some(Mode::Orbit),
            "pan" => Some(Mode::Pan),
            "fly" | "flight" | "free_flight" | "free flight" => Some(Mode::Fly),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Radians per pixel of mouse movement in free flight.
    pub look_sensitivity: f64,
    /// Flight speed as a multiple of the scene's focus distance per second.
    pub speed: f64,
    pub invert_y: bool,
    /// Radians per pixel of drag when orbiting.
    pub orbit_sensitivity: f64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            look_sensitivity: 0.0025,
            speed: 0.5,
            invert_y: false,
            orbit_sensitivity: 0.01,
        }
    }
}
impl Settings {
    pub fn sanitize(&mut self) {
        self.look_sensitivity = finite_or(self.look_sensitivity, 0.0025).clamp(0.0002, 0.02);
        self.speed = finite_or(self.speed, 0.5).clamp(0.005, 50.);
        self.orbit_sensitivity = finite_or(self.orbit_sensitivity, 0.01).clamp(0.001, 0.05);
    }
}
fn finite_or(x: f64, d: f64) -> f64 {
    if x.is_finite() { x } else { d }
}

/// Per-panel transient navigation state (not saved with experiments).
#[derive(Default)]
pub struct State {
    pub drag: Option<(Pos2, DragKind)>,
    /// Mouse is captured for free-flight look.
    pub captured: bool,
    /// Skip the first raw motion after capture, which can contain the jump to the grab point.
    pub settle: u8,
    pub moving: bool,
    pub last_interaction: Option<f64>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragKind {
    Orbit,
    Pan,
    Look,
}

pub fn camera_is_3d(v: &View) -> bool {
    v.three_d && v.visual.dimensions >= 3
}
/// The mode that actually applies: 2D data or a 2D camera can only be panned, and free flight
/// needs a perspective camera.
pub fn effective(mode: Mode, v: &View) -> Mode {
    if !camera_is_3d(v) {
        Mode::Pan
    } else if mode == Mode::Fly && !v.visual.perspective {
        Mode::Orbit
    } else {
        mode
    }
}

/// Inverse of `visual::camera` (a pure rotation): camera space → world space.
pub fn to_world(q: [f64; 3], v: &View) -> [f64; 3] {
    let (sp, cp) = v.pitch.sin_cos();
    let y = cp * q[1] + sp * q[2];
    let z = -sp * q[1] + cp * q[2];
    let (sy, cy) = v.yaw.sin_cos();
    [cy * q[0] - sy * z, y, sy * q[0] + cy * z]
}
pub fn eye(v: &View) -> [f64; 3] {
    let back = to_world([0., 0., v.visual.eye_distance], v);
    std::array::from_fn(|k| v.visual.fly_target[k] + back[k])
}
pub fn forward(v: &View) -> [f64; 3] {
    to_world([0., 0., -1.], v)
}

/// Rotate the view direction around a fixed eye.
pub fn look(v: &mut View, dyaw: f64, dpitch: f64) {
    let e = eye(v);
    v.yaw += dyaw;
    let next = v.pitch + dpitch;
    // Keep away from the poles to avoid an upside-down flip, but never snap a camera that is
    // already outside that range (old orbit cameras can have any pitch).
    v.pitch = if v.pitch.abs() <= 1.55 {
        next.clamp(-1.55, 1.55)
    } else {
        next
    };
    let back = to_world([0., 0., v.visual.eye_distance], v);
    v.visual.fly_target = std::array::from_fn(|k| e[k] - back[k]);
}

/// Move the eye (and focus point) by camera-relative amounts: forward, right, world-up.
pub fn translate(v: &mut View, forward_amount: f64, right_amount: f64, up_amount: f64) {
    let f = forward(v);
    let r = to_world([1., 0., 0.], v);
    for k in 0..3 {
        v.visual.fly_target[k] += f[k] * forward_amount + r[k] * right_amount;
    }
    v.visual.fly_target[1] += up_amount;
}

/// Enter perspective at the current orthographic framing without a visible jump in scale:
/// the focus point becomes the screen-centre point, and zoom compensates for perspective.
pub fn enable_perspective(v: &mut View, d: &crate::math::Dataset) {
    if v.visual.perspective {
        return;
    }
    let pan_scale = 1.;
    let center_cam = [-v.pan[0] * pan_scale, -v.pan[1] * pan_scale, 0.];
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in v.visual.project(d, &v.transform) {
        if p.iter().all(|x| x.is_finite()) {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    let size = if lo[0].is_finite() {
        bulb::dot(bulb::sub(hi, lo), bulb::sub(hi, lo)).sqrt()
    } else {
        2.
    };
    v.visual.fly_target = to_world(center_cam, v);
    v.visual.eye_distance = (size.max(1e-6) * 1.4).clamp(1e-9, 1e6);
    // screen scale for the focus plane is 3 / distance; keep apparent size equal.
    v.zoom = (v.zoom * v.visual.eye_distance / 3.).clamp(1e-5, 1e8);
    v.pan = [0.; 2];
    v.visual.perspective = true;
}

pub fn reset(v: &mut View, d: &crate::math::Dataset) {
    v.yaw = 0.5;
    v.pitch = 0.4;
    v.zoom = 1.;
    v.pan = [0.; 2];
    visual::fit(v, d);
}

/// Zoom so that the world point under `cursor` stays under the cursor.
pub fn zoom_at(v: &mut View, rect: egui::Rect, cursor: Pos2, factor: f64) {
    let scale = rect.width().min(rect.height()) as f64 * 0.26 * v.zoom;
    let next_zoom = (v.zoom * factor).clamp(1e-5, 1e8);
    let next_scale = rect.width().min(rect.height()) as f64 * 0.26 * next_zoom;
    let dx = (cursor.x - rect.center().x) as f64;
    let dy = (rect.center().y - cursor.y) as f64;
    // screen = centre + (p + pan) * scale  ⇒  keep (d/scale - pan) fixed.
    let u = [dx / scale - v.pan[0], dy / scale - v.pan[1]];
    v.zoom = next_zoom;
    v.pan = [dx / next_scale - u[0], dy / next_scale - u[1]];
}

pub struct Input<'a> {
    pub events: &'a [egui::Event],
    pub rect: egui::Rect,
    pub can_start: bool,
    pub hovered: bool,
    pub keyboard: bool,
    pub dt: f64,
    pub raw_motion: Option<Vec2>,
    pub scroll: f32,
    pub pointer: Option<Pos2>,
    pub modifiers: egui::Modifiers,
    pub keys_down: KeysDown,
}
#[derive(Default, Clone, Copy)]
pub struct KeysDown {
    pub w: bool,
    pub a: bool,
    pub s: bool,
    pub d: bool,
    pub q: bool,
    pub e: bool,
    pub space: bool,
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
}
impl KeysDown {
    pub fn read(i: &egui::InputState) -> Self {
        Self {
            w: i.key_down(Key::W),
            a: i.key_down(Key::A),
            s: i.key_down(Key::S),
            d: i.key_down(Key::D),
            q: i.key_down(Key::Q),
            e: i.key_down(Key::E),
            space: i.key_down(Key::Space),
            left: i.key_down(Key::ArrowLeft),
            right: i.key_down(Key::ArrowRight),
            up: i.key_down(Key::ArrowUp),
            down: i.key_down(Key::ArrowDown),
        }
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct Outcome {
    pub changed: bool,
    /// Request to capture the mouse (free flight click).
    pub capture: bool,
    pub clicked_without_drag: bool,
}

/// Process one frame of navigation input for a viewport.
pub fn handle(
    mode: Mode,
    settings: &Settings,
    view: &mut View,
    state: &mut State,
    input: &Input,
) -> Outcome {
    let mode = effective(mode, view);
    let mut out = Outcome::default();
    let mut drag_distance = 0f32;
    for event in input.events {
        match event {
            egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                modifiers,
            } if input.can_start && input.rect.contains(*pos) && !state.captured => {
                let kind = match (mode, button, modifiers.shift) {
                    (Mode::Fly, egui::PointerButton::Secondary, _) => Some(DragKind::Look),
                    (Mode::Fly, egui::PointerButton::Primary, true) => Some(DragKind::Pan),
                    (Mode::Fly, egui::PointerButton::Primary, false) => Some(DragKind::Look),
                    (_, egui::PointerButton::Middle, _) => Some(DragKind::Pan),
                    (_, egui::PointerButton::Secondary, _) => Some(DragKind::Pan),
                    (Mode::Orbit, egui::PointerButton::Primary, false) => Some(DragKind::Orbit),
                    (_, egui::PointerButton::Primary, _) => Some(DragKind::Pan),
                    _ => None,
                };
                state.drag = kind.map(|k| (*pos, k));
            }
            egui::Event::PointerMoved(pos) => {
                if let Some((previous, kind)) = state.drag {
                    let delta = *pos - previous;
                    // Ignore pathological jumps (focus changes, remote desktop glitches).
                    if delta.length() < 400. {
                        drag_distance += delta.length();
                        out.changed |= apply_drag(kind, delta, settings, view, input.rect);
                    }
                    state.drag = Some((*pos, kind));
                }
            }
            egui::Event::PointerButton { pressed: false, .. } => {
                state.drag = None;
            }
            egui::Event::PointerGone => state.drag = None,
            _ => {}
        }
    }
    let _ = drag_distance;
    // Wheel: zoom toward the cursor, or adjust flight speed in free flight.
    if input.hovered && input.scroll != 0. {
        if mode == Mode::Fly {
            // handled by the caller (speed is a preference); report as no camera change.
        } else if let Some(cursor) = input.pointer {
            zoom_at(
                view,
                input.rect,
                cursor,
                (input.scroll as f64 * 0.003).exp(),
            );
            out.changed = true;
        }
    }
    if mode == Mode::Fly {
        if state.captured {
            if let Some(m) = input.raw_motion {
                if state.settle > 0 {
                    state.settle -= 1;
                } else if m.length() < 300. {
                    let invert = if settings.invert_y { -1. } else { 1. };
                    look(
                        view,
                        m.x as f64 * settings.look_sensitivity,
                        m.y as f64 * settings.look_sensitivity * invert,
                    );
                    out.changed |= m.length_sq() > 0.;
                }
            }
        }
        if input.keyboard {
            let k = input.keys_down;
            let axis = |a: bool, b: bool| (a as i32 - b as i32) as f64;
            let f = axis(k.w, k.s);
            let r = axis(k.d, k.a);
            let u = axis(k.e || k.space, k.q);
            let mut boost = 1.;
            if input.modifiers.shift {
                boost *= 4.;
            }
            if input.modifiers.alt {
                boost *= 0.25;
            }
            let step = settings.speed * view.visual.eye_distance * input.dt * boost;
            if f != 0. || r != 0. || u != 0. {
                translate(view, f * step, r * step, u * step);
                out.changed = true;
            }
            let turn = 1.4 * input.dt;
            let yaw = axis(k.right, k.left);
            let pitch = axis(k.down, k.up);
            if yaw != 0. || pitch != 0. {
                look(view, yaw * turn, pitch * turn);
                out.changed = true;
            }
        }
    }
    state.moving = out.changed;
    out
}

fn apply_drag(
    kind: DragKind,
    delta: Vec2,
    settings: &Settings,
    view: &mut View,
    rect: egui::Rect,
) -> bool {
    if delta.length_sq() == 0. {
        return false;
    }
    match kind {
        DragKind::Orbit => {
            view.yaw += delta.x as f64 * settings.orbit_sensitivity;
            view.pitch += delta.y as f64 * settings.orbit_sensitivity;
        }
        DragKind::Look => {
            let invert = if settings.invert_y { -1. } else { 1. };
            look(
                view,
                delta.x as f64 * settings.look_sensitivity,
                delta.y as f64 * settings.look_sensitivity * invert,
            );
        }
        DragKind::Pan => {
            let scale = rect.width().min(rect.height()) as f64 * 0.26 * view.zoom;
            view.pan[0] += delta.x as f64 / scale;
            view.pan[1] -= delta.y as f64 / scale;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fly_view() -> View {
        let mut v = View::default();
        v.visual.perspective = true;
        v.visual.eye_distance = 3.;
        v.visual.fly_target = [0.2, -0.1, 0.4];
        v.yaw = 0.7;
        v.pitch = 0.3;
        v
    }
    fn input<'a>(events: &'a [egui::Event], keys: KeysDown) -> Input<'a> {
        Input {
            events,
            rect: egui::Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.)),
            can_start: true,
            hovered: true,
            keyboard: true,
            dt: 0.1,
            raw_motion: None,
            scroll: 0.,
            pointer: Some(Pos2::new(200., 200.)),
            modifiers: egui::Modifiers::NONE,
            keys_down: keys,
        }
    }
    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
    }
    #[test]
    fn world_transform_inverts_camera_rotation() {
        let v = fly_view();
        let p = [0.3, -1.2, 2.5];
        assert!(close(to_world(visual::camera(p, &v), &v), p));
    }
    #[test]
    fn looking_around_keeps_the_eye_fixed() {
        let mut v = fly_view();
        let before = eye(&v);
        look(&mut v, 0.8, -0.4);
        assert!(close(eye(&v), before));
        // The point straight ahead is now projected at the screen centre.
        let ahead: [f64; 3] = std::array::from_fn(|k| before[k] + forward(&v)[k] * 2.);
        let r = egui::Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.));
        let s = visual::screen(ahead, &v, r).unwrap();
        assert!((s - r.center()).length() < 1e-3);
    }
    #[test]
    fn pitch_is_limited_without_snapping_old_cameras() {
        let mut v = fly_view();
        look(&mut v, 0., 10.);
        assert!(v.pitch <= 1.55);
        v.pitch = 2.5;
        look(&mut v, 0., 0.1);
        assert!((v.pitch - 2.6).abs() < 1e-12);
    }
    #[test]
    fn w_moves_along_view_direction_and_d_strafes_right() {
        let mut v = fly_view();
        let start = eye(&v);
        let f = forward(&v);
        let keys = KeysDown {
            w: true,
            ..Default::default()
        };
        let mut st = State::default();
        let out = handle(
            Mode::Fly,
            &Settings::default(),
            &mut v,
            &mut st,
            &input(&[], keys),
        );
        assert!(out.changed);
        let moved = bulb::sub(eye(&v), start);
        let len = bulb::dot(moved, moved).sqrt();
        assert!(len > 0. && (bulb::dot(moved, f) / len - 1.).abs() < 1e-9);
        // Yaw/pitch untouched by translation.
        assert_eq!((v.yaw, v.pitch), (0.7, 0.3));
        let start = eye(&v);
        let keys = KeysDown {
            d: true,
            ..Default::default()
        };
        handle(
            Mode::Fly,
            &Settings::default(),
            &mut v,
            &mut st,
            &input(&[], keys),
        );
        let moved = bulb::sub(eye(&v), start);
        let right = to_world([1., 0., 0.], &v);
        assert!(bulb::dot(moved, right) > 0. && bulb::dot(moved, forward(&v)).abs() < 1e-9);
    }
    #[test]
    fn keyboard_focus_elsewhere_blocks_flight_keys() {
        let mut v = fly_view();
        let before = v.clone();
        let keys = KeysDown {
            w: true,
            a: true,
            ..Default::default()
        };
        let mut i = input(&[], keys);
        i.keyboard = false;
        let out = handle(
            Mode::Fly,
            &Settings::default(),
            &mut v,
            &mut State::default(),
            &i,
        );
        assert!(!out.changed);
        assert_eq!(v.visual.fly_target, before.visual.fly_target);
    }
    #[test]
    fn modes_degrade_safely_and_drags_do_the_named_thing() {
        let mut v = View::default();
        v.three_d = false;
        assert_eq!(effective(Mode::Orbit, &v), Mode::Pan);
        v.three_d = true;
        assert_eq!(effective(Mode::Fly, &v), Mode::Orbit);
        let events = [
            egui::Event::PointerButton {
                pos: Pos2::new(100., 100.),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerMoved(Pos2::new(140., 100.)),
            egui::Event::PointerButton {
                pos: Pos2::new(140., 100.),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let (yaw, pan) = (v.yaw, v.pan);
        let mut st = State::default();
        handle(
            Mode::Pan,
            &Settings::default(),
            &mut v,
            &mut st,
            &input(&events, KeysDown::default()),
        );
        assert_eq!(v.yaw, yaw);
        assert!(v.pan[0] > pan[0]);
        handle(
            Mode::Orbit,
            &Settings::default(),
            &mut v,
            &mut st,
            &input(&events, KeysDown::default()),
        );
        assert!((v.yaw - yaw - 0.4).abs() < 1e-9);
        // A huge jump within one move is ignored.
        let jump = [
            events[0].clone(),
            egui::Event::PointerMoved(Pos2::new(5000., 100.)),
        ];
        let yaw = v.yaw;
        handle(
            Mode::Orbit,
            &Settings::default(),
            &mut v,
            &mut st,
            &input(&jump, KeysDown::default()),
        );
        assert_eq!(v.yaw, yaw);
    }
    #[test]
    fn wheel_zoom_keeps_point_under_cursor() {
        let mut v = View::default();
        v.three_d = false;
        v.visual.dimensions = 2;
        let r = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let cursor = Pos2::new(450., 120.);
        let world = [0.37, 0.52, 0.];
        // Move the camera so that `world` is under the cursor, then zoom.
        let s = visual::screen(world, &v, r).unwrap();
        let scale = r.width().min(r.height()) as f64 * 0.26 * v.zoom;
        v.pan[0] += (cursor.x - s.x) as f64 / scale;
        v.pan[1] -= (cursor.y - s.y) as f64 / scale;
        zoom_at(&mut v, r, cursor, 3.);
        let after = visual::screen(world, &v, r).unwrap();
        assert!((after - cursor).length() < 1e-2);
    }
    #[test]
    fn entering_perspective_keeps_centre_and_scale() {
        let mut v = View::default();
        v.settings.source = crate::math::Source::Lissajous;
        v.settings.resolution = 16;
        v.transform.axes = [2, 3, 8];
        let d = crate::math::generate(&v.settings).unwrap();
        visual::fit(&mut v, &d);
        let r = egui::Rect::from_min_size(Pos2::ZERO, Vec2::splat(500.));
        let centre_world = to_world([-v.pan[0], -v.pan[1], 0.], &v);
        let probe = to_world([-v.pan[0] + 0.3, -v.pan[1], 0.], &v);
        let a = visual::screen(probe, &v, r).unwrap();
        enable_perspective(&mut v, &d);
        assert!((visual::screen(centre_world, &v, r).unwrap() - r.center()).length() < 1e-3);
        let b = visual::screen(probe, &v, r).unwrap();
        assert!((a - b).length() < 1e-2);
    }
}
