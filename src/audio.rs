//! Audio-driven animation. A song is analysed once into per-frame features at the timeline's
//! frame rate (level, bass, mid, treble, beat), so every frame of a render is deterministic and
//! stays in sync with the music no matter how long it takes or how often it is resumed.
//! Modulators map a signal (an audio feature, a sine or time) through amount/offset/smoothing
//! onto a view parameter; "zoom speed" is accumulated over time so beats push the zoom forward.
//! The song is muxed into exported MP4s.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Edges (Hz) of the 7 log-spaced spectrum bands stored after the 5 named channels.
pub const BAND_EDGES: [f32; 8] = [40., 90., 200., 450., 1000., 2200., 5000., 11000.];
/// Feature channels per frame, each normalised to 0…1 (then 7 spectrum bands, 5..12).
pub const CHANNELS: [&str; 5] = ["level", "bass", "mid", "treble", "beat"];

pub struct Features {
    pub fps: usize,
    /// frames × CHANNELS
    pub frames: Vec<[f32; 12]>,
    pub seconds: f64,
}

/// Mono samples and sample rate from a WAV file (PCM 8/16/24/32-bit or 32-bit float).
pub fn read_wav(bytes: &[u8]) -> Result<(u32, Vec<f32>), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("Not a WAV file".into());
    }
    let (mut fmt, mut data) = (None, None);
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let len = u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        let body = &bytes[i + 8..(i + 8 + len).min(bytes.len())];
        match id {
            b"fmt " => fmt = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        i += 8 + len + (len & 1);
    }
    let (fmt, data) = (fmt.ok_or("WAV has no fmt chunk")?, data.ok_or("WAV has no data chunk")?);
    if fmt.len() < 16 {
        return Err("Bad WAV fmt chunk".into());
    }
    let mut format = u16::from_le_bytes([fmt[0], fmt[1]]);
    let channels = u16::from_le_bytes([fmt[2], fmt[3]]).max(1) as usize;
    let rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let bits = u16::from_le_bytes([fmt[14], fmt[15]]) as usize;
    if format == 0xFFFE && fmt.len() >= 26 {
        format = u16::from_le_bytes([fmt[24], fmt[25]]); // WAVE_FORMAT_EXTENSIBLE sub-format
    }
    let bytes_per = bits / 8;
    if bytes_per == 0 || rate == 0 {
        return Err("Unsupported WAV format".into());
    }
    let sample = |b: &[u8]| -> f32 {
        match (format, bits) {
            (3, 32) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            (_, 8) => (b[0] as f32 - 128.) / 128.,
            (_, 16) => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.,
            (_, 24) => ((i32::from_le_bytes([0, b[0], b[1], b[2]])) >> 8) as f32 / 8_388_608.,
            (_, 32) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.,
            _ => 0.,
        }
    };
    if !matches!((format, bits), (1, 8 | 16 | 24 | 32) | (3, 32)) {
        return Err(format!("Unsupported WAV encoding (format {format}, {bits} bits)"));
    }
    let frame = bytes_per * channels;
    let mono = data
        .chunks_exact(frame)
        .map(|f| f.chunks_exact(bytes_per).map(sample).sum::<f32>() / channels as f32)
        .collect();
    Ok((rate, mono))
}

