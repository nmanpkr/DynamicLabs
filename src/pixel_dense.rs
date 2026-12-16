//! Screen-sized sampling for independent two-coordinate loop generators.
//! The editable graph stays untouched; only a render-local copy of its domain changes.
use crate::{View, math::Dataset, nodes::{Graph, Op}};
use eframe::egui::{self, ColorImage};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc};

#[derive(Default)]
pub struct State {
    rx: Option<mpsc::Receiver<(String, Result<ColorImage, String>)>>,
    requested: String,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
}
impl State {
    pub fn draw(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: egui::Rect,
        view: &View, data: &Dataset, size: [usize; 2]) {
        let key = format!("{}|{size:?}|{}", serde_json::to_string(view).unwrap(), data.rows.len());
        if let Some(rx) = &self.rx {
            if let Ok((done, result)) = rx.try_recv() {
                self.rx = None;
                // Never install a stale camera/timeline result.
                if done == key {
                    match result {
                        Ok(image) => {
                            if let Some(t) = &mut self.texture { t.set(image, egui::TextureOptions::NEAREST); }
                            else { self.texture = Some(ctx.load_texture("pixel-dense", image, egui::TextureOptions::NEAREST)); }
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                } else { self.requested.clear(); }
            }
        }
        // At most one worker per panel. Rapid navigation replaces the pending request,
        // rather than launching a thread for every wheel event.
        if self.rx.is_none() && self.requested != key {
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            self.requested = key.clone();
            let (v, data, ctx) = (view.clone(), data.clone(), ctx.clone());
            std::thread::spawn(move || {
                let result = render(&v, size, &AtomicBool::new(false)).map(|image| image.unwrap_or_else(||
                    crate::render3d::render_scene(&data, &v.settings, &v, size, 1)));
                let _ = tx.send((key, result));
                ctx.request_repaint();
            });
        }
        if let Some(t) = &self.texture {
            painter.image(t.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)), egui::Color32::WHITE);
        }
        if self.rx.is_some() {
            painter.text(rect.left_top() + egui::vec2(10., 10.), egui::Align2::LEFT_TOP,
                "Sampling visible pixels…", egui::FontId::proportional(12.), crate::theme::MUTED);
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if let Some(e) = &self.error {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, e,
                egui::FontId::proportional(13.), crate::theme::ERROR);
        }
    }
}

fn plane_mapping(v: &View) -> bool {
    if v.three_d || v.visual.dimensions != 2 || v.visual.spatial_morph.is_some() { return false; }
    let t = &v.transform;
    if !t.graph.enabled {
        return t.axes[..2] == [0, 1] && !t.normalize && !t.log && !t.polar
            && t.rotation == 0. && t.scale[..2] == [1., 1.] && t.shift[..2] == [0., 0.];
    }
    let Some(out) = t.graph.output() else { return false; };
    (0..2).all(|axis| t.graph.links.iter().find(|l| l.to == (out.id, axis))
        .and_then(|l| t.graph.nodes.iter().find(|n| n.id == l.from.0 && l.from.1 == 0))
        .is_some_and(|n| n.op == Op::Field && n.param(0) == axis as f64))
}

/// Recognize an independent pixel loop by its wiring, not experiment-specific IDs.
/// Only the coordinate expression and private loop-count constant are replaced.
fn domain(g: &Graph) -> Option<(u32, u32, String, String, String)> {
    let emits: Vec<_> = g.nodes.iter().filter(|n| n.op == Op::Emit).collect();
    let [emit] = emits.as_slice() else { return None; };
    let x = g.links.iter().find(|l| l.to == (emit.id, 0))?.from;
    let y = g.links.iter().find(|l| l.to == (emit.id, 1))?.from;
    if x.0 != y.0 || x.1 == y.1 { return None; }
    let coords = g.nodes.iter().find(|n| n.id == x.0 && n.op == Op::Expression)?;
    // A regular raster expression has precisely two assigned coordinates and one index.
    // Reject other programs instead of changing their mathematical meaning.
    let outputs = coords.output_names();
    if outputs.len() != 3 || ![1, 2].contains(&x.1) || ![1, 2].contains(&y.1)
        || !coords.text.contains("mod(") || !coords.text.contains("floor(") { return None; }
    let inputs = coords.input_names();
    if inputs.len() != 5 { return None; }
    let index = g.links.iter().find(|l| l.to == (coords.id, 4))?.from;
    let lp = g.nodes.iter().find(|n| n.id == index.0 && n.op == Op::LoopStart)?;
    if index.1 != 0 || !lp.loop_decl().1.is_empty() { return None; }
    let count = g.links.iter().find(|l| l.to == (lp.id, 0))?.from;
    let c = g.nodes.iter().find(|n| n.id == count.0 && n.op == Op::Constant)?;
    if count.1 != 0 || g.links.iter().filter(|l| l.from == count).count() != 1 { return None; }
    Some((coords.id, c.id, outputs[x.1].clone(), outputs[y.1].clone(), inputs[4].clone()))
}

