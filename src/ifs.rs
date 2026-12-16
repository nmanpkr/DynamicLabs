//! Iterated function systems and fractal flames by the chaos game: weighted affine maps,
//! optionally followed by a nonlinear variation (Draves–Reckase flame style), accumulated into
//! a density histogram with per-transform colour, then log-density tone mapped.
use eframe::egui::{Color32, ColorImage};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Variation {
    Linear,
    Sinusoidal,
    Spherical,
    Swirl,
    Horseshoe,
    Polar,
}
/// One map: p ↦ V(a·x + b·y + e, c·x + d·y + f).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Map {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
    pub weight: f64,
    pub variation: Variation,
    /// Palette position 0…1 blended into each point's colour.
    pub hue: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct System {
    pub maps: Vec<Map>,
    /// Chaos-game points per output pixel (quality).
    pub density: f64,
    /// Tone-mapping brightness and gamma.
    pub brightness: f64,
    pub gamma: f64,
    pub background: [u8; 3],
    /// Monochrome mode: colour by density alone, from this tint up to white in the densest
    /// overlaps (an icy/lace look); None = per-map palette colours.
    #[serde(default)]
    pub tint: Option<[u8; 3]>,
    /// Density-aware smoothing (flame-renderer style): largest blur radius in pixels, used
    /// where a pixel received few points; dense pixels stay sharp. 0 = off.
    #[serde(default = "smooth_default")]
    pub smooth: f64,
    /// Tint mode: how much of each point's map colour (its address in the fractal) shows
    /// through the tint, 0 = pure tint.
    #[serde(default)]
    pub tint_mix: f64,
}
fn smooth_default() -> f64 {
    5.
}
impl Default for System {
    fn default() -> Self {
        preset("Barnsley fern").unwrap()
    }
}
fn m(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64, weight: f64, variation: Variation, hue: f64) -> Map {
    Map { a, b, c, d, e, f, weight, variation, hue }
}
pub const PRESETS: [&str; 7] = ["Barnsley fern", "Sierpinski triangle", "Heighway dragon", "Lévy C curve", "Swirl flame", "Spherical flame", "Koch snowflake (7 copies)"];
pub fn preset(name: &str) -> Option<System> {
    use Variation::*;
    let maps = match name {
        "Barnsley fern" => vec![
            m(0., 0., 0., 0.16, 0., 0., 0.01, Linear, 0.0),
            m(0.85, 0.04, -0.04, 0.85, 0., 1.6, 0.85, Linear, 0.35),
            m(0.2, -0.26, 0.23, 0.22, 0., 1.6, 0.07, Linear, 0.6),
            m(-0.15, 0.28, 0.26, 0.24, 0., 0.44, 0.07, Linear, 0.85),
        ],
        "Sierpinski triangle" => vec![
            m(0.5, 0., 0., 0.5, 0., 0., 1., Linear, 0.0),
            m(0.5, 0., 0., 0.5, 0.5, 0., 1., Linear, 0.4),
            m(0.5, 0., 0., 0.5, 0.25, 0.433, 1., Linear, 0.8),
        ],
        "Heighway dragon" => vec![m(0.5, -0.5, 0.5, 0.5, 0., 0., 1., Linear, 0.1), m(-0.5, -0.5, 0.5, -0.5, 1., 0., 1., Linear, 0.7)],
        "Lévy C curve" => vec![m(0.5, -0.5, 0.5, 0.5, 0., 0., 1., Linear, 0.2), m(0.5, 0.5, -0.5, 0.5, 0.5, 0.5, 1., Linear, 0.75)],
        "Swirl flame" => vec![
            m(0.56, -0.48, 0.48, 0.56, 0.1, 0.0, 1., Swirl, 0.05),
            m(0.5, 0.0, 0.0, 0.5, -0.6, 0.3, 0.6, Linear, 0.5),
            m(-0.42, 0.24, -0.24, -0.42, 0.4, -0.5, 0.8, Sinusoidal, 0.9),
        ],
        "Spherical flame" => vec![
            m(0.7, 0.2, -0.2, 0.7, 0.3, 0.1, 1., Spherical, 0.1),
            m(0.45, -0.3, 0.3, 0.45, -0.5, 0.4, 0.7, Linear, 0.45),
            m(-0.5, 0.1, 0.2, 0.6, 0.1, -0.6, 0.6, Horseshoe, 0.8),
        ],
        // The snowflake is tiled by six copies at ⅓ scale toward its tips (radius ⅔) and one
        // central copy at 1/√3 turned 30°.
        "Koch snowflake (7 copies)" => {
            let s = 1. / 3f64.sqrt();
            let (sn, cs) = (std::f64::consts::FRAC_PI_6).sin_cos();
            // Equal weights (not area-proportional) give an uneven, multifractal density:
            // bright pools and dark lace instead of a flat fill.
            let mut v = vec![m(s * cs, -s * sn, s * sn, s * cs, 0., 0., 1., Linear, 0.0)];
            for k in 0..6 {
                let a = std::f64::consts::FRAC_PI_2 + k as f64 * std::f64::consts::FRAC_PI_3;
                // Each copy its own hue, so a point's colour encodes its address.
                v.push(m(1. / 3., 0., 0., 1. / 3., 2. / 3. * a.cos(), 2. / 3. * a.sin(), 1., Linear, (k + 1) as f64 / 7.));
            }
            v
        }
        _ => return None,
    };
    let tint = (name == "Koch snowflake (7 copies)").then_some([70, 150, 255]);
    Some(System { maps, density: 40., brightness: 1., gamma: 2.2, background: [8, 9, 18], tint, smooth: 5., tint_mix: if tint.is_some() { 0.8 } else { 0. } })
}
fn apply(map: &Map, x: f64, y: f64) -> (f64, f64) {
    let (u, v) = (map.a * x + map.b * y + map.e, map.c * x + map.d * y + map.f);
    let r2 = u * u + v * v;
    match map.variation {
        Variation::Linear => (u, v),
        Variation::Sinusoidal => (u.sin(), v.sin()),
        Variation::Spherical => {
            let k = 1. / r2.max(1e-12);
            (u * k, v * k)
        }
        Variation::Swirl => {
            let (s, c) = r2.sin_cos();
            (u * s - v * c, u * c + v * s)
        }
        Variation::Horseshoe => {
            let r = r2.sqrt().max(1e-12);
            ((u - v) * (u + v) / r, 2. * u * v / r)
        }
        Variation::Polar => (v.atan2(u) / std::f64::consts::PI, r2.sqrt() - 1.),
    }
}
impl System {
    pub fn validate(&self) -> Result<(), String> {
        if self.maps.is_empty() || self.maps.len() > 32 {
            return Err("An IFS needs 1…32 maps".into());
        }
        if self.maps.iter().any(|m| ![m.a, m.b, m.c, m.d, m.e, m.f, m.weight, m.hue].iter().all(|x| x.is_finite()) || m.weight < 0.)
            || self.maps.iter().map(|m| m.weight).sum::<f64>() <= 0.
            || !(0.5..=2000.).contains(&self.density)
            || !(0.05..=20.).contains(&self.brightness)
            || !(0.5..=5.).contains(&self.gamma)
        {
            return Err("Invalid IFS: finite coefficients, non-negative weights (some positive), density 0.5…2000".into());
        }
        Ok(())
    }
    /// Bounding box of the attractor (from a short chaos-game run): [x0, x1, y0, y1].
    pub fn bounds(&self) -> [f64; 4] {
        let pick = self.picker();
        let (mut x, mut y, mut seed) = (0.1, 0.1, 0x2545F4914F6CDD1Du64);
        let mut b = [f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY];
        for i in 0..60_000 {
            (x, y) = apply(&self.maps[pick(&mut seed)], x, y);
            if !(x.is_finite() && y.is_finite()) || x.abs() > 1e6 || y.abs() > 1e6 {
                (x, y) = (0.1, 0.1);
                continue;
            }
            if i > 50 {
                b = [b[0].min(x), b[1].max(x), b[2].min(y), b[3].max(y)];
            }
        }
        if !b.iter().all(|v| v.is_finite()) {
            return [-1., 1., -1., 1.];
        }
        b
    }
    fn picker(&self) -> impl Fn(&mut u64) -> usize + '_ {
        let total: f64 = self.maps.iter().map(|m| m.weight).sum();
        let mut acc = 0.;
        let cdf: Vec<f64> = self.maps.iter().map(|m| {
            acc += m.weight / total;
            acc
        }).collect();
        move |s: &mut u64| {
            let r = (rng(s) >> 11) as f64 / (1u64 << 53) as f64;
            cdf.iter().position(|&c| r < c).unwrap_or(cdf.len() - 1)
        }
    }
}
fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}
/// Icy cyclic gradient for address colouring: deep blue → blue → cyan → ice → violet.
fn icy(t: f64) -> [f64; 3] {
    const STOPS: [(f64, [f64; 3]); 6] = [(0.0, [0.08, 0.16, 0.50]), (0.22, [0.16, 0.42, 0.90]), (0.45, [0.30, 0.78, 1.00]), (0.65, [0.80, 0.93, 1.00]), (0.85, [0.48, 0.36, 0.95]), (1.0, [0.08, 0.16, 0.50])];
    let t = t.rem_euclid(1.);
    for w in STOPS.windows(2) {
        if t <= w[1].0 {
            let f = (t - w[0].0) / (w[1].0 - w[0].0);
            return [0, 1, 2].map(|j| w[0].1[j] + (w[1].1[j] - w[0].1[j]) * f);
        }
    }
    STOPS[5].1
}
fn palette(t: f64) -> [f64; 3] {
    // Smooth cyclic palette (cosine form).
    let tau = std::f64::consts::TAU;
    [0.5 + 0.5 * (tau * (t + 0.0)).cos(), 0.5 + 0.5 * (tau * (t + 0.33)).cos(), 0.5 + 0.5 * (tau * (t + 0.67)).cos()]
}
/// Density estimation: each pixel is replaced by the average over a box whose radius shrinks
/// with the pixel's own point count, r = R·√(k / (n + k)) with k ≈ the per-pixel budget, so
/// sparse pixels (dominated by sampling noise) are averaged over a wide area and dense ones
/// keep full detail. Box sums come from summed-area tables, so any radius costs the same.
fn density_smooth(count: &[f32], col: &[[f32; 3]], w: usize, h: usize, max_r: f64, density: f64) -> (Vec<f32>, Vec<[f32; 3]>) {
    let (sw, sh) = (w + 1, h + 1);
    let mut sat_n = vec![0f64; sw * sh];
    let mut sat_c = vec![[0f64; 3]; sw * sh];
    for y in 0..h {
        let (mut rn, mut rc) = (0f64, [0f64; 3]);
        for x in 0..w {
            let k = y * w + x;
            rn += count[k] as f64;
            for j in 0..3 {
                rc[j] += col[k][j] as f64;
            }
            let s = (y + 1) * sw + x + 1;
            sat_n[s] = sat_n[s - sw] + rn;
            for j in 0..3 {
                sat_c[s][j] = sat_c[s - sw][j] + rc[j];
            }
        }
    }
    // Only pixels with a small fraction of the per-pixel budget are noisy enough to blur.
    let k0 = (density * 0.08).max(1.);
    let mut out_n = vec![0f32; w * h];
    let mut out_c = vec![[0f32; 3]; w * h];
    for y in 0..h {
        for x in 0..w {
            let k = y * w + x;
            let n = count[k] as f64;
            let r = (max_r * (k0 / (n + k0)).sqrt()).round() as usize;
            if r == 0 {
                out_n[k] = count[k];
                out_c[k] = col[k];
                continue;
            }
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
            let area = ((x1 - x0) * (y1 - y0)) as f64;
            let at = |xx: usize, yy: usize| yy * sw + xx;
            let sum_n = sat_n[at(x1, y1)] - sat_n[at(x0, y1)] - sat_n[at(x1, y0)] + sat_n[at(x0, y0)];
            out_n[k] = (sum_n / area) as f32;
            for j in 0..3 {
                let s = sat_c[at(x1, y1)][j] - sat_c[at(x0, y1)][j] - sat_c[at(x1, y0)][j] + sat_c[at(x0, y0)][j];
                out_c[k][j] = (s / area) as f32;
            }
        }
    }
    (out_n, out_c)
}
/// Render the attractor in the view centred on `center` with width `span` (height from the
/// aspect). Threads run independent chaos games and merge their histograms.
pub fn render(system: &System, center: [f64; 2], span: f64, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Result<ColorImage, String> {
    if !(span.is_finite() && span > 0.) {
        return Err("Invalid IFS span".into());
    }
    let view = View { origin: center, to_view: [[1. / span, 0.], [0., 1. / span]], hit: 1. };
    render_view(system, &view, size, cancel, progress).map(|r| r.0)
}
/// Where chaos-game points land: view units (x right, y up, 1 = view width) =
/// to_view · (point − origin); `hit` is the expected fraction of points inside the view
/// (used to budget the iteration count).
struct View {
    origin: [f64; 2],
    to_view: [[f64; 2]; 2],
    hit: f64,
}
fn singular_max(m: &Map) -> f64 {
    let (a, b, c, d) = (m.a, m.b, m.c, m.d);
    let s = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    ((s + (s * s - 4. * det * det).max(0.).sqrt()) / 2.).sqrt()
}
/// Deep views of linear IFS at any depth. The measure restricted to a copy fᵢ(A) of the
/// attractor is an exact image of the whole measure, so while exactly one copy can reach the
/// view (bounding disks), the view is pulled back into that copy's own coordinates (exact
/// arithmetic for the centre) and the chaos game runs there: no samples are wasted outside the
/// view and depth is unlimited. Other systems (or overlapping copies) fall back to `render`.
pub fn render_deep(system: &System, center: &[String; 2], log10_span: f64, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Result<ColorImage, String> {
    render_deep_keyed(system, center, log10_span, size, cancel, progress).map(|r| r.0)
}
/// As `render_deep`, also returning the per-pixel structure key: the mean colour coordinate of
/// the points that landed there, which encodes their address (which copy, sub-copy, …).
pub fn render_deep_keyed(system: &System, center: &[String; 2], log10_span: f64, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Result<(ColorImage, Vec<f32>), String> {
    render_deep_keyed_device(system, center, log10_span, size, false, cancel, progress).map(|(i, k, _)| (i, k))
}
/// Device-selectable path; the returned flag reports the actual backend, including fallback.
pub fn render_deep_keyed_device(system: &System, center: &[String; 2], log10_span: f64, size: [usize; 2], gpu: bool, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<(ColorImage, Vec<f32>, bool), String> {
    use crate::big::Big;
    let shallow = || -> Result<(ColorImage, Vec<f32>, bool), String> {
        let c = [center[0].parse::<f64>().map_err(|e| e.to_string())?, center[1].parse::<f64>().map_err(|e| e.to_string())?];
        let span = 10f64.powf(log10_span);
        let view = View { origin: c, to_view: [[1. / span, 0.], [0., 1. / span]], hit: 1. };
        render_view_device(system, &view, size, gpu, cancel, progress)
    };
    let linear = system.maps.iter().all(|m| m.variation == Variation::Linear && singular_max(m) < 0.999 && (m.a * m.d - m.b * m.c).abs() > 1e-12);
    if !linear || log10_span > -0.5 || log10_span < -290. {
        return shallow();
    }
    // Bounding disk B(c0, R) mapped into itself by every map: R ≥ |fᵢ(c0) − c0| / (1 − sᵢ).
    let fixed = |m: &Map| {
        let det = (1. - m.a) * (1. - m.d) - m.b * m.c;
        [((1. - m.d) * m.e + m.b * m.f) / det, (m.c * m.e + (1. - m.a) * m.f) / det]
    };
    let n_maps = system.maps.len() as f64;
    let c0 = system.maps.iter().map(fixed).fold([0., 0.], |a, p| [a[0] + p[0] / n_maps, a[1] + p[1] / n_maps]);
    let r = system.maps.iter().map(|m| {
        let (x, y) = apply(m, c0[0], c0[1]);
        (x - c0[0]).hypot(y - c0[1]) / (1. - singular_max(m))
    }).fold(0f64, f64::max) * 1.0001;
    let [w, h] = size;
    let span = 10f64.powf(log10_span);
    let n = crate::big::limbs_for_log10(log10_span - 12.);
    let (mut zx, mut zy) = (Big::parse(&center[0], n)?, Big::parse(&center[1], n)?);
    // B maps view units → local offsets: local = z + B·u (starts as span·I).
    let mut bm = [[span, 0.], [0., span]];
    let half_diag = 0.5 * (1f64).hypot(h as f64 / w as f64);
    let norm = |m: &[[f64; 2]; 2]| {
        let s = m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[1][0] * m[1][0] + m[1][1] * m[1][1];
        let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
        ((s + (s * s - 4. * det * det).max(0.).sqrt()) / 2.).sqrt()
    };
    for _level in 0..4000 {
        let z = [zx.to_f64(), zy.to_f64()];
        let hv = half_diag * norm(&bm);
        let touching: Vec<usize> = (0..system.maps.len()).filter(|&i| {
            let m = &system.maps[i];
            let (x, y) = apply(m, c0[0], c0[1]);
            (x - z[0]).hypot(y - z[1]) < singular_max(m) * r + hv
        }).collect();
        if touching.len() != 1 {
            break;
        }
        let m = &system.maps[touching[0]];
        let (x, y) = apply(m, c0[0], c0[1]);
        if (x - z[0]).hypot(y - z[1]) + hv > singular_max(m) * r {
            break;
        }
        // Pull back: z ← M⁻¹(z − t), B ← M⁻¹·B.
        let det = m.a * m.d - m.b * m.c;
        let inv = [[m.d / det, -m.b / det], [-m.c / det, m.a / det]];
        let (dx, dy) = (zx.sub(&Big::from_f64(m.e, n), n), zy.sub(&Big::from_f64(m.f, n), n));
        zx = dx.mul_f64(inv[0][0], n).add(&dy.mul_f64(inv[0][1], n), n);
        zy = dx.mul_f64(inv[1][0], n).add(&dy.mul_f64(inv[1][1], n), n);
        bm = [[inv[0][0] * bm[0][0] + inv[0][1] * bm[1][0], inv[0][0] * bm[0][1] + inv[0][1] * bm[1][1]], [inv[1][0] * bm[0][0] + inv[1][1] * bm[1][0], inv[1][0] * bm[0][1] + inv[1][1] * bm[1][1]]];
    }
    let det = bm[0][0] * bm[1][1] - bm[0][1] * bm[1][0];
    if !(det.is_finite() && det.abs() > 0.) {
        return shallow();
    }
    let to_view = [[bm[1][1] / det, -bm[0][1] / det], [-bm[1][0] / det, bm[0][0] / det]];
    // Expected hit fraction: view area (local) over the bounding disk's area.
    let hit = (det.abs() * h as f64 / w as f64 / (std::f64::consts::PI * r * r)).clamp(0.02, 1.);
    let view = View { origin: [zx.to_f64(), zy.to_f64()], to_view, hit };
    render_view_device(system, &view, size, gpu, cancel, progress)
}
fn render_view(system: &System, view: &View, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Result<(ColorImage, Vec<f32>), String> {
    render_view_device(system, view, size, false, cancel, progress).map(|(i, k, _)| (i, k))
}
fn render_view_device(system: &System, view: &View, size: [usize; 2], gpu: bool, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<(ColorImage, Vec<f32>, bool), String> {
    system.validate()?;
    let [w, h] = size;
    if w == 0 || h == 0 || w.checked_mul(h).is_none_or(|pixels| pixels > 36_000_000) {
        return Err("Invalid IFS render size".into());
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).max(1);
    // Each worker owns a 20-byte-per-sample histogram. Bound their combined storage to 1 GiB.
    let threads = threads.min((1_073_741_824usize / (w * h * 20)).max(1));
    let total = (system.density * (w * h) as f64 / view.hit) as usize;
    if gpu {
        if let Some((count, keys)) = crate::ifs_gpu::histogram(system, view.origin, view.to_view, size, total, cancel, progress) {
            let (image, key) = finish_histogram(system, size, count, vec![], keys);
            return Ok((image, key, true));
        }
        if cancel.load(Ordering::Relaxed) { return Err("Cancelled".into()); }
    }
    let per = total / threads + 1;
    let chunks = 32;
    let hist: Vec<(Vec<f32>, Vec<[f32; 3]>, Vec<f32>)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads).map(|t| s.spawn(move || {
            let pick = system.picker();
            let mut count = vec![0f32; w * h];
            let mut col = vec![[0f32; 3]; w * h];
            let mut keys = vec![0f32; w * h];
            let mut seed = 0x9E3779B97F4A7C15u64 ^ ((t as u64 + 1) * 0xD1B54A32D192ED03);
            let (mut x, mut y, mut c) = (0.1 + t as f64 * 0.01, 0.2, 0.5);
            for chunk in 0..chunks {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                for i in 0..per / chunks {
                    let map = &system.maps[pick(&mut seed)];
                    (x, y) = apply(map, x, y);
                    c = (c + map.hue) * 0.5;
                    if !(x.is_finite() && y.is_finite()) || x.abs() > 1e9 || y.abs() > 1e9 {
                        (x, y) = (rng(&mut seed) as f64 / u64::MAX as f64, 0.1);
                        continue;
                    }
                    if chunk == 0 && i < 20 {
                        continue;
                    }
                    let (dx, dy) = (x - view.origin[0], y - view.origin[1]);
                    let (u, v) = (view.to_view[0][0] * dx + view.to_view[0][1] * dy, view.to_view[1][0] * dx + view.to_view[1][1] * dy);
                    let px = (u + 0.5) * w as f64;
                    let py = h as f64 * 0.5 - v * w as f64;
                    if px >= 0. && py >= 0. && (px as usize) < w && (py as usize) < h {
                        let k = py as usize * w + px as usize;
                        count[k] += 1.;
                        let p = palette(c);
                        for j in 0..3 {
                            col[k][j] += p[j] as f32;
                        }
                        keys[k] += c as f32;
                    }
                }
                if t == 0 {
                    progress.store(h * (chunk + 1) / chunks, Ordering::Relaxed);
                }
            }
            (count, col, keys)
        })).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    let mut count = vec![0f32; w * h];
    let mut col = vec![[0f32; 3]; w * h];
    let mut keys = vec![0f32; w * h];
    for (cn, cl, ks) in hist {
        for k in 0..w * h {
            count[k] += cn[k];
            keys[k] += ks[k];
            for j in 0..3 {
                col[k][j] += cl[k][j];
            }
        }
    }
    if system.smooth > 0. {
        let kc: Vec<[f32; 3]> = keys.iter().map(|&k| [k, 0., 0.]).collect();
        let (_, kc) = density_smooth(&count, &kc, w, h, system.smooth, system.density);
        (count, col) = density_smooth(&count, &col, w, h, system.smooth, system.density);
        keys = kc.iter().map(|k| k[0]).collect();
    }
    let (image, key) = finish_histogram(system, size, count, col, keys);
    Ok((image, key, false))
}
fn finish_histogram(system: &System, size: [usize; 2], count: Vec<f32>, col: Vec<[f32; 3]>, keys: Vec<f32>) -> (ColorImage, Vec<f32>) {
    let [w, h] = size;
    // Log-density tone mapping, normalised so the densest pixel maps to 1.
    let max = if system.tint.is_some() {
        let mut v: Vec<f32> = count.iter().copied().filter(|&c| c > 0.).collect();
        if v.is_empty() { 1. } else {
            let k = ((v.len() as f64 * 0.995) as usize).min(v.len() - 1);
            *v.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1 as f64
        }
    } else {
        count.iter().cloned().fold(0f32, f32::max).max(1.) as f64
    }.max(1.);
    let norm = (1. + max).ln();
    let bg = system.background.map(|v| v as f64 / 255.);
    let pixels = (0..w * h)
        .map(|k| {
            let n = count[k] as f64;
            if n == 0. {
                return Color32::from_rgb(system.background[0], system.background[1], system.background[2]);
            }
            let alpha = ((1. + n).ln() / norm * system.brightness).min(1.).powf(1. / system.gamma);
            if let Some(tint) = system.tint {
                // Tint → white with density (squared, so only dense overlaps go white), with
                // some of the map colour (the point's address) mixed in.
                // Only the densest overlaps go white (strong contrast).
                let w = alpha.powf(3.);
                let mix = system.tint_mix.clamp(0., 1.);
                // Address colour: the point's structure key through an icy gradient, so each copy
                // family has its own (harmonious) shade.
                let addr = icy(keys[k] as f64 / n);
                let g = |j: usize| {
                    let base = tint[j] as f64 / 255. * (1. - mix) + addr[j] * mix;
                    let c = base * (1. - w) + w;
                    let v = bg[j] * (1. - alpha) + c * alpha;
                    (v.clamp(0., 1.) * 255.).round() as u8
                };
                return Color32::from_rgb(g(0), g(1), g(2));
            }
            let g = |j: usize| {
                let v = bg[j] * (1. - alpha) + (col[k][j] as f64 / n) * alpha;
                (v.clamp(0., 1.) * 255.).round() as u8
            };
            Color32::from_rgb(g(0), g(1), g(2))
        })
        .collect();
    let key = keys.iter().zip(&count).map(|(&s, &n)| if n > 0. { s / n } else { -1. }).collect();
    (ColorImage::new([w, h], pixels), key)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deep_view_is_self_similar_at_a_fixed_point() {
        // The snowflake's centre is the fixed point of the central copy (scale 1/√3, 30°): a
        // view 1/√3^12 smaller (rotation 360°) must show the same density pattern.
        let mut s = preset("Koch snowflake (7 copies)").unwrap();
        s.density = 60.;
        let stop = AtomicBool::new(false);
        let a = render_deep(&s, &["0".into(), "0".into()], -1., [96, 96], &stop, &AtomicUsize::new(0)).unwrap();
        let b = render_deep(&s, &["0".into(), "0".into()], -1. - 6. * 3f64.log10(), [96, 96], &stop, &AtomicUsize::new(0)).unwrap();
        let lum = |img: &ColorImage| img.pixels.iter().map(|p| p.r() as f64 + p.g() as f64 + p.b() as f64).collect::<Vec<_>>();
        let (la, lb) = (lum(&a), lum(&b));
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let (ma, mb) = (mean(&la), mean(&lb));
        let cov: f64 = la.iter().zip(&lb).map(|(x, y)| (x - ma) * (y - mb)).sum();
        let var = |v: &[f64], m: f64| v.iter().map(|x| (x - m).powi(2)).sum::<f64>();
        let corr = cov / (var(&la, ma) * var(&lb, mb)).sqrt();
        assert!(corr > 0.8, "correlation {corr}");
        assert!(lb.iter().any(|&x| x > 100.), "deep view empty");
    }
    #[test]
    #[ignore]
    fn koch_ifs_preview() {
        let Some(d) = std::env::var_os("RM_DUMP") else { return };
        let mut s = preset("Koch snowflake (7 copies)").unwrap();
        s.density = 150.;
        s.brightness = 1.;
        s.gamma = 1.4;
        s.background = [2, 4, 12];
        let img = render(&s, [0., 0.], 2.2, [900, 900], &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        crate::bookmarks::save_png(&img, &std::path::PathBuf::from(&d).join("koch-ifs.png")).unwrap();
        for l in [-3., -20.] {
            let t0 = std::time::Instant::now();
            let img = render_deep(&s, &["0".into(), "0".into()], l, [640, 360], &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
            eprintln!("deep 1e{l}: {:?}", t0.elapsed());
            crate::bookmarks::save_png(&img, &std::path::PathBuf::from(&d).join(format!("koch-ifs-{}.png", -l as i32))).unwrap();
        }
    }
    #[test]
    fn presets_render_their_attractors() {
        for name in PRESETS {
            let s = preset(name).unwrap();
            s.validate().unwrap();
            let b = s.bounds();
            let (cx, cy, span) = ((b[0] + b[1]) / 2., (b[2] + b[3]) / 2., ((b[1] - b[0]).max(b[3] - b[2]) * 1.1).max(1e-6));
            let img = render(&System { density: 8., ..s.clone() }, [cx, cy], span, [64, 64], &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
            let bg = Color32::from_rgb(s.background[0], s.background[1], s.background[2]);
            let lit = img.pixels.iter().filter(|&&p| p != bg).count();
            assert!(lit > 64 && lit < 64 * 64, "{name}: {lit} lit pixels");
        }
        // The fern's attractor spans x ≈ −2.2…2.7, y ≈ 0…10.
        let b = preset("Barnsley fern").unwrap().bounds();
        assert!(b[0] > -3. && b[1] < 3. && b[2] > -0.1 && b[3] > 9. && b[3] < 10.1, "{b:?}");
        assert!(System { maps: vec![], ..System::default() }.validate().is_err());
    }
}
