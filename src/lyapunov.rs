//! Markus–Lyapunov fractals: the logistic map xₙ₊₁ = rₙ xₙ (1 − xₙ), with rₙ taken from a periodic
//! sequence of A and B (A = the pixel's x coordinate, B = its y), coloured by the Lyapunov
//! exponent λ = mean ln|rₙ (1 − 2xₙ)|: stable regions (λ < 0) in gold, chaos (λ > 0) in blue.
use eframe::egui::{Color32, ColorImage};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lyapunov {
    /// Sequence of A/B letters, e.g. "AB", "AABAB", "BBBBBBAAAAAA" (Zircon City).
    pub sequence: String,
    /// Iterations discarded before measuring, then measured.
    pub warmup: usize,
    pub iterations: usize,
    /// Colour contrast for λ.
    pub contrast: f64,
}
impl Default for Lyapunov {
    fn default() -> Self {
        Self { sequence: "BBBBBBAAAAAA".into(), warmup: 100, iterations: 600, contrast: 1.5 }
    }
}
pub const PRESETS: [(&str, &str); 4] = [("Classic AB", "AB"), ("Zircon City", "BBBBBBAAAAAA"), ("Swallow", "AABAB"), ("Jellyfish", "BBABA")];
impl Lyapunov {
    pub fn validate(&self) -> Result<(), String> {
        if self.sequence.is_empty() || self.sequence.len() > 64 || !self.sequence.chars().all(|c| c == 'A' || c == 'B') {
            return Err("Lyapunov sequence: 1–64 letters, A and B only".into());
        }
        if !(1..=100_000).contains(&self.iterations) || self.warmup > 100_000 || !(0.05..=20.).contains(&self.contrast) {
            return Err("Lyapunov: iterations 1…100,000, warm-up ≤ 100,000, contrast 0.05…20".into());
        }
        Ok(())
    }
    /// λ for parameters (a, b).
    pub fn exponent(&self, a: f64, b: f64) -> f64 {
        let seq: Vec<bool> = self.sequence.bytes().map(|c| c == b'B').collect();
        let mut x = 0.5;
        let mut sum = 0.;
        for n in 0..self.warmup + self.iterations {
            let r = if seq[n % seq.len()] { b } else { a };
            x = r * x * (1. - x);
            if n >= self.warmup {
                let d = (r * (1. - 2. * x)).abs();
                sum += if d > 0. { d.ln() } else { -50. };
            }
            if !x.is_finite() {
                return f64::INFINITY;
            }
        }
        sum / self.iterations as f64
    }
}
fn colour(l: f64, contrast: f64) -> Color32 {
    if !l.is_finite() {
        return Color32::BLACK;
    }
    if l < 0. {
        // Stable: gold, brightest near λ = 0⁻ (the fractal edges).
        let t = (1. - (-l * contrast).exp()).clamp(0., 1.);
        let k = 1. - t;
        Color32::from_rgb((255. * (0.25 + 0.75 * k)) as u8, (200. * (0.15 + 0.85 * k)) as u8, (40. * k) as u8)
    } else {
        let t = (1. - (-l * contrast).exp()).clamp(0., 1.);
        Color32::from_rgb((10. * (1. - t)) as u8, (30. + 60. * t) as u8, (60. + 160. * t) as u8)
    }
}
/// Render the (a, b) plane around `center` with width `span` (height from the aspect).
pub fn render(sys: &Lyapunov, center: [f64; 2], span: f64, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Result<ColorImage, String> {
    sys.validate()?;
    let [w, h] = size;
    if w == 0 || h == 0 || w * h > 16_000_000 {
        return Err("Invalid Lyapunov render size".into());
    }
    let hspan = span * h as f64 / w as f64;
    let next = AtomicUsize::new(0);
    let rows: std::sync::Mutex<Vec<(usize, Vec<Color32>)>> = std::sync::Mutex::new(Vec::with_capacity(h));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(h);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let y = next.fetch_add(1, Ordering::Relaxed);
                if y >= h || cancel.load(Ordering::Relaxed) {
                    break;
                }
                let b = center[1] + (0.5 - (y as f64 + 0.5) / h as f64) * hspan;
                let row: Vec<Color32> = (0..w).map(|x| {
                    let a = center[0] + ((x as f64 + 0.5) / w as f64 - 0.5) * span;
                    colour(sys.exponent(a, b), sys.contrast)
                }).collect();
                rows.lock().unwrap().push((y, row));
                progress.fetch_add(1, Ordering::Relaxed);
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    let mut pixels = vec![Color32::BLACK; w * h];
    for (y, row) in rows.into_inner().unwrap() {
        pixels[y * w..(y + 1) * w].copy_from_slice(&row);
    }
    Ok(ColorImage::new([w, h], pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exponents_match_known_logistic_behaviour() {
        let s = Lyapunov { sequence: "A".into(), ..Default::default() };
        // Single-map logistic: r = 2.5 is stable (λ = ln|2 − r| = ln 0.5), r = 3.9 chaotic (λ > 0).
        // (r = 4 from x₀ = ½ maps to 1 then sticks at the fixed point 0, a known artefact.)
        assert!((s.exponent(2.5, 0.) - 0.5f64.ln()).abs() < 1e-6);
        assert!(s.exponent(3.9, 0.) > 0.3);
        let img = render(&Lyapunov::default(), [3.4, 3.4], 1.2, [48, 48], &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        let gold = img.pixels.iter().filter(|p| p.r() > p.b()).count();
        let blue = img.pixels.iter().filter(|p| p.b() > p.r()).count();
        assert!(gold > 50 && blue > 50, "expected stable and chaotic regions: {gold} / {blue}");
        assert!(Lyapunov { sequence: "ABC".into(), ..Default::default() }.validate().is_err());
    }
}