/// Decode any audio file: WAV directly, anything else through ffmpeg (to 44.1 kHz mono WAV).
pub fn load(path: &Path) -> Result<(u32, Vec<f32>), String> {
    let wav = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    if wav {
        return read_wav(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    let out = crate::console::quiet_command("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-ac", "1", "-ar", "44100", "-f", "wav", "-acodec", "pcm_s16le", "pipe:1"])
        .output()
        .map_err(|e| format!("Cannot run ffmpeg to decode {}: {e}", path.display()))?;
    if !out.status.success() {
        return Err(format!("ffmpeg could not decode {}: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    read_wav(&out.stdout)
}

/// In-place radix-2 FFT of (re, im) with length a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -std::f32::consts::TAU / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

/// Per-frame features of a mono signal at `fps`.
pub fn analyse(rate: u32, samples: &[f32], fps: usize) -> Features {
    const N: usize = 2048;
    let seconds = samples.len() as f64 / rate as f64;
    let count = (seconds * fps as f64).ceil() as usize;
    let hann: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect();
    let bin_hz = rate as f32 / N as f32;
    let band = |lo: f32, hi: f32| ((lo / bin_hz) as usize).max(1)..((hi / bin_hz) as usize).min(N / 2);
    let (b_bass, b_mid, b_treble) = (band(20., 150.), band(150., 2000.), band(2000., 12000.));
    let mut raw: Vec<[f32; 12]> = Vec::with_capacity(count);
    let mut prev = vec![0f32; N / 2];
    for f in 0..count {
        let centre = (f as f64 / fps as f64 * rate as f64) as isize;
        let mut re = vec![0f32; N];
        let mut im = vec![0f32; N];
        let mut energy = 0f32;
        for (k, (r, w)) in re.iter_mut().zip(&hann).enumerate() {
            let idx = centre - N as isize / 2 + k as isize;
            let x = if idx >= 0 && (idx as usize) < samples.len() { samples[idx as usize] } else { 0. };
            energy += x * x;
            *r = x * w;
        }
        fft(&mut re, &mut im);
        let mag: Vec<f32> = (0..N / 2).map(|k| re[k].hypot(im[k])).collect();
        let sum = |r: std::ops::Range<usize>| mag[r].iter().map(|m| m * m).sum::<f32>().sqrt();
        // Spectral flux (positive changes, low-weighted) for onsets.
        // Onsets from the low end (kicks), so hats and cymbals do not count as beats.
        let flux: f32 = mag.iter().zip(&prev).take(band(20., 250.).end).map(|(m, p)| (m - p).max(0.)).sum();
        let mut row = [0f32; 12];
        row[..5].copy_from_slice(&[(energy / N as f32).sqrt(), sum(b_bass.clone()), sum(b_mid.clone()), sum(b_treble.clone()), flux]);
        for b in 0..7 {
            row[5 + b] = sum(band(BAND_EDGES[b], BAND_EDGES[b + 1]));
        }
        prev = mag;
        raw.push(row);
    }
    // Beats: flux peaks above a moving average, turned into a decaying pulse.
    let flux: Vec<f32> = raw.iter().map(|r| r[4]).collect();
    let window = (fps / 2).max(2);
    let mut pulse = 0f32;
    let mut last_beat = 0usize;
    let decay = (-6. / fps as f32).exp();
    for f in 0..raw.len() {
        let lo = f.saturating_sub(window);
        let hi = (f + window).min(raw.len());
        let mean = flux[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
        // A beat is a prominent hit: above the local average and at least half the strongest
        // onset within ±1 s (so bass plucks between kicks do not count).
        let (lo2, hi2) = (f.saturating_sub(fps), (f + fps).min(raw.len()));
        let local_max = flux[lo2..hi2].iter().copied().fold(0f32, f32::max);
        let peak = flux[f] > mean * 1.5 && flux[f] >= 0.5 * local_max && (f == 0 || flux[f] >= flux[f - 1]) && (f + 1 >= raw.len() || flux[f] >= flux[f + 1]);
        // At most one beat per quarter second (240 BPM).
        let peak = peak && f >= last_beat + (fps / 4).max(1);
        if peak {
            last_beat = f;
        }
        pulse = if peak { 1. } else { pulse * decay };
        raw[f][4] = pulse;
    }
    // Normalise level/bands by their 98th percentile.
    for ch in (0..4).chain(5..12) {
        let mut v: Vec<f32> = raw.iter().map(|r| r[ch]).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        let p = v.get(((v.len() as f32 * 0.98) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(1.).max(1e-9);
        for r in &mut raw {
            r[ch] = (r[ch] / p).min(1.);
        }
    }
    Features { fps, frames: raw, seconds }
}

type Key = (PathBuf, usize, Option<std::time::SystemTime>);
fn cache() -> &'static Mutex<HashMap<Key, Arc<Features>>> {
    static C: std::sync::OnceLock<Mutex<HashMap<Key, Arc<Features>>>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}
/// Features of a file at `fps`, analysed once per file version.
pub fn features(path: &Path, fps: usize) -> Result<Arc<Features>, String> {
    let key = (path.to_path_buf(), fps, std::fs::metadata(path).and_then(|m| m.modified()).ok());
    if let Some(f) = cache().lock().unwrap().get(&key) {
        return Ok(f.clone());
    }
    let (rate, samples) = load(path)?;
    let f = Arc::new(analyse(rate, &samples, fps));
    cache().lock().unwrap().insert(key, f.clone());
    Ok(f)
}

/// Post effects applied to a finished panel image (usually driven by modulators).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fx {
    /// Exposure in stops (0 = unchanged).
    pub exposure: f64,
    /// Saturation factor (1 = unchanged, 0 = grey).
    pub saturation: f64,
    /// Mix toward white, 0…1 (beat flashes).
    pub flash: f64,
    /// Hue rotation in turns (0…1 = once around the colour wheel).
    pub hue: f64,
    /// Spectral glow by brightness: [low, mid, high] levels (0…1) tinting the dark, mid-tone
    /// and bright parts of the image with their own colours (bass / mid / treble).
    pub glow: [f64; 3],
    /// Ripples: rings [radius, width, amplitude, band] in view widths from the image centre,
    /// lighting the lace (mid/bright parts) in the band's glow colour as they pass.
    #[serde(skip)]
    pub rings: Vec<[f32; 4]>,
    /// Spectrum visualizer: 7 band levels, each lighting its own part of the structure.
    #[serde(skip)]
    pub spectrum: [f32; 7],
}
impl Default for Fx {
    fn default() -> Self {
        Self { exposure: 0., saturation: 1., flash: 0., hue: 0., glow: [0.; 3], rings: Vec::new(), spectrum: [0.; 7] }
    }
}
/// Band colours (linear light), low to high: violet → indigo → blue → cyan → teal → gold → white.
pub const SPECTRUM_COLOURS: [[f32; 3]; 7] = [[0.35, 0.05, 0.9], [0.15, 0.1, 1.0], [0.05, 0.35, 1.0], [0.05, 0.8, 1.0], [0.3, 1.0, 0.8], [1.0, 0.8, 0.35], [1.0, 1.0, 1.0]];
/// Glow colours (linear light) for the dark, mid-tone and bright parts.
pub const GLOW_COLOURS: [[f32; 3]; 3] = [[0.32, 0.06, 1.0], [0.05, 0.75, 1.0], [1.0, 0.82, 0.45]];
impl Fx {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }
    /// With a structure key (0…1 per pixel, −1 = empty), ripples travel through the fractal's
    /// own structure (copies with nearby addresses light up together) instead of outward from
    /// the image centre.
    pub fn apply_keyed(&self, image: &mut eframe::egui::ColorImage, key: Option<&[f32]>) {
        if self.is_identity() {
            return;
        }
        let key = key.filter(|k| k.len() == image.pixels.len());
        let gain = self.exposure.exp2() as f32;
        let (sat, flash) = (self.saturation as f32, self.flash.clamp(0., 1.) as f32);
        // Hue rotation about the grey axis (luminance-preserving matrix).
        let (s, c) = ((self.hue * std::f64::consts::TAU) as f32).sin_cos();
        let rot = [
            [0.213 + c * 0.787 - s * 0.213, 0.715 - c * 0.715 - s * 0.715, 0.072 - c * 0.072 + s * 0.928],
            [0.213 - c * 0.213 + s * 0.143, 0.715 + c * 0.285 + s * 0.140, 0.072 - c * 0.072 - s * 0.283],
            [0.213 - c * 0.213 - s * 0.787, 0.715 - c * 0.715 + s * 0.715, 0.072 + c * 0.928 + s * 0.072],
        ];
        let turn = self.hue.rem_euclid(1.) != 0.;
        let glow = self.glow.map(|g| g.clamp(0., 2.) as f32);
        let any_glow = glow.iter().any(|&g| g > 0.);
        let (iw, ih) = (image.size[0].max(1) as f32, image.size[1] as f32);
        let rings = &self.rings;
        // Linear-light processing (approximate sRGB with gamma 2.2).
        let lut: Vec<f32> = (0..256).map(|v| (v as f32 / 255.).powf(2.2)).collect();
        for (idx, p) in image.pixels.iter_mut().enumerate() {
            let [r, g, b, a] = p.to_srgba_unmultiplied();
            let mut c = [lut[r as usize] * gain, lut[g as usize] * gain, lut[b as usize] * gain];
            if turn {
                c = [0, 1, 2].map(|i| (rot[i][0] * c[0] + rot[i][1] * c[1] + rot[i][2] * c[2]).max(0.));
            }
            if !rings.is_empty() {
                // Distance from the centre in view widths; each ring is a Gaussian band.
                let (x, y) = ((idx % image.size[0]) as f32, (idx / image.size[0]) as f32);
                // Position along the wave's path: the structure key (cyclic, so waves keep
                // flowing through the copies), or distance from the centre without one.
                let (d, cyclic) = match key {
                    Some(k) if k[idx] >= 0. => (k[idx], true),
                    Some(_) => (f32::NAN, true),
                    None => (((x - iw * 0.5).hypot(y - ih * 0.5)) / iw, false),
                };
                let mut wave = [0f32; 3];
                for ring in rings {
                    let mut dz = d - ring[0];
                    if cyclic {
                        dz -= dz.round();
                    }
                    let z = dz / ring[1];
                    if z.abs() < 3. {
                        wave[ring[3] as usize] += ring[2] * (-z * z).exp();
                    }
                }
                // Only the lace (mid/bright parts) carries the wave.
                let l = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).max(0.).powf(1. / 2.2);
                let lace = ((l - 0.25) / 0.35).clamp(0., 1.);
                for b in 0..3 {
                    let k = (wave[b] * lace).min(1.5);
                    if k > 0. {
                        for j in 0..3 {
                            let add = GLOW_COLOURS[b][j] * k;
                            c[j] = 1. - (1. - c[j].min(1.)) * (1. - add.min(1.));
                        }
                    }
                }
            }
            if self.spectrum.iter().any(|&s| s > 0.) {
                // Each structural region (by the address key, or by distance without one) shows
                // its own band; only the lace carries it.
                let (x, y) = ((idx % image.size[0]) as f32, (idx / image.size[0]) as f32);
                let pos = match key {
                    Some(k) if k[idx] >= 0. => k[idx],
                    Some(_) => -1.,
                    None => (((x - iw * 0.5).hypot(y - ih * 0.5)) / iw * 2.).min(0.999),
                };
                if pos >= 0. {
                    let b = ((pos * 7.) as usize).min(6);
                    let l = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).max(0.).powf(1. / 2.2);
                    let k = self.spectrum[b] * ((l - 0.2) / 0.4).clamp(0., 1.);
                    for j in 0..3 {
                        let add = (SPECTRUM_COLOURS[b][j] * k).min(1.);
                        c[j] = 1. - (1. - c[j].min(1.)) * (1. - add);
                    }
                }
            }
            if any_glow {
                // Membership of each brightness band (smooth bumps over perceptual lightness),
                // then a screen blend of that band's colour.
                let l = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).max(0.).powf(1. / 2.2);
                let bump = |centre: f32, width: f32| (1. - ((l - centre) / width).powi(2)).max(0.);
                let m = [bump(0.12, 0.28), bump(0.48, 0.25), bump(0.92, 0.3)];
                for b in 0..3 {
                    let k = glow[b] * m[b];
                    if k > 0. {
                        for j in 0..3 {
                            let add = GLOW_COLOURS[b][j] * k;
                            c[j] = 1. - (1. - c[j].min(1.)) * (1. - add.min(1.));
                        }
                    }
                }
            }
            let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            for v in &mut c {
                *v = (y + (*v - y) * sat).max(0.);
                *v = *v + (1. - *v) * flash;
            }
            let o = |v: f32| (v.clamp(0., 1.).powf(1. / 2.2) * 255. + 0.5) as u8;
            *p = eframe::egui::Color32::from_rgba_unmultiplied(o(c[0]), o(c[1]), o(c[2]), a);
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Signal {
    Level,
    Bass,
    Mid,
    Treble,
    Beat,
    /// sin(2π·rate·t) mapped to 0…1.
    Sine,
    /// Seconds since frame 0.
    Time,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    /// Decades per second, accumulated: the view zooms in by ∫ value dt decades.
    ZoomSpeed,
    /// Added to the palette offset.
    PaletteOffset,
    /// Multiplies the palette scale by 2^value.
    PaletteScale,
    Relief,
    /// Radians added to the light angle.
    LightAngle,
    JuliaRe,
    JuliaIm,
    /// Multiplies the iteration cap by 2^value.
    Iterations,
    /// A temporary zoom in decades (not accumulated): a beat "punch" that springs back.
    ZoomKick,
    /// Post effect: exposure in stops.
    Exposure,
    /// Post effect: saturation × 2^value.
    Saturation,
    /// Post effect: flash toward white, 0…1.
    Flash,
    /// Post effect: hue rotation in turns.
    Hue,
    /// Spectral glow in the dark parts (violet).
    GlowLow,
    /// Spectral glow in the mid-tones (cyan).
    GlowMid,
    /// Spectral glow in the bright parts (warm white).
    GlowHigh,
    /// Ripples of violet travelling out through the lace (uses speed and fade).
    RippleLow,
    /// Ripples of cyan travelling out through the lace (uses speed and fade).
    RippleMid,
    /// Spectrum visualizer: 7 frequency bands, each lighting its own part of the structure
    /// (uses this chain's smoothing; the source is ignored).
    Spectrum,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modulator {
    pub enabled: bool,
    pub source: Signal,
    pub target: Target,
    /// value = offset + amount · signal
    pub amount: f64,
    pub offset: f64,
    /// Sine rate in Hz.
    #[serde(default = "one")]
    pub rate: f64,
    /// Filter: ignore the signal below this level (0…1), rescaling the rest to 0…1.
    #[serde(default)]
    pub gate: f64,
    /// Filter: response curve, signal^curve (1 = linear, >1 = only strong parts, <1 = boost).
    #[serde(default = "one")]
    pub curve: f64,
    /// Filter: use 1 − signal.
    #[serde(default)]
    pub invert: bool,
    /// Attack/release smoothing in seconds (0 = none).
    #[serde(default)]
    pub attack: f64,
    #[serde(default = "release")]
    pub release: f64,
    /// Ripples: ring speed in view widths per second.
    #[serde(default = "ripple_speed")]
    pub speed: f64,
    /// Ripples: seconds for a ring to fade to ~37%.
    #[serde(default = "ripple_fade")]
    pub fade: f64,
    /// Start time in seconds: the chain has no effect before it…
    #[serde(default)]
    pub from: f64,
    /// …and fades in over this many seconds (smoothstep), so nothing jumps.
    #[serde(default)]
    pub ease: f64,
    /// Panel index, or None for every panel.
    #[serde(default)]
    pub panel: Option<usize>,
}
fn one() -> f64 {
    1.
}
fn ripple_speed() -> f64 {
    0.35
}
fn ripple_fade() -> f64 {
    1.5
}
fn release() -> f64 {
    0.15
}
impl Default for Modulator {
    fn default() -> Self {
        Self { enabled: true, source: Signal::Bass, target: Target::Hue, amount: 0.1, offset: 0., rate: 1., gate: 0., curve: 1., invert: false, attack: 0.3, release: 1.0, speed: 0.35, fade: 1.5, from: 0., ease: 0., panel: None }
    }
}
/// Ready-made patches.
pub fn presets() -> Vec<(&'static str, Vec<Modulator>)> {
    let m = |source, target, amount, offset| Modulator { source, target, amount, offset, ..Default::default() };
    vec![
        ("Spectrum (7 bands across the structure)", vec![m(Signal::Time, Target::ZoomSpeed, 0., 0.2), Modulator { attack: 0.05, release: 0.5, curve: 1.4, ..m(Signal::Level, Target::Spectrum, 0.9, 0.) }]),
        ("Ripples (bass waves · mid waves · treble tings)", vec![m(Signal::Time, Target::ZoomSpeed, 0., 0.25), Modulator { attack: 0.05, release: 0.4, speed: 0.3, fade: 2.0, ..m(Signal::Bass, Target::RippleLow, 0.8, 0.) }, Modulator { attack: 0.03, release: 0.25, speed: 0.55, fade: 1.0, ..m(Signal::Mid, Target::RippleMid, 0.6, 0.) }, Modulator { attack: 0., release: 0.12, gate: 0.25, curve: 1.5, ..m(Signal::Treble, Target::GlowHigh, 0.9, 0.) }]),
        ("Spectral glow (bass dark · mid · treble bright)", vec![m(Signal::Time, Target::ZoomSpeed, 0., 0.25), Modulator { attack: 0.1, release: 1.5, curve: 1.3, ..m(Signal::Bass, Target::GlowLow, 0.85, 0.) }, Modulator { attack: 0.08, release: 0.6, ..m(Signal::Mid, Target::GlowMid, 0.6, 0.) }, Modulator { attack: 0.02, release: 0.25, gate: 0.2, ..m(Signal::Treble, Target::GlowHigh, 0.7, 0.) }]),
        ("Steady zoom + colour from audio", vec![m(Signal::Time, Target::ZoomSpeed, 0., 0.25), Modulator { attack: 0.3, release: 1.2, ..m(Signal::Bass, Target::Hue, 0.12, 0.) }, Modulator { attack: 0.4, release: 1.5, ..m(Signal::Mid, Target::Saturation, 0.5, 0.1) }, m(Signal::Time, Target::Hue, 0.004, 0.)]),
        ("Steady zoom + beat kick", vec![m(Signal::Time, Target::ZoomSpeed, 0., 0.25), Modulator { release: 0.18, ..m(Signal::Beat, Target::ZoomKick, 0.06, 0.) }]),
        ("Audio light (VFX)", vec![Modulator { release: 0.35, ..m(Signal::Level, Target::Exposure, 0.7, -0.35) }, Modulator { release: 0.12, ..m(Signal::Beat, Target::Flash, 0.18, 0.) }, Modulator { attack: 0.05, release: 0.5, ..m(Signal::Bass, Target::Saturation, 0.8, -0.3) }]),
        ("Slow colour drift", vec![m(Signal::Time, Target::PaletteOffset, 0.008, 0.), Modulator { release: 1.2, ..m(Signal::Bass, Target::PaletteOffset, 0.05, 0.) }]),
        ("Beat zoom (accelerate)", vec![m(Signal::Level, Target::ZoomSpeed, 0.25, 0.08), m(Signal::Beat, Target::ZoomSpeed, 0.6, 0.)]),
        ("Light dance", vec![m(Signal::Mid, Target::LightAngle, 1.2, 0.), m(Signal::Beat, Target::Relief, 0.4, 0.2)]),
        ("Julia morph", vec![m(Signal::Bass, Target::JuliaRe, 0.06, 0.), m(Signal::Treble, Target::JuliaIm, 0.06, 0.)]),
    ]
}

impl Target {
    /// True when the target only changes colours after rendering (post effects), so it can be
    /// previewed live on one rendered frame. Everything else changes the image itself and needs
    /// a full render (zoom, Julia c, iterations, lighting, palette…).
    pub fn colour_only(self) -> bool {
        matches!(self, Target::Exposure | Target::Saturation | Target::Flash | Target::Hue | Target::GlowLow | Target::GlowMid | Target::GlowHigh | Target::RippleLow | Target::RippleMid | Target::Spectrum)
    }
}
/// Colour effects for frame `k` from the colour-only modulators (for the live preview).
pub fn colour_fx(mods: &[Modulator], features: Option<&Features>, fps: usize, k: usize) -> Fx {
    let colour: Vec<Modulator> = mods.iter().filter(|m| m.target.colour_only()).cloned().collect();
    let mut v = [crate::View::default()];
    modulate(&colour, features, fps, k, &mut v);
    let [v] = v;
    v.fx
}
/// Plays a song from `start` seconds through the system's default output (cpal: WASAPI on
/// Windows, CoreAudio on macOS, ALSA on Linux); dropping it stops playback.
pub struct Player {
    _stream: cpal::Stream,
}
pub fn play(song: &Path, start: f64) -> Result<Player, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let (rate, samples) = load(song)?;
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("No audio output device")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let (out_rate, channels) = (config.sample_rate().0 as f64, config.channels() as usize);
    let samples = std::sync::Arc::new(samples);
    // Playback position in source samples (fractional: resampled to the device rate).
    let mut pos = start.max(0.) * rate as f64;
    let step = rate as f64 / out_rate;
    let src = samples.clone();
    let mut next = move || -> f32 {
        let i = pos as usize;
        let v = if i + 1 < src.len() {
            let f = (pos - i as f64) as f32;
            src[i] * (1. - f) + src[i + 1] * f
        } else {
            0.
        };
        pos += step;
        v
    };
    let err = |e| eprintln!("audio output: {e}");
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_output_stream(&config.into(), move |out: &mut [f32], _| {
            for frame in out.chunks_mut(channels) {
                let v = next();
                frame.iter_mut().for_each(|s| *s = v);
            }
        }, err, None),
        cpal::SampleFormat::I16 => device.build_output_stream(&config.into(), move |out: &mut [i16], _| {
            for frame in out.chunks_mut(channels) {
                let v = (next().clamp(-1., 1.) * 32767.) as i16;
                frame.iter_mut().for_each(|s| *s = v);
            }
        }, err, None),
        cpal::SampleFormat::U16 => device.build_output_stream(&config.into(), move |out: &mut [u16], _| {
            for frame in out.chunks_mut(channels) {
                let v = ((next().clamp(-1., 1.) * 0.5 + 0.5) * 65535.) as u16;
                frame.iter_mut().for_each(|s| *s = v);
            }
        }, err, None),
        other => return Err(format!("Unsupported audio output format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Player { _stream: stream })
}
/// Live capture of what the computer is playing (WASAPI loopback of the default output on
/// Windows) or, where loopback is not available, the default input device. Keeps the last few
/// seconds of mono samples.
pub struct LiveInput {
    _stream: cpal::Stream,
    pub buf: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<f32>>>,
    pub rate: u32,
    pub source: String,
}
/// A live audio source: an output device captured by loopback (what it plays) or an input
/// device (microphone, line in, monitor source).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub output: bool,
    pub name: String,
}
impl Source {
    pub fn label(&self) -> String {
        if self.output { format!("🔊 {} (what it plays)", self.name) } else { format!("🎤 {}", self.name) }
    }
}
/// Available live sources. Output devices are listed only where loopback capture works
/// (Windows/WASAPI); on Linux use an input such as a PulseAudio/PipeWire "monitor" source.
pub fn sources() -> Vec<Source> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let mut out = vec![];
    if cfg!(windows) {
        if let Ok(devs) = host.output_devices() {
            out.extend(devs.filter_map(|d| d.name().ok()).map(|name| Source { output: true, name }));
        }
    }
    if let Ok(devs) = host.input_devices() {
        out.extend(devs.filter_map(|d| d.name().ok()).map(|name| Source { output: false, name }));
    }
    out
}
/// Capture from `source`, or the default (system output on Windows, default input elsewhere).
pub fn capture_from(source: Option<&Source>) -> Result<LiveInput, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let find = |output: bool, name: &str| -> Option<cpal::Device> {
        let mut devs: Box<dyn Iterator<Item = cpal::Device>> = if output { Box::new(host.output_devices().ok()?) } else { Box::new(host.input_devices().ok()?) };
        devs.find(|d| d.name().is_ok_and(|n| n == name))
    };
    let (device, output) = match source {
        Some(s) => (find(s.output, &s.name).ok_or(format!("Audio device not found: {}", s.name))?, s.output),
        None if cfg!(windows) => (host.default_output_device().ok_or("No audio output device")?, true),
        None => (host.default_input_device().ok_or("No audio input device")?, false),
    };
    let config = if output { device.default_output_config() } else { device.default_input_config() }.map_err(|e| e.to_string())?;
    let name = device.name().unwrap_or_default();
    let source = if output { format!("system output ({name})") } else { format!("input ({name})") };
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let buf = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::with_capacity(rate as usize * 4)));
    let keep = rate as usize * 4;
    let b = buf.clone();
    let push = move |mono: &mut dyn Iterator<Item = f32>| {
        if let Ok(mut q) = b.lock() {
            q.extend(mono);
            while q.len() > keep {
                q.pop_front();
            }
        }
    };
    let err = |e| eprintln!("audio capture: {e}");
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => {
            device.build_input_stream(&config.into(), move |d: &[f32], _| push(&mut d.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32)), err, None)
        }
        cpal::SampleFormat::I16 => {
            device.build_input_stream(&config.into(), move |d: &[i16], _| push(&mut d.chunks(channels).map(|f| f.iter().map(|&s| s as f32 / 32768.).sum::<f32>() / channels as f32)), err, None)
        }
        other => return Err(format!("Unsupported capture format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(LiveInput { _stream: stream, buf, rate, source })
}
/// Online version of `analyse`: one feature row per call from the latest samples, normalised
/// by slowly decaying running maxima, with the same beat rule (prominent low-end onsets).
pub struct LiveAnalyzer {
    prev: Vec<f32>,
    max: [f32; 4],
    flux: std::collections::VecDeque<f32>,
    pulse: f32,
    since_beat: usize,
    band_max: [f32; 7],
}
impl Default for LiveAnalyzer {
    fn default() -> Self {
        Self { prev: vec![0.; 1024], max: [1e-6; 4], flux: Default::default(), pulse: 0., since_beat: 999, band_max: [1e-6; 7] }
    }
}
impl LiveAnalyzer {
    pub fn step(&mut self, input: &LiveInput, fps: usize) -> [f32; 12] {
        const N: usize = 2048;
        let window: Vec<f32> = input.buf.lock().map(|q| q.iter().rev().take(N).rev().copied().collect()).unwrap_or_default();
        let mut re = vec![0f32; N];
        let mut im = vec![0f32; N];
        let off = N - window.len().min(N);
        let mut energy = 0.;
        for (i, &x) in window.iter().enumerate() {
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * (i + off) as f32 / N as f32).cos();
            re[i + off] = x * w;
            energy += x * x;
        }
        fft(&mut re, &mut im);
        let mag: Vec<f32> = (0..N / 2).map(|k| re[k].hypot(im[k])).collect();
        let bin_hz = input.rate as f32 / N as f32;
        let band = |lo: f32, hi: f32| ((lo / bin_hz) as usize).max(1)..((hi / bin_hz) as usize).min(N / 2);
        let sum = |r: std::ops::Range<usize>| mag[r].iter().map(|m| m * m).sum::<f32>().sqrt();
        let raw = [(energy / N as f32).sqrt(), sum(band(20., 150.)), sum(band(150., 2000.)), sum(band(2000., 12000.))];
        let bands: Vec<f32> = (0..7).map(|b| sum(band(BAND_EDGES[b], BAND_EDGES[b + 1]))).collect();
        let flux: f32 = mag.iter().zip(&self.prev).take(band(20., 250.).end).map(|(m, p)| (m - p).max(0.)).sum();
        self.prev = mag;
        let mut out = [0f32; 12];
        let decay = (-0.1 / fps as f32).exp();
        for c in 0..4 {
            // Running max decays over ~10 s so quiet passages still move.
            self.max[c] = (self.max[c] * decay).max(raw[c]).max(1e-6);
            out[c] = (raw[c] / self.max[c]).min(1.);
        }
        for b in 0..7 {
            self.band_max[b] = (self.band_max[b] * decay).max(bands[b]).max(1e-6);
            out[5 + b] = (bands[b] / self.band_max[b]).min(1.);
        }
        self.flux.push_back(flux);
        if self.flux.len() > fps * 2 {
            self.flux.pop_front();
        }
        let mean = self.flux.iter().sum::<f32>() / self.flux.len() as f32;
        let local_max = self.flux.iter().copied().fold(0f32, f32::max);
        self.since_beat += 1;
        let beat = flux > mean * 1.5 && flux >= 0.5 * local_max && self.since_beat >= (fps / 4).max(1);
        if beat {
            self.since_beat = 0;
        }
        self.pulse = if beat { 1. } else { self.pulse * (-6. / fps as f32).exp() };
        out[4] = self.pulse;
        out
    }
}
/// Raw signal value at frame k (before smoothing).
fn raw(m: &Modulator, f: &Features, k: usize) -> f64 {
    let t = k as f64 / f.fps as f64;
    let ch = |c: usize| f.frames.get(k).map_or(0., |v| v[c] as f64);
    match m.source {
        Signal::Level => ch(0),
        Signal::Bass => ch(1),
        Signal::Mid => ch(2),
        Signal::Treble => ch(3),
        Signal::Beat => ch(4),
        Signal::Sine => 0.5 + 0.5 * (std::f64::consts::TAU * m.rate * t).sin(),
        Signal::Time => t,
    }
}
/// Filter stage: invert, gate, curve (audio and sine signals; time passes through).
fn shaped(m: &Modulator, x: f64) -> f64 {
    if m.source == Signal::Time {
        return x;
    }
    let x = if m.invert { 1. - x } else { x };
    let g = m.gate.clamp(0., 0.99);
    (((x - g) / (1. - g)).max(0.)).powf(m.curve.clamp(0.1, 10.))
}
/// Smoothed values for frames 0..=k (attack/release one-pole follower).
pub fn smoothed(m: &Modulator, f: &Features, k: usize) -> Vec<f64> {
    let a = if m.attack > 0. { (-1. / (m.attack * f.fps as f64)).exp() } else { 0. };
    let r = if m.release > 0. { (-1. / (m.release * f.fps as f64)).exp() } else { 0. };
    let mut y = 0.;
    (0..=k)
        .map(|j| {
            let x = shaped(m, raw(m, f, j));
            let c = if x > y { a } else { r };
            y = x + (y - x) * c;
            y
        })
        .collect()
}

/// Apply modulators for frame `k` to `views` (in place). `features` is None without a song
/// (audio sources then read 0; sine and time still work).
pub fn modulate(mods: &[Modulator], features: Option<&Features>, fps: usize, k: usize, views: &mut [crate::View]) {
    let empty = Features { fps, frames: vec![], seconds: 0. };
    let f = features.filter(|f| f.fps == fps).unwrap_or(&empty);
    for m in mods.iter().filter(|m| m.enabled) {
        let ys = smoothed(m, f, k);
        // Time window: 0 before `from`, smoothstep up over `ease` seconds.
        let gate = |j: usize| {
            let t = j as f64 / fps as f64 - m.from;
            if t < 0. { 0. } else if m.ease <= 0. { 1. } else { let x = (t / m.ease).min(1.); x * x * (3. - 2. * x) }
        };
        let now = (m.offset + m.amount * ys[k]) * gate(k);
        for (i, v) in views.iter_mut().enumerate() {
            if m.panel.is_some_and(|p| p != i) {
                continue;
            }
            let d = &mut v.detail;
            match m.target {
                Target::ZoomSpeed => {
                    // Zoom in by Σ (offset + amount·signal)/fps decades over frames before k.
                    let decades: f64 = ys[..k].iter().enumerate().map(|(j, y)| (m.offset + m.amount * y) * gate(j)).sum::<f64>() / fps as f64;
                    d.set_log10_span(d.log10_span() - decades);
                }
                Target::PaletteOffset => d.palette_offset = (d.palette_offset + now).rem_euclid(1.),
                Target::PaletteScale => d.palette_scale = (d.palette_scale * now.exp2()).clamp(1e-4, 1e4),
                Target::Relief => d.relief = (d.relief + now).clamp(0., 1.),
                Target::LightAngle => d.light_angle += now,
                Target::JuliaRe => v.settings.c[0] += now,
                Target::JuliaIm => v.settings.c[1] += now,
                Target::Iterations => d.iterations = ((d.iterations as f64 * now.exp2()) as usize).clamp(32, crate::detail::MAX_ITERATIONS),
                Target::ZoomKick => d.set_log10_span(d.log10_span() - now),
                Target::Exposure => v.fx.exposure += now,
                Target::Saturation => v.fx.saturation = (v.fx.saturation * now.exp2()).clamp(0., 8.),
                Target::Flash => v.fx.flash = (v.fx.flash + now).clamp(0., 1.),
                Target::Hue => v.fx.hue += now,
                Target::GlowLow => v.fx.glow[0] += now,
                Target::GlowMid => v.fx.glow[1] += now,
                Target::GlowHigh => v.fx.glow[2] += now,
                Target::Spectrum => {
                    // Each band smoothed with this chain's rise/fall, gated by its time window.
                    let a = if m.attack > 0. { (-1. / (m.attack * fps as f64)).exp() } else { 0. };
                    let r = if m.release > 0. { (-1. / (m.release * fps as f64)).exp() } else { 0. };
                    for b in 0..7 {
                        let mut y = 0.;
                        for j in k.saturating_sub(fps * 10)..=k {
                            let x = shaped(m, f.frames.get(j).map_or(0., |v| v[5 + b] as f64));
                            y = x + (y - x) * if x > y { a } else { r };
                        }
                        v.fx.spectrum[b] += (m.amount * y * gate(k)) as f32;
                    }
                }
                Target::RippleLow | Target::RippleMid => {
                    // One ring emitted every 2 frames over the last few fade times, each with
                    // the (smoothed) signal at its emission, travelling outward and fading.
                    let band = if m.target == Target::RippleLow { 0. } else { 1. };
                    let horizon = ((m.fade * 4.).max(0.2) * fps as f64) as usize;
                    let width = (0.012 + 0.012 * m.fade.min(3.)) as f32;
                    for j in (k.saturating_sub(horizon)..=k).rev().step_by(2) {
                        let age = (k - j) as f64 / fps as f64;
                        // Waves are launched by swells (rises of the signal), so a sustained
                        // note sends one wavefront instead of a continuous wash.
                        let rise = (ys[j] - ys[j.saturating_sub(2)]).max(0.) * 6.;
                        let amp = m.amount * rise.min(1.5) * (-age / m.fade.max(0.05)).exp();
                        if amp.abs() > 0.01 {
                            v.fx.rings.push([(age * m.speed) as f32, width, amp as f32, band]);
                        }
                    }
                }
            }
        }
    }
}

/// Synthesise a test song (16-bit mono WAV): 120 BPM four-on-the-floor kick, bass line,
/// off-beat hi-hats and a chord pad, with a breakdown in the middle.
pub fn synth_test_song(path: &Path, seconds: f64) -> Result<(), String> {
    let rate = 44100u32;
    let n = (seconds * rate as f64) as usize;
    let beat = 0.5; // seconds per beat at 120 BPM
    let mut rng = 0x2545_F491u32;
    let mut noise = move || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng as f32 / u32::MAX as f32 * 2. - 1.
    };
    let notes = [55.0f32, 55., 65.41, 49.0]; // A1 A1 C2 G1, one per bar
    let chords: [[f32; 3]; 4] = [[220., 261.63, 329.63], [220., 261.63, 329.63], [261.63, 329.63, 392.], [196., 246.94, 293.66]];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / rate as f32;
        let b = (t / beat) as usize;
        let tb = t - b as f32 * beat;
        let bar = (b / 4) % 4;
        let breakdown = (t as f64 / seconds) > 0.45 && (t as f64 / seconds) < 0.6;
        // Kick: pitch-swept sine with fast decay.
        let kick = if breakdown { 0. } else { (std::f32::consts::TAU * (45. + 110. * (-tb * 30.).exp()) * tb).sin() * (-tb * 9.).exp() };
        // Bass on eighths.
        let te = t % (beat / 2.);
        let bass = if breakdown { 0. } else { ((std::f32::consts::TAU * notes[bar] * t).sin() * 0.6 + (std::f32::consts::TAU * notes[bar] * 2. * t).sin() * 0.2) * (-te * 6.).exp() };
        // Hats on the off-beat.
        let th = (t + beat / 2.) % beat;
        let hat = noise() * (-th * 60.).exp() * 0.35;
        // Pad.
        let pad: f32 = chords[bar].iter().map(|f| (std::f32::consts::TAU * f * t).sin()).sum::<f32>() * 0.07;
        out.push((kick * 0.9 + bass * 0.5 + hat + pad * if breakdown { 2. } else { 1. }).clamp(-1., 1.));
    }
    let mut w = Vec::with_capacity(44 + n * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&((36 + n * 2) as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&((n * 2) as u32).to_le_bytes());
    for s in out {
        w.extend_from_slice(&((s * 32767.) as i16).to_le_bytes());
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, w).map_err(|e| e.to_string())
}

