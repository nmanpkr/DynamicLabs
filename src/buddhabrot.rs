//! Buddhabrot / Nebulabrot: the density of Mandelbrot orbits z → z² + c, accumulated over many
//! random c. Each colour channel counts orbits that escape within its own iteration limit
//! (Nebulabrot: e.g. red 5000, green 500, blue 50); the anti-Buddhabrot plots orbits that do not
//! escape. Full views sample c uniformly; zoomed views use Metropolis–Hastings mutation
//! (Boswell) so samples concentrate on orbits that actually pass through the view.
use eframe::egui::{Color32, ColorImage};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Buddhabrot {
    /// Maximum iterations for the red, green and blue channels.
    pub limits: [usize; 3],
    /// Orbits shorter than this are ignored (removes the blurry low-iteration haze).
    pub min_iterations: usize,
    /// Millions of sampled c values.
    pub samples_millions: f64,
    /// Plot orbits that never escape (anti-Buddhabrot) instead.
    pub anti: bool,
    /// Metropolis–Hastings sampling (much faster for zoomed views).
    pub metropolis: bool,
    /// Draw with the real axis vertical (the traditional seated "Buddha").
    pub rotate: bool,
    pub exposure: f64,
    pub gamma: f64,
    pub seed: u64,
}
impl Default for Buddhabrot {
    fn default() -> Self {
        Self { limits: [5000, 500, 50], min_iterations: 20, samples_millions: 4., anti: false, metropolis: true, rotate: true, exposure: 1., gamma: 0.5, seed: 1 }
    }
}
pub const PRESETS: [(&str, [usize; 3]); 4] = [("Nebulabrot", [5000, 500, 50]), ("Classic", [1000, 1000, 1000]), ("Deep", [20000, 2000, 200]), ("Soft", [200, 100, 50])];
impl Buddhabrot {
    pub fn validate(&self) -> Result<(), String> {
        if self.limits.iter().any(|&l| !(2..=1_000_000).contains(&l))
            || self.min_iterations >= *self.limits.iter().max().unwrap()
            || !(0.01..=1000.).contains(&self.samples_millions)
            || !(0.01..=100.).contains(&self.exposure)
            || !(0.1..=3.).contains(&self.gamma)
        {
            return Err("Buddhabrot: limits 2…1,000,000 above the minimum, samples 0.01…1000 M, exposure 0.01…100, gamma 0.1…3".into());
        }
        Ok(())
    }
}
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.next().max(1e-300), self.next());
        (-2. * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}
/// Escape iteration (None if bounded within `limit`), skipping the cardioid and period-2 bulb.
fn escape(c: [f64; 2], limit: usize) -> Option<usize> {
    let (x, y) = (c[0], c[1]);
    let q = (x - 0.25) * (x - 0.25) + y * y;
    if q * (q + x - 0.25) <= 0.25 * y * y || (x + 1.) * (x + 1.) + y * y <= 0.0625 {
        return None;
    }
    let (mut zr, mut zi) = (0., 0.);
    for n in 0..limit {
        let (r2, i2) = (zr * zr, zi * zi);
        if r2 + i2 > 4. {
            return Some(n);
        }
        zi = 2. * zr * zi + y;
        zr = r2 - i2 + x;
    }
    None
}
struct View {
    center: [f64; 2],
    span: f64,
    size: [usize; 2],
    rotate: bool,
}
impl View {
    fn pixel(&self, z: [f64; 2]) -> Option<usize> {
        let [w, h] = self.size;
        // Rotated: screen x = imaginary, screen up = −real (the Buddha sits upright).
        let (sx, sy) = if self.rotate { (z[1], -z[0]) } else { (z[0], z[1]) };
        let fx = (sx - self.center[0]) / self.span + 0.5;
        let fy = 0.5 - (sy - self.center[1]) / (self.span * h as f64 / w as f64);
        if !(0. ..1.).contains(&fx) || !(0. ..1.).contains(&fy) {
            return None;
        }
        Some((fy * h as f64) as usize * w + (fx * w as f64) as usize)
    }
}
/// Points of c's orbit inside the view (calling `hit` for each), up to `n` iterations.
fn orbit(c: [f64; 2], n: usize, view: &View, mut hit: impl FnMut(usize)) -> usize {
    let (mut zr, mut zi, mut count) = (0., 0., 0);
    for _ in 0..n {
        let t = zr * zr - zi * zi + c[0];
        zi = 2. * zr * zi + c[1];
        zr = t;
        if let Some(i) = view.pixel([zr, zi]) {
            hit(i);
            count += 1;
        }
    }
    count
}