pub fn render(v: &View, size: [usize; 2], cancel: &AtomicBool) -> Result<Option<ColorImage>, String> {
    if !v.visual.pixel_dense || !plane_mapping(v) { return Ok(None); }
    let Some(original) = &v.settings.generator else { return Ok(None); };
    let Some((coords, count, x, y, idx)) = domain(original) else { return Ok(None); };
    let [w, h] = size;
    if w == 0 || h == 0 || w.checked_mul(h).is_none_or(|n| n > 4_000_000) {
        return Err("Pixel dense supports up to 4 million pixels per panel.".into());
    }
    if cancel.load(Ordering::Relaxed) { return Err("Cancelled".into()); }
    let scale = w.min(h) as f64 * 0.26 * v.zoom;
    let dx = 1. / scale;
    let left = -(w as f64) * 0.5 / scale - v.pan[0];
    let top = h as f64 * 0.5 / scale - v.pan[1];
    let mut g = (**original).clone();
    let n = g.nodes.iter_mut().find(|n| n.id == coords).unwrap();
    // Preserve assignment order because links address output pins by position.
    let names = n.output_names();
    let ex = format!("{left:.17e}+(mod({idx},{w})+0.5)*{dx:.17e}");
    let ey = format!("{top:.17e}-(floor({idx}/{w})+0.5)*{dx:.17e}");
    n.text = names[1..].iter().map(|name| format!("set {name}={}\n", if *name == x { &ex } else { &ey })).collect::<String>() + &x;
    debug_assert!(names.contains(&y));
    g.nodes.iter_mut().find(|n| n.id == count).unwrap().params[0] = (w * h) as f64;
    let data = g.generate_dataset_with(v.settings.runner)?;
    if cancel.load(Ordering::Relaxed) { return Err("Cancelled".into()); }
    if data.rows.len() != w * h { return Err("Pixel loop must emit exactly one sample per pixel.".into()); }
    // Validate actual emit order/coordinates too: nested loops, filtering, and unusual
    // control flow must never silently become a scrambled image.
    for (i, row) in data.rows.iter().enumerate() {
        let expected = [left + (i % w) as f64 * dx + 0.5 * dx, top - (i / w) as f64 * dx - 0.5 * dx];
        if (0..2).any(|a| !row.fields[a].is_finite() || (row.fields[a] - expected[a]).abs() > dx.abs() * 1e-5) {
            return Err("Pixel loop must emit in raster order with its original coordinate fields.".into());
        }
    }
    let colours = v.transform.graph_colors(&data);
    let pixels = data.rows.iter().enumerate().map(|(i, row)| {
        let c = crate::visual::sample_color_with(row, v, colours.as_ref().map(|(c, id)| (c[i], *id)));
        let bg = v.visual.background;
        let a = c.a() as f32 / 255.;
        egui::Color32::from_rgb((c.r() as f32 + bg[0] as f32 * (1. - a)).min(255.) as u8,
            (c.g() as f32 + bg[1] as f32 * (1. - a)).min(255.) as u8,
            (c.b() as f32 + bg[2] as f32 * (1. - a)).min(255.) as u8)
    }).collect();
    Ok(Some(ColorImage::new(size, pixels)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field() -> View {
        let mut b = crate::programs::B::default();
        let count = b.k(12.);
        let (lp, end) = b.lp("pixels", count, &[]);
        let coords = b.ex("set $u=mod($index,4)\nset $v=floor($index/4)\n$u", &[("index", (lp, 0))]);
        let (x, y) = (b.o(coords, "u"), b.o(coords, "v"));
        let zero = b.k(0.);
        let emit = b.emit([Some(x), Some(y), None, None, None, None, None, None, Some(x), None], zero, None, false);
        let next = b.ex("1+0*$after", &[("after", emit)]);
        b.link((next, 0), (end, 0));
        let mut v = View::default();
        v.visual.pixel_dense = true;
        v.visual.dimensions = 2;
        v.three_d = false;
        v.settings.source = crate::math::Source::Null;
        v.settings.runner = crate::program::Runner::Vm;
        v.settings.generator = Some(Box::new(b.g));
        v.transform = Default::default();
        v.transform.color = 8;
        v.pan = [0., 0.];
        v.zoom = 1.;
        v
    }
    #[test]
    fn pixels_use_camera_coordinates_and_preserve_editable_graph() {
        let mut v = field();
        let original = v.settings.generator.clone();
        let size = [7, 5];
        let image = render(&v, size, &AtomicBool::new(false)).unwrap().unwrap();
        for (i, &actual) in image.pixels.iter().enumerate() {
            let x = ((i % size[0]) as f64 + 0.5 - size[0] as f64 * 0.5) / (5. * 0.26);
            let row = crate::math::Sample { fields: [0., 0., 0., 0., 0., 0., 0., 0., x, 0.], status: "" };
            assert_eq!(actual, crate::visual::sample_color_with(&row, &v, None));
        }
        v.pan = [0.2, -0.1]; v.zoom = 3.;
        let zoomed = render(&v, size, &AtomicBool::new(false)).unwrap().unwrap();
        assert_ne!(image.pixels, zoomed.pixels);
        assert_eq!(v.settings.generator, original);
        v.settings.runner = crate::program::Runner::NativeJit;
        assert_eq!(render(&v, size, &AtomicBool::new(false)).unwrap().unwrap().pixels, zoomed.pixels);
    }
    #[test]
    fn unrelated_programs_and_nonplanar_mappings_are_not_rewritten() {
        let mut v = field();
        v.transform.rotation = 0.3;
        assert!(render(&v, [8, 6], &AtomicBool::new(false)).unwrap().is_none());
        v.transform.rotation = 0.;
        let g = v.settings.generator.as_mut().unwrap();
        g.nodes.iter_mut().find(|n| n.op == Op::Expression).unwrap().text = "set $u=$index\nset $v=0\n$u".into();
        assert!(render(&v, [8, 6], &AtomicBool::new(false)).unwrap().is_none());
    }
    #[test]
    fn appearance_round_trips_and_old_setups_default_to_points() {
        let v = field();
        let mut value = serde_json::to_value(&v).unwrap();
        let restored: View = serde_json::from_value(value.clone()).unwrap();
        assert!(restored.visual.pixel_dense);
        value["visual"].as_object_mut().unwrap().remove("pixel_dense");
        let old: View = serde_json::from_value(value).unwrap();
        assert!(!old.visual.pixel_dense);
    }
}
