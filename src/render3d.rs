//! Depth-buffered triangle/line/point rasterization, presented as a wgpu texture by egui.
use crate::{
    View,
    bulb::{dot, unit},
    visual::{Primitive, camera},
};
use eframe::egui::{Color32, ColorImage, Pos2};
pub fn lit(color: Color32, normal: [f64; 3], view: &View) -> Color32 {
    if !view.visual.lighting || !view.three_d || view.visual.dimensions < 3 {
        return color;
    }
    let n = unit(camera(normal, view));
    let (s, c) = view.visual.light_azimuth.sin_cos();
    let (se, ce) = view.visual.light_elevation.sin_cos();
    let light = [s * ce, se, c * ce];
    let diffuse = dot(n, light).max(0.);
    let half = unit([light[0], light[1], light[2] + 1.]);
    let spec = dot(n, half).max(0.).powf(36.) * view.visual.specular as f64;
    let intensity = view.visual.ambient as f64 + (1. - view.visual.ambient as f64) * diffuse;
    let rgba = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(
        (rgba[0] as f64 * intensity + spec * 255.).clamp(0., 255.) as u8,
        (rgba[1] as f64 * intensity + spec * 255.).clamp(0., 255.) as u8,
        (rgba[2] as f64 * intensity + spec * 255.).clamp(0., 255.) as u8,
        rgba[3],
    )
}
/// Render a scene at `size`, optionally supersampled `k`×`k` and box-filtered down (final
/// renders). Point radii and line widths scale with `k` so the result matches the preview.
pub fn render_scene(
    data: &crate::math::Dataset,
    cfg: &crate::math::Settings,
    view: &View,
    size: [usize; 2],
    k: usize,
) -> ColorImage {
    let k = k.clamp(1, 4);
    let (w, h) = (size[0] * k, size[1] * k);
    let mut v = view.clone();
    v.visual.point_size *= k as f32;
    v.visual.line_width *= k as f32;
    let rect =
        eframe::egui::Rect::from_min_size(Pos2::ZERO, eframe::egui::vec2(w as f32, h as f32));
    let (_, items) = crate::visual::scene(data, cfg, &v, rect);
    let mut buffer = Buffer::new(w, h, view.visual.background);
    if view.visual.pixel_dense { buffer.draw_pixels(&items); } else { buffer.draw(&items); }
    buffer.apply_fog(view.visual.fog, view.visual.background);
    if k == 1 {
        return buffer.image;
    }
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let mut acc = [0u32; 3];
            for sy in 0..k {
                for sx in 0..k {
                    let c = buffer.image.pixels[(y * k + sy) * w + x * k + sx];
                    acc[0] += c.r() as u32;
                    acc[1] += c.g() as u32;
                    acc[2] += c.b() as u32;
                }
            }
            let n = (k * k) as u32;
            pixels.push(Color32::from_rgb(
                (acc[0] / n) as u8,
                (acc[1] / n) as u8,
                (acc[2] / n) as u8,
            ));
        }
    }
    ColorImage::new(size, pixels)
}
pub struct Buffer {
    pub image: ColorImage,
    pub depth: Vec<f64>,
}
impl Buffer {
    pub fn new(width: usize, height: usize, background: [u8; 3]) -> Self {
        Self {
            image: ColorImage::filled(
                [width, height],
                Color32::from_rgb(background[0], background[1], background[2]),
            ),
            depth: vec![f64::NEG_INFINITY; width * height],
        }
    }
    /// Depth cueing: blend farther pixels toward the background by up to `amount` (0 = off).
    /// Uses the depth range actually drawn, so it adapts to any scale or camera.
    pub fn apply_fog(&mut self, amount: f32, background: [u8; 3]) {
        if amount <= 0. {
            return;
        }
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for &z in &self.depth {
            if z.is_finite() {
                lo = lo.min(z);
                hi = hi.max(z);
            }
        }
        if !(hi > lo) {
            return;
        }
        let bg = background.map(|c| c as f32);
        for (p, &z) in self.image.pixels.iter_mut().zip(&self.depth) {
            if z.is_finite() {
                // Larger depth values are nearer the viewer.
                let far = ((hi - z) / (hi - lo)) as f32 * amount.min(1.);
                let mix = |c: u8, b: f32| (c as f32 * (1. - far) + b * far).round() as u8;
                *p = Color32::from_rgb(mix(p.r(), bg[0]), mix(p.g(), bg[1]), mix(p.b(), bg[2]));
            }
        }
    }
    fn put(&mut self, x: i32, y: i32, z: f64, c: Color32) {
        let [w, h] = self.image.size;
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || !z.is_finite() {
            return;
        }
        let i = y as usize * w + x as usize;
        if z + 1e-7 >= self.depth[i] {
            let alpha = c.a() as f32 / 255.;
            let bg = self.image.pixels[i];
            self.image.pixels[i] = Color32::from_rgb(
                (c.r() as f32 + bg.r() as f32 * (1. - alpha)).min(255.) as u8,
                (c.g() as f32 + bg.g() as f32 * (1. - alpha)).min(255.) as u8,
                (c.b() as f32 + bg.b() as f32 * (1. - alpha)).min(255.) as u8,
            );
            self.depth[i] = z;
        }
    }
    pub fn draw(&mut self, items: &[Primitive]) {
        self.draw_impl(items, false);
    }
    /// Square, pixel-aligned coverage for sources that have geometric samples rather
    /// than an independently evaluable scalar field. Preserve their depth and topology.
    pub fn draw_pixels(&mut self, items: &[Primitive]) {
        self.draw_impl(items, true);
    }
    fn draw_impl(&mut self, items: &[Primitive], pixels: bool) {
        for p in items {
            match p {
                Primitive::Face(ps, cs, depths) => {
                    let [w, h] = self.image.size;
                    let minx = ps
                        .iter()
                        .map(|p| p.x)
                        .fold(f32::INFINITY, f32::min)
                        .floor()
                        .max(0.) as usize;
                    let maxx = ps
                        .iter()
                        .map(|p| p.x)
                        .fold(f32::NEG_INFINITY, f32::max)
                        .ceil()
                        .clamp(0., (w - 1) as f32) as usize;
                    let miny = ps
                        .iter()
                        .map(|p| p.y)
                        .fold(f32::INFINITY, f32::min)
                        .floor()
                        .max(0.) as usize;
                    let maxy = ps
                        .iter()
                        .map(|p| p.y)
                        .fold(f32::NEG_INFINITY, f32::max)
                        .ceil()
                        .clamp(0., (h - 1) as f32) as usize;
                    let edge = |a: Pos2, b: Pos2, x: f32, y: f32| {
                        (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x)
                    };
                    let area = edge(ps[0], ps[1], ps[2].x, ps[2].y);
                    if area.abs() < 1e-8 {
                        continue;
                    }
                    for y in miny..=maxy {
                        for x in minx..=maxx {
                            let a = edge(ps[1], ps[2], x as f32 + 0.5, y as f32 + 0.5) / area;
                            let b = edge(ps[2], ps[0], x as f32 + 0.5, y as f32 + 0.5) / area;
                            let c = 1. - a - b;
                            if a >= -1e-6 && b >= -1e-6 && c >= -1e-6 {
                                let weights = [a, b, c];
                                let mut rgba = [0u8; 4];
                                for k in 0..4 {
                                    rgba[k] = (0..3)
                                        .map(|j| cs[j].to_array()[k] as f32 * weights[j])
                                        .sum::<f32>()
                                        .clamp(0., 255.)
                                        as u8;
                                }
                                self.put(
                                    x as i32,
                                    y as i32,
                                    a as f64 * depths[0]
                                        + b as f64 * depths[1]
                                        + c as f64 * depths[2],
                                    Color32::from_rgba_premultiplied(
                                        rgba[0], rgba[1], rgba[2], rgba[3],
                                    ),
                                );
                            }
                        }
                    }
                }
                Primitive::Line(ps, c, width, z) => {
                    let steps = (ps[0].distance(ps[1]).ceil() as usize).clamp(1, 4000);
                    for i in 0..=steps {
                        let t = i as f32 / steps as f32;
                        let p = ps[0].lerp(ps[1], t);
                        self.disc(
                            p,
                            *width * 0.5,
                            z[0] * (1. - t as f64) + z[1] * t as f64 + 1e-5,
                            *c,
                        );
                    }
                }
                Primitive::Point(p, c, r, z) => {
                    if pixels {
                        let r = r.max(0.5);
                        let [w, h] = self.image.size;
                        for y in ((p.y-r).floor().max(0.) as i32)..((p.y+r).ceil().min(h as f32) as i32) {
                            for x in ((p.x-r).floor().max(0.) as i32)..((p.x+r).ceil().min(w as f32) as i32) {
                                self.put(x, y, *z + 1e-5, *c);
                            }
                        }
                    } else { self.disc(*p, *r, *z + 1e-5, *c); }
                }
            }
        }
    }
    fn disc(&mut self, p: Pos2, r: f32, z: f64, c: Color32) {
        let r = r.max(0.5);
        let [w, h] = self.image.size;
        let xmin = (p.x - r).floor().max(0.) as i32;
        let xmax = (p.x + r).ceil().min(w as f32 - 1.) as i32;
        let ymin = (p.y - r).floor().max(0.) as i32;
        let ymax = (p.y + r).ceil().min(h as f32 - 1.) as i32;
        for y in ymin..=ymax {
            for x in xmin..=xmax {
                if (x as f32 + 0.5 - p.x).powi(2) + (y as f32 + 0.5 - p.y).powi(2) <= r * r {
                    self.put(x, y, z, c);
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn depth_is_order_independent_for_opaque_geometry() {
        let face = |z, c| {
            Primitive::Face(
                [Pos2::new(1., 1.), Pos2::new(14., 1.), Pos2::new(1., 14.)],
                [c; 3],
                [z; 3],
            )
        };
        let front = face(2., Color32::RED);
        let back = face(-1., Color32::BLUE);
        let mut a = Buffer::new(16, 16, [0; 3]);
        a.draw(&[front.clone(), back.clone()]);
        let mut b = Buffer::new(16, 16, [0; 3]);
        b.draw(&[back, front]);
        assert_eq!(a.image.pixels, b.image.pixels);
        assert_eq!(a.image.pixels[3 * 16 + 3], Color32::RED);
        let point = Primitive::Point(Pos2::new(3.5, 3.5), Color32::GREEN, 1., -2.);
        a.draw(&[point]);
        assert_eq!(a.image.pixels[3 * 16 + 3], Color32::RED);
    }
}
