//! Exponential-strip zoom videos (the Fraktaler 3 / zoomasm approach): render the zoom once as
//! a log-polar strip centred on the target (angle across, log radius down), then resample every
//! video frame from it. Rendering is done in bands of rows on demand as the zoom sweeps inward,
//! with bands no longer needed evicted, so memory stays bounded.
//!
//! When it pays off: strip cost grows with the total log-range of the zoom, while ordinary
//! rendering costs a fixed amount per frame. Slow zooms (heavily overlapping frames, below
//! roughly 0.1 decade per frame) render several times fewer pixels; fast dives can cost more.
//! `estimate` reports both so the UI can show the trade-off.
use crate::detail::{self, Config, ExpBand, Plan};
use crate::Source;
use eframe::egui::{Color32, ColorImage};
use std::collections::HashMap;
use std::f64::consts::{LN_10, TAU};
use std::sync::atomic::{AtomicBool, AtomicUsize};

/// Rows per band.
pub const BAND: usize = 512;
/// Widest single render request.
const MAX_W: usize = 4096;

/// Geometry of the strip for a zoom flight.
#[derive(Clone, Debug)]
pub struct Geometry {
    /// Columns covering 2π (one strip pixel per output pixel at the frame corners).
    pub width: usize,
    /// ln of the outer radius, and radial step per row (= 2π/width, conformal).
    pub ln_rmax: f64,
    pub delta: f64,
    pub rows: usize,
    /// Frame centre offset from the target in units of the start span (constant in span units).
    pub rel: [f64; 2],
}
/// Pixel counts: (exponential strip, ordinary per-frame rendering).
pub fn estimate(start: &Config, frames: usize, size: [usize; 2]) -> Result<(f64, f64), String> {
    let g = geometry(start, size)?;
    Ok((g.width as f64 * g.rows as f64, frames as f64 * size[0] as f64 * size[1] as f64 * (start.supersample * start.supersample) as f64))
}
/// (target − start centre)/start span as f64, exact at any depth.
fn relative(start: &Config) -> Result<[f64; 2], String> {
    use crate::big::Big;
    let l = start.log10_span();
    let n = crate::big::limbs_for_log10(l - 10.);
    let mut out = [0.; 2];
    for k in 0..2 {
        let d = Big::parse(&start.center[k], n)?.sub(&Big::parse(&start.target[k], n)?, n);
        // Scale by 10^(−floor l) exactly, then the fractional part in f64.
        out[k] = d.mul_pow10(-(l.floor() as i64), n).to_f64() / 10f64.powf(l - l.floor());
    }
    Ok(out)
}
pub fn geometry(start: &Config, size: [usize; 2]) -> Result<Geometry, String> {
    let [w, h] = size;
    let pmax = 0.5 * (1f64).hypot(h as f64 / w as f64);
    let rel = relative(start)?;
    let width = ((TAU * pmax * w as f64).ceil() as usize).max(64);
    let delta = TAU / width as f64;
    let ln_start = start.log10_span() * LN_10;
    let ln_target = target_log10(start) * LN_10;
    let ln_rmax = ((rel[0].hypot(rel[1]) + pmax) * 1.02).ln() + ln_start.max(ln_target);
    let ln_rmin = ln_start.min(ln_target) + (0.5 / w as f64).ln();
    let rows = ((ln_rmax - ln_rmin) / delta).ceil() as usize + 2;
    Ok(Geometry { width, ln_rmax, delta, rows, rel })
}
fn target_log10(start: &Config) -> f64 {
    start.target_span.log10()
}
/// Strip state for one zoom flight: rendered bands keyed by index (0 = outermost).
pub struct Strip {
    start: Config,
    source: Source,
    julia: [f64; 2],
    frames: usize,
    size: [usize; 2],
    pub geometry: Geometry,
    bands: HashMap<usize, Vec<Color32>>,
    /// Band renders so far (for diagnostics and tests).
    pub rendered: usize,
}
impl Strip {
    pub fn new(start: &Config, source: Source, julia: [f64; 2], frames: usize, size: [usize; 2]) -> Result<Self, String> {
        Ok(Self { start: start.clone(), source, julia, frames, size, geometry: geometry(start, size)?, bands: HashMap::new(), rendered: 0 })
    }
    /// Render band `j` (rows j·BAND … (j+1)·BAND from the outer edge), in angle segments of at
    /// most MAX_W columns.
    fn band(&mut self, j: usize, cancel: &AtomicBool) -> Result<&Vec<Color32>, String> {
        if !self.bands.contains_key(&j) {
            let g = &self.geometry;
            let w = g.width;
            let ln_outer = g.ln_rmax - (j * BAND) as f64 * g.delta;
            let mut cfg = self.start.clone();
            cfg.center = self.start.target.clone();
            cfg.set_log10_span(ln_outer / LN_10);
            cfg.relative_colour = false;
            if cfg.flight_auto_iterations {
                cfg.iterations = (self.start.iterations + ((self.start.log10_span() - ln_outer / LN_10).max(0.) * 400.) as usize).min(50_000);
            }
            let mut pixels = vec![Color32::BLACK; w * BAND];
            let segments = w.div_ceil(MAX_W);
            for s in 0..segments {
                let (x0, x1) = (s * w / segments, (s + 1) * w / segments);
                let mut req = detail::request(&cfg, [x1 - x0, BAND], self.source, self.julia, 1);
                req.exp_band = Some(ExpBand { log_inner: -(BAND as f64) * g.delta, theta0: TAU * x0 as f64 / w as f64, theta_span: TAU * (x1 - x0) as f64 / w as f64 });
                let frame = detail::render(req, cancel, &AtomicUsize::new(0))?;
                for y in 0..BAND {
                    pixels[y * w + x0..y * w + x1].copy_from_slice(&frame.image.pixels[y * (x1 - x0)..(y + 1) * (x1 - x0)]);
                }
            }
            self.rendered += 1;
            self.bands.insert(j, pixels);
        }
        Ok(&self.bands[&j])
    }
    /// Colour at fractional strip coordinates (u across, v down from the outer edge).
    fn sample(&mut self, u: f64, v: f64, cancel: &AtomicBool) -> Result<[f64; 3], String> {
        let w = self.geometry.width;
        let v = v.clamp(0., (self.geometry.rows - 1) as f64);
        let (u0, v0) = (u.floor(), v.floor());
        let (fu, fv) = (u - u0, v - v0);
        let mut acc = [0f64; 3];
        for (du, dv, wt) in [(0, 0, (1. - fu) * (1. - fv)), (1, 0, fu * (1. - fv)), (0, 1, (1. - fu) * fv), (1, 1, fu * fv)] {
            if wt == 0. {
                continue;
            }
            let x = (u0 as i64 + du).rem_euclid(w as i64) as usize;
            let row = (v0 as usize + dv).min(self.geometry.rows - 1);
            let band = self.band(row / BAND, cancel)?;
            let c = band[(row % BAND) * w + x];
            for (k, ch) in [c.r(), c.g(), c.b()].into_iter().enumerate() {
                acc[k] += wt * lin(ch);
            }
        }
        Ok(acc)
    }
    /// Frame `k` of the flight, resampled from the strip (s×s samples per pixel).
    pub fn frame(&mut self, k: usize, cancel: &AtomicBool) -> Result<ColorImage, String> {
        let cfg = Plan { start: self.start.clone(), frames: self.frames }.sample(k)?;
        let [w, h] = self.size;
        let ln_span = cfg.log10_span() * LN_10;
        // Centre offset in span units: rel·(1 − ts/span)/(1 − ts/ss) (see Plan::sample).
        let (ss, ts, sk) = (self.start.log10_span(), target_log10(&self.start), cfg.log10_span());
        let f = |x: f64| 1. - 10f64.powf(ts - x);
        let scale = if (ss - ts).abs() > 1e-12 { f(sk) / f(ss) } else { 0. };
        let rel = [self.geometry.rel[0] * scale, self.geometry.rel[1] * scale];
        // Free bands outside this frame's radius range (with a margin of one band).
        let g = self.geometry.clone();
        let pmax = 0.5 * (1f64).hypot(h as f64 / w as f64);
        let outer = ((rel[0].hypot(rel[1]) + pmax).ln() + ln_span - g.ln_rmax) / -g.delta;
        let inner = ((0.5 / w as f64).ln() + ln_span - g.ln_rmax) / -g.delta;
        let (lo, hi) = ((outer.max(0.) as usize / BAND).saturating_sub(1), inner.max(0.) as usize / BAND + 1);
        self.bands.retain(|&j, _| j >= lo && j <= hi);
        let s = self.start.supersample.max(1);
        let mut pixels = Vec::with_capacity(w * h);
        for py in 0..h {
            if py % 16 == 0 && cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            for px in 0..w {
                let mut acc = [0f64; 3];
                for sy in 0..s {
                    for sx in 0..s {
                        let x = (px as f64 + (sx as f64 + 0.5) / s as f64) / w as f64 - 0.5;
                        let y = (0.5 - (py as f64 + (sy as f64 + 0.5) / s as f64) / h as f64) * h as f64 / w as f64;
                        let (dx, dy) = (x + rel[0], y + rel[1]);
                        let r = dx.hypot(dy).max(1e-300);
                        let v = (g.ln_rmax - (r.ln() + ln_span)) / g.delta - 0.5;
                        let u = (dy.atan2(dx).rem_euclid(TAU)) / TAU * g.width as f64 - 0.5;
                        let c = self.sample(u, v, cancel)?;
                        for k in 0..3 {
                            acc[k] += c[k];
                        }
                    }
                }
                let n = (s * s) as f64;
                pixels.push(Color32::from_rgb(enc(acc[0] / n), enc(acc[1] / n), enc(acc[2] / n)));
            }
        }
        Ok(ColorImage::new([w, h], pixels))
    }
}
fn lin(c: u8) -> f64 {
    let x = c as f64 / 255.;
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}
fn enc(x: f64) -> u8 {
    let x = x.clamp(0., 1.);
    ((if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1. / 2.4) - 0.055 }) * 255.).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strip_frames_match_direct_renders() {
        let stop = AtomicBool::new(false);
        let start = Config {
            enabled: true,
            center: ["-0.7435".into(), "0.1317".into()],
            target: ["-0.743643887037151".into(), "0.131825904205330".into()],
            span: 0.02,
            target_span: 2e-5,
            iterations: 1500,
            flight_auto_iterations: false,
            ..Config::default()
        };
        let (frames, size) = (30, [96, 54]);
        let mut strip = Strip::new(&start, Source::Mandelbrot, [0., 0.], frames, size).unwrap();
        for k in [0, 14, 29] {
            let a = strip.frame(k, &stop).unwrap();
            let cfg = Plan { start: start.clone(), frames }.sample(k).unwrap();
            let b = detail::render(detail::request(&cfg, size, Source::Mandelbrot, [0., 0.], 1), &stop, &AtomicUsize::new(0)).unwrap().image;
            // Resampling differs per pixel in noisy filaments; geometry shows in 8×8 block means.
            let block = |img: &ColorImage, bx: usize, by: usize| {
                let mut s = 0f64;
                for y in by * 8..by * 8 + 8 {
                    for x in bx * 8..bx * 8 + 8 {
                        let p = img.pixels[y * size[0] + x];
                        s += p.r() as f64 + p.g() as f64 + p.b() as f64;
                    }
                }
                s / 192.
            };
            let (bw, bh) = (size[0] / 8, size[1] / 8);
            let mut diff = 0.;
            for by in 0..bh {
                for bx in 0..bw {
                    diff += (block(&a, bx, by) - block(&b, bx, by)).abs();
                }
            }
            diff /= (bw * bh) as f64;
            println!("frame {k}: mean 8x8-block difference {diff:.1}");
            assert!(diff < 12., "frame {k}: mean block difference {diff:.1}");
        }
        // Julia zooms resample the same way (strip bands use the generic pixel mapping).
        let julia = [-0.8, 0.156];
        let jstart = Config { center: ["0.1".into(), "0.05".into()], target: ["0.3".into(), "0.1".into()], span: 2.5, target_span: 0.01, iterations: 600, ..start.clone() };
        let mut js = Strip::new(&jstart, Source::Julia, julia, 20, size).unwrap();
        for k in [0, 10, 19] {
            let a = js.frame(k, &stop).unwrap();
            let cfg = Plan { start: jstart.clone(), frames: 20 }.sample(k).unwrap();
            let b = detail::render(detail::request(&cfg, size, Source::Julia, julia, 1), &stop, &AtomicUsize::new(0)).unwrap().image;
            let mean = |img: &ColorImage| img.pixels.iter().map(|p| p.r() as f64 + p.g() as f64 + p.b() as f64).sum::<f64>() / img.pixels.len() as f64;
            assert!((mean(&a) - mean(&b)).abs() < 25., "Julia frame {k}: means {} vs {}", mean(&a), mean(&b));
        }
        let (exp, plain) = estimate(&start, 3000, [1920, 1080]).unwrap();
        assert!(exp < plain, "a slow 3-decade, 3000-frame zoom should favour the strip: {exp:e} vs {plain:e}");
        let (exp, plain) = estimate(&Config { target_span: 1e-150, ..start.clone() }, 300, [1920, 1080]).unwrap();
        assert!(exp > plain, "a fast deep dive should favour per-frame rendering");
        assert!(strip.rendered > 0);
    }
}