/// Render the view centred on `center` (screen coordinates; with `rotate`, x = Im, y = −Re).
pub fn render(b: &Buddhabrot, center: [f64; 2], span: f64, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Result<ColorImage, String> {
    b.validate()?;
    let [w, h] = size;
    if w == 0 || h == 0 || w * h > 16_000_000 {
        return Err("Invalid Buddhabrot render size".into());
    }
    let view = View { center, span, size, rotate: b.rotate };
    let hist: Vec<AtomicU32> = (0..w * h * 3).map(|_| AtomicU32::new(0)).collect();
    let max_limit = *b.limits.iter().max().unwrap();
    let total = (b.samples_millions * 1e6) as usize;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let done = AtomicUsize::new(0);
    // Metropolis only helps when the view is a small part of the orbit region.
    let metropolis = b.metropolis && span < 3.;
    let splat = |c: [f64; 2], n: usize| {
        orbit(c, n, &view, |i| {
            for (ch, &l) in b.limits.iter().enumerate() {
                if b.anti || n <= l {
                    hist[i * 3 + ch].fetch_add(1, Ordering::Relaxed);
                }
            }
        });
    };
    // Orbit length to splat for c (None = not counted).
    let accept = |c: [f64; 2]| -> Option<usize> {
        match escape(c, max_limit) {
            Some(n) if !b.anti && n >= b.min_iterations => Some(n),
            None if b.anti => Some(b.limits.iter().copied().min().unwrap().max(b.min_iterations + 1)),
            _ => None,
        }
    };
    let random_c = |r: &mut Rng| [r.next() * 4. - 2., r.next() * 4. - 2.];
    std::thread::scope(|s| {
        for t in 0..threads {
            let (splat, accept, done, view) = (&splat, &accept, &done, &view);
            s.spawn(move || {
                let mut r = Rng(b.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (t as u64 + 1).wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
                let share = total / threads + usize::from(t < total % threads);
                let (mut cur, mut cur_n, mut cur_score) = ([0.; 2], 0, 0usize);
                for k in 0..share {
                    if k % 4096 == 0 {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let d = done.fetch_add(4096.min(share - k), Ordering::Relaxed);
                        progress.store(h * d.min(total) / total.max(1), Ordering::Relaxed);
                    }
                    if !metropolis {
                        let c = random_c(&mut r);
                        if let Some(n) = accept(c) {
                            splat(c, n);
                        }
                        continue;
                    }
                    // Mutate the current sample: mostly small steps scaled to the view,
                    // sometimes a fresh random point so the chain does not get stuck.
                    let c = if cur_score == 0 || r.next() < 0.2 {
                        random_c(&mut r)
                    } else {
                        let step = span * 0.05;
                        [cur[0] + r.normal() * step, cur[1] + r.normal() * step]
                    };
                    let Some(n) = accept(c) else { continue };
                    let score = orbit(c, n, view, |_| {});
                    if score == 0 {
                        continue;
                    }
                    if cur_score == 0 || r.next() < score as f64 / cur_score as f64 {
                        (cur, cur_n, cur_score) = (c, n, score);
                    }
                    splat(cur, cur_n);
                }
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    let counts: Vec<u32> = hist.into_iter().map(AtomicU32::into_inner).collect();
    // Normalise each channel by a high percentile so a few hot pixels do not dim the rest.
    let mut norm = [1f64; 3];
    for (ch, n) in norm.iter_mut().enumerate() {
        let mut v: Vec<u32> = counts.iter().skip(ch).step_by(3).copied().filter(|&x| x > 0).collect();
        if !v.is_empty() {
            let k = (v.len() as f64 * 0.998) as usize;
            let last = v.len() - 1;
            let (_, p, _) = v.select_nth_unstable(k.min(last));
            *n = (*p as f64).max(1.);
        }
    }
    let pixels = counts
        .chunks_exact(3)
        .map(|c| {
            let g = |ch: usize| ((c[ch] as f64 / norm[ch] * b.exposure).min(1.).powf(b.gamma) * 255.).round() as u8;
            Color32::from_rgb(g(0), g(1), g(2))
        })
        .collect();
    progress.store(h, Ordering::Relaxed);
    Ok(ColorImage::new(size, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore]
    fn buddhabrot_preview_png() {
        let Some(d) = std::env::var_os("RM_DUMP") else { return };
        let stop = AtomicBool::new(false);
        for (name, c, s, m) in [("full", [0., -0.4], 3.2, 20.), ("zoom", [0.3, 0.2], 0.4, 20.)] {
            let t = std::time::Instant::now();
            let img = render(&Buddhabrot { samples_millions: m, ..Default::default() }, c, s, [600, 600], &stop, &AtomicUsize::new(0)).unwrap();
            eprintln!("{name}: {:?}", t.elapsed());
            crate::bookmarks::save_png(&img, &std::path::PathBuf::from(&d).join(format!("buddha-{name}.png"))).unwrap();
        }
    }
    #[test]
    fn nebulabrot_full_and_zoomed() {
        let stop = AtomicBool::new(false);
        let b = Buddhabrot { samples_millions: 0.4, metropolis: false, ..Default::default() };
        let img = render(&b, [0., -0.4], 3.2, [64, 64], &stop, &AtomicUsize::new(0)).unwrap();
        let lit = img.pixels.iter().filter(|p| p.r() as u32 + p.g() as u32 + p.b() as u32 > 30).count();
        assert!(lit > 400, "full view mostly dark: {lit}");
        // Mirror symmetry about the real axis (vertical centre line when rotated).
        let (mut sym, mut n) = (0i64, 0i64);
        for y in 0..64 {
            for x in 0..32 {
                let (a, c) = (img.pixels[y * 64 + x], img.pixels[y * 64 + 63 - x]);
                sym += (a.g() as i64 - c.g() as i64).abs();
                n += 1;
            }
        }
        assert!((sym as f64 / n as f64) < 25., "not symmetric: {}", sym as f64 / n as f64);
        // Zoomed with Metropolis lights up far more pixels than uniform sampling at equal cost.
        let z = |m| {
            let b = Buddhabrot { samples_millions: 0.3, metropolis: m, ..Default::default() };
            render(&b, [0.3, 0.2], 0.25, [48, 48], &stop, &AtomicUsize::new(0)).unwrap().pixels.iter().filter(|p| p.r() > 10 || p.g() > 10 || p.b() > 10).count()
        };
        let (mh, uni) = (z(true), z(false));
        assert!(mh > uni && mh > 300, "metropolis {mh} vs uniform {uni}");
        let anti = Buddhabrot { anti: true, samples_millions: 0.1, metropolis: false, ..Default::default() };
        assert!(render(&anti, [0., -0.4], 3.2, [32, 32], &stop, &AtomicUsize::new(0)).is_ok());
        assert!(Buddhabrot { min_iterations: 6000, ..Default::default() }.validate().is_err());
    }
}