/// Mux `audio` (from `start` seconds) into an MP4, replacing it in place.
pub fn mux(video: &Path, audio: &Path, start: f64) -> Result<(), String> {
    let tmp = video.with_extension("audio.mp4");
    let out = crate::console::quiet_command("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(video)
        .args(["-ss", &format!("{start:.3}"), "-i"])
        .arg(audio)
        .args(["-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-shortest", "-movflags", "+faststart"])
        .arg(&tmp)
        .output()
        .map_err(|e| format!("Cannot run ffmpeg to add audio: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Adding audio failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    std::fs::rename(&tmp, video).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_song_analysis_finds_the_beat() {
        let dir = crate::root().join("test-smoke/audio");
        let path = dir.join("test-song.wav");
        synth_test_song(&path, 8.).unwrap();
        let (rate, samples) = load(&path).unwrap();
        assert_eq!(rate, 44100);
        assert!((samples.len() as f64 / 44100. - 8.).abs() < 0.01);
        let f = analyse(rate, &samples, 30);
        assert_eq!(f.frames.len(), 240);
        // Beat onsets every 0.5 s (15 frames) in the first 45% of the song.
        let onsets: Vec<usize> = (1..f.frames.len()).filter(|&k| f.frames[k][4] == 1.).collect();
        let early: Vec<usize> = onsets.iter().copied().filter(|&k| k < 100).collect();
        assert!(early.len() >= 5, "onsets {onsets:?}");
        let gaps: Vec<usize> = early.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().filter(|&&g| (14..=16).contains(&g)).count() * 10 >= gaps.len() * 7, "gaps {gaps:?}");
        // Bass is strong while the kick plays and weaker in the breakdown (45–60%).
        let avg = |r: std::ops::Range<usize>, c: usize| f.frames[r.clone()].iter().map(|v| v[c]).sum::<f32>() / r.len() as f32;
        assert!(avg(20..100, 1) > 2. * avg(115..140, 1), "{} vs {}", avg(20..100, 1), avg(115..140, 1));
        // Spectrum: the lowest band (40–90 Hz, the kick) also falls in the breakdown, and the
        // top band (hats, 5–11 kHz) is active.
        assert!(avg(20..100, 5) > 1.5 * avg(115..140, 5), "{} vs {}", avg(20..100, 5), avg(115..140, 5));
        assert!(avg(0..240, 11) > 0.05);
    }
    #[test]
    #[ignore]
    fn describe_song() {
        let p = std::path::PathBuf::from(std::env::var("SONG").unwrap());
        let t = std::time::Instant::now();
        let (rate, s) = load(&p).unwrap();
        let f = analyse(rate, &s, 30);
        let onsets: Vec<usize> = (1..f.frames.len()).filter(|&k| f.frames[k][4] == 1.).collect();
        let mut gaps: Vec<usize> = onsets.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort();
        let median = gaps.get(gaps.len() / 2).copied().unwrap_or(0);
        eprintln!("{rate} Hz, {:.1} s, {} frames, {} beats, median gap {median} frames (≈ {:.0} BPM), analysed in {:?}", f.seconds, f.frames.len(), onsets.len(), if median > 0 { 60. * 30. / median as f64 } else { 0. }, t.elapsed());
        for c in 0..4 {
            let mean = f.frames.iter().map(|v| v[c]).sum::<f32>() / f.frames.len() as f32;
            eprintln!("  {}: mean {mean:.2}", CHANNELS[c]);
        }
    }
    /// Opens the system-audio capture for a second (needs a real audio device).
    #[test]
    #[ignore]
    fn live_capture_receives_samples() {
        let input = capture_from(None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let n = input.buf.lock().unwrap().len();
        let mut an = LiveAnalyzer::default();
        let row = an.step(&input, 30);
        eprintln!("{}: {n} samples at {} Hz, features {row:?}", input.source, input.rate);
        assert!(n > input.rate as usize / 2, "no samples captured");
    }
    #[test]
    fn zoom_speed_accumulates_deterministically() {
        let f = Features { fps: 10, frames: (0..50).map(|k| { let mut r = [0f32; 12]; r[4] = if k % 10 == 0 { 1. } else { 0. }; r }).collect(), seconds: 5. };
        let mods = vec![Modulator { source: Signal::Beat, target: Target::ZoomSpeed, amount: 1., offset: 0.5, attack: 0., release: 0., ..Default::default() }];
        let base = crate::View::default();
        let l0 = base.detail.log10_span();
        let at = |k| {
            let mut v = vec![base.clone()];
            modulate(&mods, Some(&f), 10, k, &mut v);
            v[0].detail.log10_span()
        };
        // Frames 0..20: offset 0.5 dec/s × 2 s = 1 decade, plus two beats of 1/fps each = 0.2.
        assert!((l0 - at(20) - 1.2).abs() < 1e-9, "{}", l0 - at(20));
        assert_eq!(at(20), at(20));
        assert!(at(21) < at(20));
    }
}
